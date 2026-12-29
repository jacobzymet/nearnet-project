//! Inbound federation mTLS session handshake, frame validation, and response handling.

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::Ordering;
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConnection, ServerConnection, StreamOwned};

use crate::fed::node::{Node, NodeConfig, PeerConfig};
use crate::fed::proto::{
    EnvelopeKind, Frame, FrameError, PublishItem, read_frame, route_allowed, write_frame,
};
use crate::fed::store::DurableStore;
use crate::fed::tls::{TlsTrustState, build_client_config};
use crate::fed::{
    IO_TIMEOUT_MS, MAX_FRAMES_PER_CONN, MAX_PAYLOAD_BYTES, PROTOCOL_VERSION, PUBLIC_EXPORT_CLASS,
};
use crate::util::{lock_unpoisoned, read_unpoisoned};

fn save_or_log(store: &DurableStore, context: &str) {
    if let Err(e) = store.save() {
        eprintln!("nearnet: {context}: durable store save failed: {e}");
    }
}

fn frame_error_detail(error: FrameError) -> String {
    match error {
        FrameError::TooLarge(n) => format!("frame {n} bytes exceeds max_frame_bytes"),
        FrameError::Empty => "empty frame".into(),
        FrameError::InvalidJson(msg) => format!("invalid json frame: {msg}"),
        FrameError::Io(err) => format!("io error: {err}"),
        FrameError::Eof => "eof".into(),
    }
}

impl Node {
    pub(crate) fn check_peer_active<'a>(
        cfg: &'a NodeConfig,
        tls: &TlsTrustState,
        peer_id: &str,
    ) -> Result<&'a PeerConfig, &'static str> {
        let Some(peer_cfg) = cfg.peers.get(peer_id) else {
            return Err("unknown_peer");
        };
        if !peer_cfg.enabled {
            return Err("peer_disabled");
        }
        if tls.peer_certs.get(peer_id).is_none_or(Vec::is_empty) {
            return Err("credential_withdrawn");
        }
        Ok(peer_cfg)
    }

    pub(crate) fn authorize_item_lookup(
        &self,
        cfg: &NodeConfig,
        tls: &TlsTrustState,
        item: &PublishItem,
        now_s: u64,
    ) -> Result<(), &'static str> {
        if item.expires_at <= now_s {
            return Err("expired");
        }
        if item.classification != PUBLIC_EXPORT_CLASS || !item.export_grant {
            return Err("non_public_export");
        }
        if item.origin == self.node_id {
            return Ok(());
        }
        let Some(import_peer_id) = item.path.last().map(String::as_str) else {
            return Err("unauthorized_route");
        };
        let peer_cfg = Self::check_peer_active(cfg, tls, import_peer_id)?;
        if !route_allowed(&item.route, &peer_cfg.allow_import_routes) {
            return Err("unauthorized_route");
        }
        let cap = peer_cfg.max_item_bytes.min(MAX_PAYLOAD_BYTES);
        if item.payload.len() > cap {
            return Err("policy_rejected");
        }
        if item.expires_at.saturating_sub(now_s) > peer_cfg.max_ttl_s {
            return Err("policy_rejected");
        }
        Ok(())
    }

    fn setup_stream(stream: &TcpStream) {
        let _ = stream.set_nonblocking(false);
        let timeout = Duration::from_millis(IO_TIMEOUT_MS);
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
    }

    fn accept_tls(&self, stream: TcpStream) -> Option<StreamOwned<ServerConnection, TcpStream>> {
        let conn = ServerConnection::new(self.server_config.clone()).ok()?;
        let mut tls = StreamOwned::new(conn, stream);
        while tls.conn.is_handshaking() {
            if tls.conn.complete_io(&mut tls.sock).is_err() {
                let mut st = lock_unpoisoned(&self.store);
                st.state.metrics.tls_rejected += 1;
                save_or_log(&st, "inbound tls_handshake");
                return None;
            }
        }
        Some(tls)
    }

    fn identify_client_peer(
        &self,
        tls: &StreamOwned<ServerConnection, TcpStream>,
    ) -> Option<(String, Vec<u8>)> {
        let certs = tls.conn.peer_certificates();
        let leaf = match certs.and_then(|c| c.first()) {
            Some(leaf) => leaf,
            None => {
                let mut st = lock_unpoisoned(&self.store);
                st.state.metrics.tls_rejected += 1;
                save_or_log(&st, "inbound missing_client_cert");
                return None;
            }
        };
        let leaf_der = leaf.as_ref().to_vec();
        let identified = read_unpoisoned(&self.tls_state).identify_peer(&leaf_der);
        match identified {
            Some(pid) => Some((pid, leaf_der)),
            None => {
                let mut st = lock_unpoisoned(&self.store);
                st.state.metrics.tls_rejected += 1;
                save_or_log(&st, "inbound unknown_client_cert");
                None
            }
        }
    }

    fn send_frame_error(
        tls: &mut StreamOwned<ServerConnection, TcpStream>,
        code: &str,
        detail: impl Into<String>,
    ) {
        let _ = write_frame(tls, &Frame::Error { code: code.into(), detail: detail.into() });
    }

    fn handle_hello(
        &self,
        tls: &mut StreamOwned<ServerConnection, TcpStream>,
        auth_peer_id: &str,
    ) -> bool {
        match read_frame(tls) {
            Ok(Frame::Hello { version, node_id }) => {
                if version != PROTOCOL_VERSION {
                    Self::send_frame_error(
                        tls,
                        "unsupported_version",
                        format!("expected version {PROTOCOL_VERSION}"),
                    );
                    let mut st = lock_unpoisoned(&self.store);
                    st.state.metrics.malformed_frames += 1;
                    save_or_log(&st, "inbound hello_version");
                    return false;
                }
                if node_id != auth_peer_id {
                    Self::send_frame_error(
                        tls,
                        "identity_mismatch",
                        "hello node_id does not match mTLS client identity",
                    );
                    let mut st = lock_unpoisoned(&self.store);
                    st.state.metrics.identity_mismatches += 1;
                    save_or_log(&st, "inbound hello_identity");
                    return false;
                }
                write_frame(
                    tls,
                    &Frame::HelloAck { version: PROTOCOL_VERSION, node_id: self.node_id.clone() },
                )
                .is_ok()
            }
            Ok(_) => {
                Self::send_frame_error(tls, "protocol_error", "expected hello frame first");
                let mut st = lock_unpoisoned(&self.store);
                st.state.metrics.malformed_frames += 1;
                save_or_log(&st, "inbound hello_protocol");
                false
            }
            Err(FrameError::Eof) => false,
            Err(error) => {
                let detail = frame_error_detail(error);
                Self::send_frame_error(tls, "malformed_frame", detail);
                let mut st = lock_unpoisoned(&self.store);
                st.state.metrics.malformed_frames += 1;
                save_or_log(&st, "inbound hello_malformed");
                false
            }
        }
    }

    fn peer_still_trusted(&self, auth_peer_id: &str, leaf_der: &[u8]) -> bool {
        read_unpoisoned(&self.tls_state).identify_peer(leaf_der).as_deref() == Some(auth_peer_id)
    }

    fn reject_withdrawn_credential(
        &self,
        tls: &mut StreamOwned<ServerConnection, TcpStream>,
        context: &str,
    ) {
        Self::send_frame_error(
            tls,
            "credential_withdrawn",
            "peer certificate is no longer trusted",
        );
        let mut st = lock_unpoisoned(&self.store);
        st.state.metrics.tls_rejected += 1;
        save_or_log(&st, context);
    }

    fn handle_session_frame(
        &self,
        tls: &mut StreamOwned<ServerConnection, TcpStream>,
        auth_peer_id: &str,
        leaf_der: &[u8],
        next: Result<Frame, FrameError>,
    ) -> bool {
        match next {
            Ok(Frame::Publish(item)) => {
                if !self.peer_still_trusted(auth_peer_id, leaf_der) {
                    self.reject_withdrawn_credential(tls, "inbound publish_credential");
                    return false;
                }
                let resp = self.process_inbound_publish(auth_peer_id, item);
                write_frame(tls, &resp).is_ok()
            }
            Ok(Frame::Withdraw(w)) => {
                if !self.peer_still_trusted(auth_peer_id, leaf_der) {
                    self.reject_withdrawn_credential(tls, "inbound withdraw_credential");
                    return false;
                }
                let resp = self.process_inbound_withdraw(auth_peer_id, w);
                write_frame(tls, &resp).is_ok()
            }
            Ok(_) => {
                Self::send_frame_error(tls, "protocol_error", "unexpected frame type");
                let mut st = lock_unpoisoned(&self.store);
                st.state.metrics.malformed_frames += 1;
                save_or_log(&st, "inbound unexpected_frame");
                false
            }
            Err(FrameError::Eof) | Err(FrameError::Io(_)) => false,
            Err(error) => {
                let detail = match error {
                    FrameError::TooLarge(n) => {
                        format!("frame {n} bytes exceeds max_frame_bytes")
                    }
                    FrameError::Empty => "empty frame".into(),
                    FrameError::InvalidJson(msg) => format!("invalid json frame: {msg}"),
                    _ => "malformed frame".into(),
                };
                Self::send_frame_error(tls, "malformed_frame", detail);
                let mut st = lock_unpoisoned(&self.store);
                st.state.metrics.malformed_frames += 1;
                save_or_log(&st, "inbound malformed_frame");
                false
            }
        }
    }

    pub(crate) fn handle_inbound(&self, stream: TcpStream) {
        Self::setup_stream(&stream);
        let Some(mut tls) = self.accept_tls(stream) else {
            return;
        };
        let Some((auth_peer_id, client_leaf_der)) = self.identify_client_peer(&tls) else {
            return;
        };
        if self.is_partitioned(&auth_peer_id) {
            return;
        }
        if !self.handle_hello(&mut tls, &auth_peer_id) {
            return;
        }

        for _ in 0..MAX_FRAMES_PER_CONN {
            if self.shutdown.load(Ordering::SeqCst) || self.is_partitioned(&auth_peer_id) {
                break;
            }
            if !self.peer_still_trusted(&auth_peer_id, &client_leaf_der) {
                self.reject_withdrawn_credential(&mut tls, "inbound credential_check");
                break;
            }
            let next = read_frame(&mut tls);
            if !self.handle_session_frame(&mut tls, &auth_peer_id, &client_leaf_der, next) {
                break;
            }
        }
    }

    pub(crate) fn deliver_to_peer(&self, peer_id: &str, addr: &str) -> io::Result<()> {
        {
            let cfg = read_unpoisoned(&self.config);
            let tls_st = read_unpoisoned(&self.tls_state);
            if let Err(code) = Self::check_peer_active(&cfg, &tls_st, peer_id) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("peer outbound delivery denied: {code}"),
                ));
            }
        }
        let sock_addr: SocketAddr =
            addr.parse().map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let tcp = TcpStream::connect_timeout(&sock_addr, Duration::from_millis(1500))?;
        let timeout = Duration::from_millis(IO_TIMEOUT_MS);
        tcp.set_read_timeout(Some(timeout))?;
        tcp.set_write_timeout(Some(timeout))?;

        let client_cfg =
            build_client_config(self.provider.clone(), self.tls_state.clone(), peer_id)?;
        // ServerName is required by rustls API; identity is strictly verified via pinned cert DER.
        let sni = ServerName::try_from("nearnet.peer".to_string())
            .map_err(|e| io::Error::other(e.to_string()))?;
        let conn =
            ClientConnection::new(client_cfg, sni).map_err(|e| io::Error::other(e.to_string()))?;
        let mut tls = StreamOwned::new(conn, tcp);
        while tls.conn.is_handshaking() {
            if let Err(e) = tls.conn.complete_io(&mut tls.sock) {
                let mut st = lock_unpoisoned(&self.store);
                st.state.metrics.tls_rejected += 1;
                save_or_log(&st, "outbound tls_handshake");
                return Err(e);
            }
        }

        let remote_leaf_der = {
            let certs = tls.conn.peer_certificates();
            let Some(leaf) = certs.and_then(|c| c.first()) else {
                let mut st = lock_unpoisoned(&self.store);
                st.state.metrics.tls_rejected += 1;
                save_or_log(&st, "outbound missing_peer_cert");
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "missing peer leaf certificate",
                ));
            };
            leaf.as_ref().to_vec()
        };

        write_frame(
            &mut tls,
            &Frame::Hello { version: PROTOCOL_VERSION, node_id: self.node_id.clone() },
        )?;
        match read_frame(&mut tls) {
            Ok(Frame::HelloAck { version, node_id })
                if version == PROTOCOL_VERSION && node_id == peer_id => {}
            _ => {
                let mut st = lock_unpoisoned(&self.store);
                st.state.metrics.identity_mismatches += 1;
                save_or_log(&st, "outbound hello_ack");
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "peer hello_ack mismatch",
                ));
            }
        }

        for _ in 0..MAX_FRAMES_PER_CONN {
            if self.shutdown.load(Ordering::SeqCst) || self.is_partitioned(peer_id) {
                break;
            }
            {
                let cfg = read_unpoisoned(&self.config);
                let tls_st = read_unpoisoned(&self.tls_state);
                if !tls_st.peer_allows_cert(peer_id, &remote_leaf_der) {
                    drop(tls_st);
                    drop(cfg);
                    let mut st = lock_unpoisoned(&self.store);
                    st.state.metrics.tls_rejected += 1;
                    save_or_log(&st, "outbound credential_check");
                    break;
                }
                let peer_matches = cfg
                    .peers
                    .get(peer_id)
                    .is_some_and(|p| p.enabled && p.addr.as_deref() == Some(addr));
                if !peer_matches {
                    break;
                }
            }
            let Some(env) = self.next_authorized_outbound(peer_id)? else {
                break;
            };
            let expected_kind =
                if env.is_withdraw() { EnvelopeKind::Withdraw } else { EnvelopeKind::Publish };
            if let Err(err) = write_frame(&mut tls, &env.to_frame()) {
                if err.kind() == io::ErrorKind::InvalidInput {
                    // Permanently unsendable frame (e.g., oversized legacy disk entry): drop so
                    // the peer queue advances instead of stalling behind it.
                    let mut st = lock_unpoisoned(&self.store);
                    let backup = st.state.clone();
                    if st.pop_matching(peer_id, env.id(), env.is_withdraw()) {
                        st.state.metrics.policy_rejected += 1;
                        st.commit_or_revert(backup)?;
                    }
                    continue;
                }
                return Err(err);
            }
            match read_frame(&mut tls) {
                Ok(Frame::Ack { id, kind }) if id == env.id() && kind == expected_kind => {
                    let popped = {
                        let mut st = lock_unpoisoned(&self.store);
                        let backup = st.state.clone();
                        if st.pop_matching(peer_id, env.id(), env.is_withdraw()) {
                            st.state.metrics.delivered_out += 1;
                            st.commit_or_revert(backup)?;
                            true
                        } else {
                            false
                        }
                    };
                    if popped {
                        self.notify_archive_worker();
                    }
                }
                Ok(Frame::Nack { id, code, .. }) if id == env.id() => {
                    // Permanent rejections are removed from queue so they don't loop forever.
                    let permanent = matches!(
                        code.as_str(),
                        "unauthorized_route"
                            | "duplicate_replay"
                            | "stale_sequence"
                            | "withdrawn"
                            | "expired"
                            | "non_public_export"
                            | "policy_rejected"
                            | "invalid_envelope"
                            | "origin_mismatch"
                            | "identity_mismatch"
                            | "loop_detected"
                            | "unsupported_version"
                    );
                    let mut st = lock_unpoisoned(&self.store);
                    let backup = st.state.clone();
                    st.state.metrics.remote_nacks += 1;
                    if permanent {
                        st.pop_matching(peer_id, env.id(), env.is_withdraw());
                    }
                    st.commit_or_revert(backup)?;
                    if !permanent {
                        break;
                    }
                }
                _ => break,
            }
        }
        Ok(())
    }
}
