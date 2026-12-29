//! Outbound federation synchronization, peer authorization, and multi-hop forwarding.

use std::collections::BTreeSet;
use std::io;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::fed::node::{Node, NodeConfig, envelope_route};
use crate::fed::proto::{
    Envelope, EnvelopeKind, Frame, PublishItem, WithdrawItem, now_unix_s, route_allowed,
    validate_inbound_publish, validate_inbound_withdraw,
};
use crate::fed::store::{DurableStore, EnqueueOutcome};
use crate::fed::tls::TlsTrustState;
use crate::fed::{MAX_PAYLOAD_BYTES, PUBLIC_EXPORT_CLASS};
use crate::util::{lock_unpoisoned, read_unpoisoned};

impl Node {
    pub(crate) fn authorize_outbound_envelope(
        &self,
        cfg: &NodeConfig,
        tls: &TlsTrustState,
        peer_id: &str,
        env: &Envelope,
        store: &DurableStore,
        now_s: u64,
    ) -> Result<(), &'static str> {
        if env.expires_at() <= now_s {
            return Err("expired");
        }
        if !env.fits_frame_limit() {
            return Err("frame_too_large");
        }
        let target_cfg = Self::check_peer_active(cfg, tls, peer_id)?;
        if !route_allowed(envelope_route(env), &target_cfg.allow_export_routes) {
            return Err("unauthorized_route");
        }
        match env {
            Envelope::Publish(item) => {
                if item.classification != PUBLIC_EXPORT_CLASS || !item.export_grant {
                    return Err("non_public_export");
                }
                if store.state.withdrawals.contains_key(&item.id) {
                    return Err("withdrawn");
                }
                if item.origin != self.node_id {
                    let verified_transit = self.verified_transit.load(Ordering::SeqCst);
                    if !verified_transit && !target_cfg.allow_transit {
                        return Err("transit_denied");
                    }
                    if item.path.iter().any(|h| h == peer_id) {
                        return Err("loop_detected");
                    }
                    if item.path.len() >= 2
                        && item.path.last().map(String::as_str) == Some(self.node_id.as_str())
                    {
                        let upstream_id = &item.path[item.path.len() - 2];
                        let upstream_cfg = Self::check_peer_active(cfg, tls, upstream_id)?;
                        if !verified_transit && !upstream_cfg.allow_transit {
                            return Err("transit_denied");
                        }
                        if !route_allowed(&item.route, &upstream_cfg.allow_import_routes) {
                            return Err("unauthorized_route");
                        }
                        let cap = upstream_cfg.max_item_bytes.min(MAX_PAYLOAD_BYTES);
                        if item.payload.len() > cap {
                            return Err("policy_rejected");
                        }
                    }
                }
            }
            Envelope::Withdraw(w) => {
                if w.origin != self.node_id {
                    let verified_transit = self.verified_transit.load(Ordering::SeqCst);
                    if !verified_transit && !target_cfg.allow_transit {
                        return Err("transit_denied");
                    }
                    if w.path.iter().any(|h| h == peer_id) {
                        return Err("loop_detected");
                    }
                    if w.path.len() >= 2
                        && w.path.last().map(String::as_str) == Some(self.node_id.as_str())
                    {
                        let upstream_id = &w.path[w.path.len() - 2];
                        let upstream_cfg = Self::check_peer_active(cfg, tls, upstream_id)?;
                        if !verified_transit && !upstream_cfg.allow_transit {
                            return Err("transit_denied");
                        }
                        if !route_allowed(&w.route, &upstream_cfg.allow_import_routes) {
                            return Err("unauthorized_route");
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn next_authorized_outbound(&self, peer_id: &str) -> io::Result<Option<Envelope>> {
        loop {
            let now_s = now_unix_s();
            let cfg = read_unpoisoned(&self.config).clone();
            let tls = read_unpoisoned(&self.tls_state).clone();
            let candidate = {
                let mut st = lock_unpoisoned(&self.store);
                let backup = st.state.clone();
                let mut mutated = st.prune_expired(now_s) > 0;
                let promote_peer = |st: &mut DurableStore| -> bool {
                    if let Some(peer_cfg) = cfg.peers.get(peer_id) {
                        st.promote_pending_withdrawals(
                            peer_id,
                            peer_cfg.max_queue_items,
                            peer_cfg.max_queue_bytes,
                            now_s,
                        ) > 0
                    } else if let Some(removed) = st.state.pending_withdrawals.remove(peer_id) {
                        let n = removed.len() as u64;
                        st.state.metrics.acl_denied += n;
                        n > 0
                    } else {
                        false
                    }
                };
                mutated |= promote_peer(&mut st);
                let mut chosen = None;

                while let Some(env) = st.peek_queue(peer_id) {
                    match self.authorize_outbound_envelope(&cfg, &tls, peer_id, &env, &st, now_s) {
                        Ok(()) => {
                            chosen = Some(env);
                            break;
                        }
                        Err(code) => {
                            st.pop_matching(peer_id, env.id(), env.is_withdraw());
                            match code {
                                "credential_withdrawn" => st.state.metrics.tls_rejected += 1,
                                "non_public_export" => st.state.metrics.non_public_blocked += 1,
                                "withdrawn" => st.state.metrics.withdrawn_rejected += 1,
                                "expired" => st.state.metrics.expired_dropped += 1,
                                "loop_detected" => st.state.metrics.loop_rejected += 1,
                                "policy_rejected" | "frame_too_large" => {
                                    st.state.metrics.policy_rejected += 1;
                                }
                                _ => st.state.metrics.acl_denied += 1,
                            }
                            let _ = promote_peer(&mut st);
                            mutated = true;
                        }
                    }
                }

                if mutated {
                    st.commit_or_revert(backup)?;
                }
                chosen
            };

            let Some(env) = candidate else {
                return Ok(None);
            };
            let Some(allow) = self.payload_policy.get() else {
                return Ok(Some(env));
            };
            let Envelope::Publish(ref item) = env else {
                return Ok(Some(env));
            };
            // Evaluate external archive policy (which opens a read-only Vault snapshot on disk)
            // outside the federation store mutex, then recheck queue head before committing.
            let policy_ok = allow(item, true, now_s)
                .map_err(|_| io::Error::other("archive policy unavailable"))?;
            // The head, peer rules, and expiry can all change during the snapshot read.
            let cfg = read_unpoisoned(&self.config).clone();
            let tls = read_unpoisoned(&self.tls_state).clone();
            let mut st = lock_unpoisoned(&self.store);
            if st.peek_queue(peer_id).as_ref() != Some(&env) {
                continue;
            }
            if policy_ok {
                if self
                    .authorize_outbound_envelope(&cfg, &tls, peer_id, &env, &st, now_unix_s())
                    .is_ok()
                {
                    return Ok(Some(env));
                }
                continue;
            }
            let backup = st.state.clone();
            if st.pop_matching(peer_id, env.id(), false) {
                st.state.metrics.policy_rejected += 1;
                st.commit_or_revert(backup)?;
            }
        }
    }

    pub(crate) fn process_inbound_publish(&self, auth_peer_id: &str, item: PublishItem) -> Frame {
        let now_s = now_unix_s();
        let cfg = read_unpoisoned(&self.config).clone();
        let tls = read_unpoisoned(&self.tls_state).clone();
        let peer_cfg = match Self::check_peer_active(&cfg, &tls, auth_peer_id) {
            Ok(p) => p,
            Err(code) => {
                let mut st = lock_unpoisoned(&self.store);
                if code == "credential_withdrawn" {
                    st.state.metrics.tls_rejected += 1;
                } else {
                    st.state.metrics.acl_denied += 1;
                }
                if let Err(e) = st.save() {
                    return Frame::Nack {
                        id: item.id,
                        code: "storage_error".into(),
                        detail: format!("durable store save failed: {e}"),
                    };
                }
                return Frame::Nack {
                    id: item.id,
                    code: code.into(),
                    detail: format!("peer rejected by current policy: {code}"),
                };
            }
        };

        if let Err(err) = validate_inbound_publish(
            &item,
            auth_peer_id,
            &self.node_id,
            now_s,
            peer_cfg.max_item_bytes,
            peer_cfg.max_ttl_s,
        ) {
            let mut st = lock_unpoisoned(&self.store);
            match err.code {
                "non_public_export" => st.state.metrics.non_public_blocked += 1,
                "policy_rejected" => st.state.metrics.policy_rejected += 1,
                "expired" => st.state.metrics.expired_dropped += 1,
                "identity_mismatch" => st.state.metrics.identity_mismatches += 1,
                "origin_mismatch" => st.state.metrics.origin_mismatches += 1,
                "loop_detected" => st.state.metrics.loop_rejected += 1,
                _ => st.state.metrics.malformed_frames += 1,
            }
            if let Err(e) = st.save() {
                return Frame::Nack {
                    id: item.id,
                    code: "storage_error".into(),
                    detail: format!("durable store save failed: {e}"),
                };
            }
            return Frame::Nack { id: item.id, code: err.code.into(), detail: err.detail };
        }

        if !route_allowed(&item.route, &peer_cfg.allow_import_routes) {
            let mut st = lock_unpoisoned(&self.store);
            st.state.metrics.acl_denied += 1;
            if let Err(e) = st.save() {
                return Frame::Nack {
                    id: item.id,
                    code: "storage_error".into(),
                    detail: format!("durable store save failed: {e}"),
                };
            }
            return Frame::Nack {
                id: item.id,
                code: "unauthorized_route".into(),
                detail: "route denied by local import ACL".into(),
            };
        }

        let item_id = item.id.clone();
        let mut should_wake = false;
        let mut should_wake_archive = false;
        // insert_publish may prune expired replay records. Always evaluate the archive
        // policy if installed, but let the store report duplicate and withdrawal errors first.
        let prechecked_policy = self.payload_policy.get().map(|allow| allow(&item, false, now_s));
        {
            let mut st = lock_unpoisoned(&self.store);
            let backup = st.state.clone();
            if let Err(code) = st.insert_publish(item.clone(), now_s) {
                if let Err(e) = st.save() {
                    st.state = backup.clone();
                    return Frame::Nack {
                        id: item_id,
                        code: "storage_error".into(),
                        detail: format!("durable store save failed: {e}"),
                    };
                }
                return Frame::Nack {
                    id: item_id,
                    code: code.into(),
                    detail: format!("store rejected publish: {code}"),
                };
            }
            // insert_publish checks transport replay in memory. No bytes have
            // reached the journal yet. Restore even evicted entries on denial.
            st.state.metrics.accepted_in += 1;
            if let Some(policy_result) = prechecked_policy {
                let Ok(allowed) = policy_result else {
                    st.state = backup;
                    return Frame::Nack {
                        id: item_id,
                        code: "storage_error".into(),
                        detail: "archive policy unavailable".into(),
                    };
                };
                if !allowed {
                    st.state = backup;
                    st.state.metrics.policy_rejected += 1;
                    if let Err(e) = st.save() {
                        return Frame::Nack {
                            id: item_id,
                            code: "storage_error".into(),
                            detail: format!("durable store save failed: {e}"),
                        };
                    }
                    return Frame::Nack {
                        id: item_id,
                        code: "policy_rejected".into(),
                        detail: "archive policy denied custody".into(),
                    };
                }
                if st.stage_archive(&item_id, None).is_none() {
                    st.state = backup;
                    return Frame::Nack {
                        id: item_id,
                        code: "storage_error".into(),
                        detail: "publish disappeared before archive staging".into(),
                    };
                }
                should_wake_archive = true;
            } else if item.hop_limit > 1 && peer_cfg.allow_transit {
                let mut fwd = item;
                fwd.hop_limit -= 1;
                fwd.path.push(self.node_id.clone());
                let fits = Envelope::Publish(fwd.clone()).fits_frame_limit();
                let mut counted_oversize = false;
                for (target_id, target_cfg) in &cfg.peers {
                    if target_id == auth_peer_id
                        || Self::check_peer_active(&cfg, &tls, target_id).is_err()
                        || !target_cfg.allow_transit
                        || fwd.path.iter().any(|h| h == target_id)
                    {
                        continue;
                    }
                    if route_allowed(&fwd.route, &target_cfg.allow_export_routes) {
                        if !fits {
                            if !counted_oversize {
                                st.state.metrics.policy_rejected += 1;
                                counted_oversize = true;
                            }
                            continue;
                        }
                        let _ = st.promote_pending_withdrawals(
                            target_id,
                            target_cfg.max_queue_items,
                            target_cfg.max_queue_bytes,
                            now_s,
                        );
                        let out = st.enqueue_for_peer(
                            target_id,
                            Envelope::Publish(fwd.clone()),
                            target_cfg.max_queue_items,
                            target_cfg.max_queue_bytes,
                            now_s,
                        );
                        if matches!(
                            out,
                            EnqueueOutcome::Enqueued | EnqueueOutcome::EvictedOldestForWithdraw
                        ) {
                            should_wake = true;
                        }
                    }
                }
            }
            if let Err(e) = st.commit_or_revert(backup) {
                return Frame::Nack {
                    id: item_id,
                    code: "storage_error".into(),
                    detail: format!("durable store save failed: {e}"),
                };
            }
        }
        if should_wake {
            self.notify_worker();
        }
        if should_wake_archive {
            self.notify_archive_worker();
        }
        Frame::Ack { id: item_id, kind: EnvelopeKind::Publish }
    }

    pub(crate) fn process_inbound_withdraw(&self, auth_peer_id: &str, w: WithdrawItem) -> Frame {
        if self.payload_policy.get().is_some() {
            return Frame::Nack {
                id: w.id,
                code: "policy_rejected".into(),
                detail: "archive carriage requires a signed revocation".into(),
            };
        }
        let now_s = now_unix_s();
        let cfg = read_unpoisoned(&self.config).clone();
        let tls = read_unpoisoned(&self.tls_state).clone();
        let peer_cfg = match Self::check_peer_active(&cfg, &tls, auth_peer_id) {
            Ok(p) => p,
            Err(code) => {
                let mut st = lock_unpoisoned(&self.store);
                if code == "credential_withdrawn" {
                    st.state.metrics.tls_rejected += 1;
                } else {
                    st.state.metrics.acl_denied += 1;
                }
                if let Err(e) = st.save() {
                    return Frame::Nack {
                        id: w.id,
                        code: "storage_error".into(),
                        detail: format!("durable store save failed: {e}"),
                    };
                }
                return Frame::Nack {
                    id: w.id,
                    code: code.into(),
                    detail: format!("peer rejected by current policy: {code}"),
                };
            }
        };

        if let Err(err) =
            validate_inbound_withdraw(&w, auth_peer_id, &self.node_id, now_s, peer_cfg.max_ttl_s)
        {
            let mut st = lock_unpoisoned(&self.store);
            match err.code {
                "expired" => st.state.metrics.expired_dropped += 1,
                "policy_rejected" => st.state.metrics.policy_rejected += 1,
                "identity_mismatch" => st.state.metrics.identity_mismatches += 1,
                "origin_mismatch" => st.state.metrics.origin_mismatches += 1,
                "loop_detected" => st.state.metrics.loop_rejected += 1,
                _ => st.state.metrics.malformed_frames += 1,
            }
            if let Err(e) = st.save() {
                return Frame::Nack {
                    id: w.id,
                    code: "storage_error".into(),
                    detail: format!("durable store save failed: {e}"),
                };
            }
            return Frame::Nack { id: w.id, code: err.code.into(), detail: err.detail };
        }

        if !route_allowed(&w.route, &peer_cfg.allow_import_routes) {
            let mut st = lock_unpoisoned(&self.store);
            st.state.metrics.acl_denied += 1;
            if let Err(e) = st.save() {
                return Frame::Nack {
                    id: w.id,
                    code: "storage_error".into(),
                    detail: format!("durable store save failed: {e}"),
                };
            }
            return Frame::Nack {
                id: w.id,
                code: "unauthorized_route".into(),
                detail: "withdrawal route denied by local import ACL".into(),
            };
        }

        let wid = w.id.clone();
        let mut should_wake = false;
        {
            let mut st = lock_unpoisoned(&self.store);
            let backup = st.state.clone();
            if let Err(code) = st.apply_withdraw(&w, now_s) {
                if let Err(e) = st.save() {
                    st.state = backup.clone();
                    return Frame::Nack {
                        id: wid,
                        code: "storage_error".into(),
                        detail: format!("durable store save failed: {e}"),
                    };
                }
                return Frame::Nack {
                    id: wid,
                    code: code.into(),
                    detail: format!("store rejected withdraw: {code}"),
                };
            }
            st.state.metrics.withdrawals_accepted += 1;

            if w.hop_limit > 1 && peer_cfg.allow_transit {
                let mut fwd = w;
                fwd.hop_limit -= 1;
                fwd.path.push(self.node_id.clone());
                let fits = Envelope::Withdraw(fwd.clone()).fits_frame_limit();
                let mut counted_oversize = false;
                for (target_id, target_cfg) in &cfg.peers {
                    if target_id == auth_peer_id
                        || Self::check_peer_active(&cfg, &tls, target_id).is_err()
                        || !target_cfg.allow_transit
                        || fwd.path.iter().any(|h| h == target_id)
                    {
                        continue;
                    }
                    if route_allowed(&fwd.route, &target_cfg.allow_export_routes) {
                        if !fits {
                            if !counted_oversize {
                                st.state.metrics.policy_rejected += 1;
                                counted_oversize = true;
                            }
                            continue;
                        }
                        match st.enqueue_withdraw_or_defer(
                            target_id,
                            fwd.clone(),
                            target_cfg.max_queue_items,
                            target_cfg.max_queue_bytes,
                            now_s,
                        ) {
                            Ok(true) => should_wake = true,
                            Ok(false) => {}
                            Err(code) => {
                                st.state = backup;
                                st.state.metrics.policy_rejected += 1;
                                if let Err(e) = st.save() {
                                    return Frame::Nack {
                                        id: wid,
                                        code: "storage_error".into(),
                                        detail: format!("durable store save failed: {e}"),
                                    };
                                }
                                return Frame::Nack {
                                    id: wid,
                                    code: code.into(),
                                    detail: format!(
                                        "downstream withdrawal forwarding backpressure for {target_id}: {code}"
                                    ),
                                };
                            }
                        }
                    }
                }
            }
            if let Err(e) = st.commit_or_revert(backup) {
                return Frame::Nack {
                    id: wid,
                    code: "storage_error".into(),
                    detail: format!("durable store save failed: {e}"),
                };
            }
        }
        if should_wake {
            self.notify_worker();
        }
        Frame::Ack { id: wid, kind: EnvelopeKind::Withdraw }
    }

    pub(crate) fn delivery_loop(&self) {
        while !self.shutdown.load(Ordering::SeqCst) {
            self.flush_all_peers();
            let interval = read_unpoisoned(&self.config).sync_interval_ms.max(20);
            let g = lock_unpoisoned(&self.wake_lock);
            if !self.shutdown.load(Ordering::SeqCst) {
                let _ = self.wake_cv.wait_timeout(g, Duration::from_millis(interval));
            }
        }
    }

    pub fn flush_all_peers(&self) {
        let _sync_guard = lock_unpoisoned(&self.sync_mu);
        let now_s = now_unix_s();
        {
            let mut st = lock_unpoisoned(&self.store);
            let backup = st.state.clone();
            if st.prune_expired(now_s) > 0
                && let Err(e) = st.commit_or_revert(backup)
            {
                eprintln!("nearnet: flush_all_peers prune save failed: {e}");
                return;
            }
        }
        let mut peer_ids: BTreeSet<String> =
            read_unpoisoned(&self.config).peers.keys().cloned().collect();
        {
            let st = lock_unpoisoned(&self.store);
            for pid in st.state.queues.keys().chain(st.state.pending_withdrawals.keys()) {
                peer_ids.insert(pid.clone());
            }
        }
        for peer_id in peer_ids {
            if self.shutdown.load(Ordering::SeqCst) {
                break;
            }
            if self.is_partitioned(&peer_id) {
                continue;
            }
            let next_env = match self.next_authorized_outbound(&peer_id) {
                Ok(env) => env,
                Err(_) => continue,
            };
            if next_env.is_none() {
                continue;
            }
            let addr = {
                let cfg = read_unpoisoned(&self.config);
                let tls = read_unpoisoned(&self.tls_state);
                match Self::check_peer_active(&cfg, &tls, &peer_id) {
                    Ok(p) => p.addr.clone(),
                    Err(_) => None,
                }
            };
            if let Some(addr) = addr
                && let Err(e) = self.deliver_to_peer(&peer_id, &addr)
            {
                eprintln!("nearnet: deliver_to_peer {peer_id} failed: {e}");
            }
        }
    }
}
