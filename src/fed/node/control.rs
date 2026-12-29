//! Loopback control-line command handling for a running federation node.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::fed::node::{MAX_CTL_LINE_BYTES, Node, read_bounded_ctl_line};
use crate::fed::proto::{
    Envelope, PublishItem, WithdrawItem, now_unix_s, route_allowed, valid_item_id, valid_route,
};
use crate::fed::store::EnqueueOutcome;
use crate::fed::{
    MAX_HOPS, MAX_PAYLOAD_BYTES, MAX_REASON_LEN, PROTOCOL_VERSION, PUBLIC_EXPORT_CLASS,
};
use crate::util::{lock_unpoisoned, read_unpoisoned, write_unpoisoned};

fn storage_failure(error: impl std::fmt::Display) -> Value {
    json!({"ok": false, "error": format!("storage_error: {error}")})
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CtlPublishReq {
    #[serde(rename = "cmd")]
    _cmd: String,
    id: String,
    route: String,
    #[serde(default)]
    classification: Option<String>,
    #[serde(default)]
    export_grant: Option<bool>,
    #[serde(default)]
    payload: Option<String>,
    #[serde(default)]
    hop_limit: Option<u64>,
    #[serde(default)]
    expires_at: Option<u64>,
    #[serde(default)]
    ttl_s: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CtlWithdrawReq {
    #[serde(rename = "cmd")]
    _cmd: String,
    id: String,
    route: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    hop_limit: Option<u64>,
    #[serde(default)]
    ttl_s: Option<u64>,
}

fn reject_null_fields(req: &Value) -> Result<(), String> {
    let Some(obj) = req.as_object() else {
        return Err("request must be a JSON object".into());
    };
    for (key, value) in obj {
        if value.is_null() {
            return Err(format!("field `{key}` must not be null"));
        }
    }
    Ok(())
}

impl Node {
    pub(crate) fn ctl_accept_loop(&self, listener: TcpListener) {
        while !self.shutdown.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, peer_addr)) => {
                    if !peer_addr.ip().is_loopback() {
                        continue;
                    }
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    self.handle_ctl_conn(stream);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    pub(crate) fn handle_ctl_conn(&self, mut stream: TcpStream) {
        let cloned = match stream.try_clone() {
            Ok(s) => s,
            Err(_) => return,
        };
        let resp = match read_bounded_ctl_line(cloned, MAX_CTL_LINE_BYTES) {
            Ok(None) => return,
            Ok(Some(line)) if line.trim().is_empty() => return,
            Ok(Some(line)) => match serde_json::from_str::<Value>(&line) {
                Ok(req) => self.handle_ctl_request(req),
                Err(e) => json!({"ok": false, "error": format!("invalid json: {e}")}),
            },
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        };
        let _ = writeln!(stream, "{resp}");
        let _ = stream.flush();
        let _ = stream.shutdown(std::net::Shutdown::Write);
    }

    pub(crate) fn handle_ctl_request(&self, req: Value) -> Value {
        let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or("");
        if self.payload_policy.get().is_some() && matches!(cmd, "publish" | "withdraw") {
            return json!({"ok": false, "error": "use the carriage control socket for archive mutations"});
        }
        match cmd {
            "status" => self.ctl_status(),
            "publish" => self.ctl_publish(req),
            "withdraw" => self.ctl_withdraw(req),
            "get" => self.ctl_get(&req),
            "list" => self.ctl_list(),
            "reload" => match self.reload() {
                Ok(()) => json!({"ok": true}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            },
            "partition" => self.ctl_partition(&req),
            "heal" => self.ctl_heal(&req),
            "flush" => {
                self.flush_all_peers();
                json!({"ok": true})
            }
            "shutdown" => {
                self.shutdown.store(true, Ordering::SeqCst);
                self.notify_worker();
                json!({"ok": true})
            }
            _ => json!({"ok": false, "error": format!("unknown cmd: {cmd}")}),
        }
    }

    fn ctl_partition(&self, req: &Value) -> Value {
        let peer = req.get("peer_id").and_then(Value::as_str).unwrap_or("*");
        write_unpoisoned(&self.partitioned_peers).insert(peer.to_string());
        json!({"ok": true, "partitioned": peer})
    }

    fn ctl_heal(&self, req: &Value) -> Value {
        let peer = req.get("peer_id").and_then(Value::as_str).unwrap_or("*");
        if peer == "*" {
            write_unpoisoned(&self.partitioned_peers).clear();
        } else {
            write_unpoisoned(&self.partitioned_peers).remove(peer);
        }
        self.notify_worker();
        json!({"ok": true, "healed": peer})
    }

    fn ctl_status(&self) -> Value {
        let now_s = now_unix_s();
        let cfg = read_unpoisoned(&self.config).clone();
        let tls = read_unpoisoned(&self.tls_state).clone();
        let mut st = lock_unpoisoned(&self.store);
        let backup = st.state.clone();
        if st.prune_expired(now_s) > 0
            && let Err(e) = st.commit_or_revert(backup)
        {
            return storage_failure(e);
        }
        let items_count = st
            .state
            .items
            .values()
            .filter(|item| {
                !st.state.withdrawals.contains_key(&item.id)
                    && self.authorize_item_lookup(&cfg, &tls, item, now_s).is_ok()
            })
            .count();
        let withdrawals_count =
            st.state.withdrawals.values().filter(|w| w.expires_at > now_s).count();
        let queues: BTreeMap<String, Value> = st
            .state
            .queues
            .iter()
            .map(|(k, q)| (k.clone(), json!({"items": q.entries.len(), "bytes": q.bytes})))
            .collect();
        let pending_withdrawals: BTreeMap<String, usize> =
            st.state.pending_withdrawals.iter().map(|(k, q)| (k.clone(), q.len())).collect();
        let partitioned: Vec<String> =
            read_unpoisoned(&self.partitioned_peers).iter().cloned().collect();
        json!({
            "ok": true,
            "node_id": self.node_id,
            "fed_addr": *read_unpoisoned(&self.fed_addr),
            "ctl_addr": *read_unpoisoned(&self.ctl_addr),
            "items_count": items_count,
            "withdrawals_count": withdrawals_count,
            "queues": queues,
            "pending_withdrawals": pending_withdrawals,
            "partitioned": partitioned,
            "metrics": st.state.metrics,
        })
    }

    fn ctl_get(&self, req: &Value) -> Value {
        let id = req.get("id").and_then(Value::as_str).unwrap_or("");
        let now_s = now_unix_s();
        let cfg = read_unpoisoned(&self.config).clone();
        let tls = read_unpoisoned(&self.tls_state).clone();
        let mut st = lock_unpoisoned(&self.store);
        let backup = st.state.clone();
        if st.prune_expired(now_s) > 0
            && let Err(e) = st.commit_or_revert(backup)
        {
            return storage_failure(e);
        }
        if let Some(item) = st.state.items.get(id) {
            if st.state.withdrawals.contains_key(id) {
                json!({"ok": true, "found": false, "status": "withdrawn"})
            } else {
                match self.authorize_item_lookup(&cfg, &tls, item, now_s) {
                    Ok(()) => {
                        json!({"ok": true, "found": true, "status": "active", "item": item})
                    }
                    Err("expired") => {
                        json!({"ok": true, "found": false, "status": "expired"})
                    }
                    Err(reason) => {
                        json!({"ok": true, "found": false, "status": "unauthorized", "reason": reason})
                    }
                }
            }
        } else if st.state.withdrawals.get(id).is_some_and(|w| w.expires_at > now_s) {
            json!({"ok": true, "found": false, "status": "withdrawn"})
        } else if st.state.seen_items.contains_key(id) {
            json!({"ok": true, "found": false, "status": "expired"})
        } else {
            json!({"ok": true, "found": false, "status": "missing"})
        }
    }

    fn ctl_list(&self) -> Value {
        let now_s = now_unix_s();
        let cfg = read_unpoisoned(&self.config).clone();
        let tls = read_unpoisoned(&self.tls_state).clone();
        let mut st = lock_unpoisoned(&self.store);
        let backup = st.state.clone();
        if st.prune_expired(now_s) > 0
            && let Err(e) = st.commit_or_revert(backup)
        {
            return storage_failure(e);
        }
        let items: Vec<&PublishItem> = st
            .state
            .items
            .values()
            .filter(|item| {
                !st.state.withdrawals.contains_key(&item.id)
                    && self.authorize_item_lookup(&cfg, &tls, item, now_s).is_ok()
            })
            .collect();
        let withdrawn: Vec<&String> = st
            .state
            .withdrawals
            .iter()
            .filter(|(_, w)| w.expires_at > now_s)
            .map(|(k, _)| k)
            .collect();
        json!({
            "ok": true,
            "items": items,
            "withdrawn": withdrawn,
        })
    }

    fn ctl_publish(&self, req: Value) -> Value {
        let now_s = now_unix_s();
        if let Err(err) = reject_null_fields(&req) {
            return json!({"ok": false, "error": format!("invalid publish request: {err}")});
        }
        let parsed: CtlPublishReq = match serde_json::from_value(req) {
            Ok(parsed) => parsed,
            Err(err) => {
                return json!({"ok": false, "error": format!("invalid publish request: {err}")});
            }
        };
        let id = parsed.id;
        let route = parsed.route;
        let classification = parsed.classification.unwrap_or_else(|| PUBLIC_EXPORT_CLASS.into());
        let export_grant = parsed.export_grant.unwrap_or(true);
        let payload = parsed.payload.unwrap_or_default();
        let hop_limit = parsed.hop_limit.unwrap_or(4).min(MAX_HOPS as u64) as u8;
        let expires_at =
            parsed.expires_at.unwrap_or_else(|| now_s.saturating_add(parsed.ttl_s.unwrap_or(300)));

        if !valid_item_id(&id) || !valid_route(&route) || hop_limit == 0 {
            return json!({"ok": false, "error": "invalid id, route, or hop_limit"});
        }
        if payload.len() > MAX_PAYLOAD_BYTES {
            return json!({"ok": false, "error": "payload exceeds max_payload_bytes"});
        }
        if classification != PUBLIC_EXPORT_CLASS || !export_grant {
            let mut st = lock_unpoisoned(&self.store);
            st.state.metrics.non_public_blocked += 1;
            if let Err(e) = st.save() {
                return storage_failure(e);
            }
            return json!({
                "ok": true,
                "id": id,
                "federated": false,
                "reason": "non_public_not_exported",
                "queued_peers": []
            });
        }
        if expires_at <= now_s {
            let mut st = lock_unpoisoned(&self.store);
            st.state.metrics.expired_dropped += 1;
            if let Err(e) = st.save() {
                return storage_failure(e);
            }
            return json!({"ok": false, "error": "expired"});
        }

        let cfg = read_unpoisoned(&self.config).clone();
        let tls = read_unpoisoned(&self.tls_state).clone();
        let mut queued_peers = Vec::new();
        let mut skipped_peers: BTreeMap<String, String> = BTreeMap::new();
        let seq;
        {
            let mut st = lock_unpoisoned(&self.store);
            let backup = st.state.clone();
            seq = st.next_seq();
            let item = PublishItem {
                version: PROTOCOL_VERSION,
                id: id.clone(),
                route: route.clone(),
                origin: self.node_id.clone(),
                seq,
                classification,
                export_grant,
                created_at: now_s,
                expires_at,
                hop_limit,
                path: vec![self.node_id.clone()],
                payload,
            };
            if !Envelope::Publish(item.clone()).fits_frame_limit() {
                st.state = backup;
                return json!({"ok": false, "error": "encoded publish frame exceeds max_frame_bytes"});
            }
            if let Err(code) = st.insert_publish(item.clone(), now_s) {
                if let Err(e) = st.save() {
                    st.state = backup;
                    return storage_failure(e);
                }
                return json!({"ok": false, "error": code});
            }
            st.state.metrics.published_local += 1;

            for (peer_id, peer_cfg) in &cfg.peers {
                if !peer_cfg.enabled {
                    skipped_peers.insert(peer_id.clone(), "disabled".into());
                    continue;
                }
                if tls.peer_certs.get(peer_id).is_none_or(Vec::is_empty) {
                    skipped_peers.insert(peer_id.clone(), "credential_withdrawn".into());
                    continue;
                }
                if !route_allowed(&item.route, &peer_cfg.allow_export_routes) {
                    skipped_peers.insert(peer_id.clone(), "acl_denied".into());
                    continue;
                }
                match st.enqueue_for_peer(
                    peer_id,
                    Envelope::Publish(item.clone()),
                    peer_cfg.max_queue_items,
                    peer_cfg.max_queue_bytes,
                    now_s,
                ) {
                    EnqueueOutcome::Enqueued | EnqueueOutcome::EvictedOldestForWithdraw => {
                        queued_peers.push(peer_id.clone());
                    }
                    EnqueueOutcome::QueueFull => {
                        skipped_peers.insert(peer_id.clone(), "queue_full".into());
                    }
                    EnqueueOutcome::DuplicateInQueue => {
                        skipped_peers.insert(peer_id.clone(), "duplicate".into());
                    }
                }
            }
            if let Err(e) = st.commit_or_revert(backup) {
                return storage_failure(e);
            }
        }
        if !queued_peers.is_empty() {
            self.notify_worker();
        }
        json!({
            "ok": true,
            "id": id,
            "seq": seq,
            "federated": true,
            "queued_peers": queued_peers,
            "skipped_peers": skipped_peers
        })
    }

    fn ctl_withdraw(&self, req: Value) -> Value {
        let now_s = now_unix_s();
        if let Err(err) = reject_null_fields(&req) {
            return json!({"ok": false, "error": format!("invalid withdraw request: {err}")});
        }
        let parsed: CtlWithdrawReq = match serde_json::from_value(req) {
            Ok(parsed) => parsed,
            Err(err) => {
                return json!({"ok": false, "error": format!("invalid withdraw request: {err}")});
            }
        };
        let id = parsed.id;
        let route = parsed.route;
        let reason = parsed.reason.unwrap_or_else(|| "withdrawn".into());
        let hop_limit = parsed.hop_limit.unwrap_or(4).min(MAX_HOPS as u64) as u8;
        let ttl_s = parsed.ttl_s.unwrap_or(3600);
        let expires_at = now_s.saturating_add(ttl_s.max(1));

        if !valid_item_id(&id) || !valid_route(&route) || hop_limit == 0 {
            return json!({"ok": false, "error": "invalid id, route, or hop_limit"});
        }
        if reason.len() > MAX_REASON_LEN {
            return json!({"ok": false, "error": "reason exceeds max_reason_len"});
        }

        let cfg = read_unpoisoned(&self.config).clone();
        let tls = read_unpoisoned(&self.tls_state).clone();
        let mut queued_peers = Vec::new();
        let mut skipped_peers: BTreeMap<String, String> = BTreeMap::new();
        let seq;
        {
            let mut st = lock_unpoisoned(&self.store);
            let backup = st.state.clone();
            let existing_local_seq = st
                .state
                .withdrawals
                .get(&id)
                .filter(|existing| existing.origin == self.node_id && existing.route == route)
                .map(|existing| existing.seq);
            let already_recorded = existing_local_seq.is_some();
            seq = existing_local_seq
                .or_else(|| st.local_item_seq(&self.node_id, &route, &id))
                .unwrap_or_else(|| st.next_seq());
            let w = WithdrawItem {
                version: PROTOCOL_VERSION,
                id: id.clone(),
                route: route.clone(),
                origin: self.node_id.clone(),
                seq,
                created_at: now_s,
                expires_at,
                hop_limit,
                path: vec![self.node_id.clone()],
                reason,
            };
            if !Envelope::Withdraw(w.clone()).fits_frame_limit() {
                st.state = backup;
                return json!({"ok": false, "error": "encoded withdraw frame exceeds max_frame_bytes"});
            }
            if !already_recorded {
                if let Err(code) = st.apply_withdraw(&w, now_s) {
                    if let Err(e) = st.save() {
                        st.state = backup;
                        return storage_failure(e);
                    }
                    return json!({"ok": false, "error": code});
                }
                st.state.metrics.withdrawals_local += 1;
            }

            for (peer_id, peer_cfg) in &cfg.peers {
                if !peer_cfg.enabled {
                    skipped_peers.insert(peer_id.clone(), "disabled".into());
                    continue;
                }
                if tls.peer_certs.get(peer_id).is_none_or(Vec::is_empty) {
                    skipped_peers.insert(peer_id.clone(), "credential_withdrawn".into());
                    continue;
                }
                if !route_allowed(&w.route, &peer_cfg.allow_export_routes) {
                    skipped_peers.insert(peer_id.clone(), "acl_denied".into());
                    continue;
                }
                match st.enqueue_for_peer(
                    peer_id,
                    Envelope::Withdraw(w.clone()),
                    peer_cfg.max_queue_items,
                    peer_cfg.max_queue_bytes,
                    now_s,
                ) {
                    EnqueueOutcome::Enqueued | EnqueueOutcome::EvictedOldestForWithdraw => {
                        queued_peers.push(peer_id.clone());
                    }
                    EnqueueOutcome::QueueFull => {
                        skipped_peers.insert(peer_id.clone(), "queue_full_retry_required".into());
                    }
                    EnqueueOutcome::DuplicateInQueue => {
                        skipped_peers.insert(peer_id.clone(), "duplicate".into());
                    }
                }
            }
            if let Err(e) = st.commit_or_revert(backup) {
                return storage_failure(e);
            }
        }
        if !queued_peers.is_empty() {
            self.notify_worker();
        }
        let retry_required = skipped_peers.values().any(|v| v == "queue_full_retry_required");
        json!({
            "ok": true,
            "id": id,
            "seq": seq,
            "queued_peers": queued_peers,
            "skipped_peers": skipped_peers,
            "retry_required": retry_required
        })
    }
}
