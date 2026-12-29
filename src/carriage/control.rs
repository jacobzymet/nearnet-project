//! Carriage control request handlers for publish, revocation, query, and node status.
//!
//! Publish requests enter the durable journal before any Vault mutation.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use crate::carriage::filter::check_bundle_public_carriable;
use crate::carriage::journal::{Applied, Submission};
use crate::carriage::node::{CarriageNode, CarriageRecord};
use crate::fed::proto::{PublishItem, now_unix_s, valid_item_id, valid_route};
use crate::fed::{MAX_HOPS, MAX_PAYLOAD_BYTES, PROTOCOL_VERSION, PUBLIC_EXPORT_CLASS};
use crate::util::{lock_unpoisoned, read_unpoisoned, write_unpoisoned};
use crate::vault::crypto::sha256_hex;
use crate::vault::model::{AclRule, SignedBundle, SignedRevocation};
use crate::vault::policy::normalize_origin;

/// Derive a deterministic, bounded federation transport ID from a Vault record identifier.
/// Preserves the readable `<kind>:<origin>:<record_id>` form whenever `record_id` contains no `:`
/// (so `<origin>` with an optional `:port` cannot collide with a colon inside `<record_id>`)
/// and the combined string satisfies `fed::proto::valid_item_id`. Otherwise falls back to a
/// domain-separated SHA-256 digest (`<kind>-sha256:<hex>`).
pub(crate) fn derive_transport_id(kind: &str, origin: &str, record_id: &str) -> String {
    let norm_origin = normalize_origin(origin).unwrap_or_else(|_| origin.to_ascii_lowercase());
    let direct = format!("{kind}:{norm_origin}:{record_id}");
    if !record_id.contains(':') && valid_item_id(&direct) {
        return direct;
    }
    let material =
        format!("{kind}\0{}:{norm_origin}\0{}:{record_id}", norm_origin.len(), record_id.len());
    format!("{kind}-sha256:{}", sha256_hex(material.as_bytes()))
}

fn storage_error(error: std::io::Error) -> Value {
    json!({"ok": false, "code": "storage_error", "error": error.to_string()})
}

impl CarriageNode {
    fn ctl_publish(&self, req: Value, is_revocation: bool) -> Value {
        let route = req.get("route").and_then(Value::as_str).unwrap_or("");
        let hop_limit =
            req.get("hop_limit").and_then(Value::as_u64).unwrap_or(4).min(MAX_HOPS as u64) as u8;
        let ttl_s = req.get("ttl_s").and_then(Value::as_u64).unwrap_or(if is_revocation {
            3600
        } else {
            600
        });
        if !valid_route(route) || hop_limit == 0 {
            return json!({"ok": false, "code": "invalid_route", "error": "invalid route or hop_limit"});
        }

        let now = now_unix_s();
        let mut expires_at = now.saturating_add(ttl_s.max(1));
        let (id, record) = if is_revocation {
            let revocation: SignedRevocation = match serde_json::from_value(
                req["revocation"].clone(),
            ) {
                Ok(revocation) => revocation,
                Err(error) => {
                    return json!({"ok": false, "code": "unprotected_payload_rejected", "error": error.to_string()});
                }
            };
            let id = derive_transport_id(
                "rev",
                &revocation.payload.origin,
                &revocation.payload.revocation_id,
            );
            (id, CarriageRecord::SignedRevocation { revocation })
        } else {
            let bundle: SignedBundle = match serde_json::from_value(req["bundle"].clone()) {
                Ok(bundle) => bundle,
                Err(error) => {
                    let detail = format!("invalid or missing SignedBundle: {error}");
                    let mut inner = lock_unpoisoned(&self.inner);
                    inner.state.metrics.unprotected_payload_rejected += 1;
                    inner.state.push_event(
                        "publish_bundle",
                        "malformed",
                        "rejected_unprotected",
                        &detail,
                    );
                    if let Err(error) = inner.state.save(&inner.state_path) {
                        return storage_error(error);
                    }
                    return json!({"ok": false, "code": "unprotected_payload_rejected", "error": detail});
                }
            };
            let id =
                derive_transport_id("bundle", &bundle.payload.origin, &bundle.payload.bundle_id);
            if let Err(reason) = check_bundle_public_carriable(&bundle) {
                let mut inner = lock_unpoisoned(&self.inner);
                inner.state.metrics.non_public_item_rejected += 1;
                inner.state.push_event("publish_bundle", &id, "rejected_non_public", &reason);
                if let Err(error) = inner.state.save(&inner.state_path) {
                    return storage_error(error);
                }
                return json!({"ok": false, "code": "non_public_item_rejected", "error": reason});
            }
            expires_at = expires_at.min(bundle.payload.expires_at);
            (id, CarriageRecord::SignedBundle { bundle })
        };

        if !valid_item_id(&id) {
            return json!({"ok": false, "code": "invalid_grant", "error": "invalid transport item ID"});
        }
        if expires_at <= now {
            return json!({"ok": false, "code": "expired", "error": "bundle already expired"});
        }
        let payload = match serde_json::to_string(&record) {
            Ok(payload) if payload.len() <= MAX_PAYLOAD_BYTES => payload,
            Ok(_) => {
                return json!({"ok": false, "code": "payload_too_large", "error": "exceeds MAX_PAYLOAD_BYTES"});
            }
            Err(error) => {
                return json!({"ok": false, "code": "encode_error", "error": error.to_string()});
            }
        };
        let now_s = req.get("now").and_then(Value::as_u64).unwrap_or(now);
        let uncertainty = req.get("uncertainty").and_then(Value::as_u64).unwrap_or(0);
        let item = PublishItem {
            version: PROTOCOL_VERSION,
            id: id.clone(),
            route: route.into(),
            origin: self.node.node_id.clone(),
            seq: 0,
            classification: PUBLIC_EXPORT_CLASS.into(),
            export_grant: true,
            created_at: now,
            expires_at,
            hop_limit,
            path: vec![self.node.node_id.clone()],
            payload,
        };
        if !crate::fed::proto::Envelope::Publish(item.clone()).fits_frame_limit() {
            return json!({"ok": false, "code": "payload_too_large", "error": "encoded carriage frame exceeds MAX_FRAME_BYTES"});
        }
        let Submission { outcome, queued_peers, pending_peers, skipped_peers, forward_denied } =
            match self.submit_archive(item, &record, now_s, uncertainty) {
                Ok(submission) => submission,
                Err(error) => return storage_error(error),
            };

        match outcome {
            Ok(Applied::Bundle(report)) => {
                let mut response = json!({
                    "ok": true,
                    "fed_id": id,
                    "stored_locally": true,
                    "forwarded": !queued_peers.is_empty(),
                    "ingest": report,
                    "queued_peers": queued_peers,
                    "pending_peers": pending_peers,
                    "skipped_peers": skipped_peers,
                });
                if forward_denied {
                    response["code"] = json!("acl_forward_denied");
                }
                response
            }
            Ok(Applied::Revocation(applied)) => json!({
                "ok": true,
                "fed_id": id,
                "revocation": applied,
                "queued_peers": queued_peers,
                "pending_peers": pending_peers,
                "skipped_peers": skipped_peers,
            }),
            Ok(Applied::Pending { ticket, detail }) => json!({
                "ok": true,
                "accepted_pending": true,
                "status": "accepted_pending",
                "fed_id": id,
                "ticket": ticket,
                "detail": detail,
            }),
            Err(rejection) => {
                json!({"ok": false, "code": rejection.code, "error": rejection.detail})
            }
        }
    }

    pub(crate) fn ctl_query(&self, req: Value) -> Value {
        // Ensure any delivered inbound items/revocations are verified & applied BEFORE serving!
        if let Err(error) = self.process_inbound_items() {
            return storage_error(error);
        }

        let origin = req.get("origin").and_then(Value::as_str).unwrap_or("");
        let path = req.get("path").and_then(Value::as_str).unwrap_or("/");
        let audience = req.get("audience").and_then(Value::as_str).unwrap_or("mars-region");
        let now = req.get("now").and_then(Value::as_u64).unwrap_or_else(now_unix_s);
        let uncertainty = req.get("uncertainty").and_then(Value::as_u64).unwrap_or(0);
        let headers: BTreeMap<String, String> = req
            .get("headers")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();

        let mut inner = lock_unpoisoned(&self.inner);
        let res = inner.vault.query(origin, path, audience, now, uncertainty, &headers);
        if res.allowed {
            inner.state.metrics.queries_served += 1;
        } else {
            inner.state.metrics.queries_denied += 1;
        }
        if let Err(error) = inner.state.save(&inner.state_path) {
            return storage_error(error);
        }
        serde_json::to_value(res).unwrap_or_else(|e| json!({"ok": false, "error": e.to_string()}))
    }

    pub(crate) fn status_json(&self) -> Value {
        if let Err(error) = self.process_inbound_items() {
            return storage_error(error);
        }
        let now_s = now_unix_s();
        let (
            fed_items_count,
            fed_withdrawals_count,
            fed_queues,
            fed_metrics,
            archive_inbox_count,
            archive_outbox_count,
        ) = {
            let mut st = lock_unpoisoned(&self.node.store);
            let backup = st.state.clone();
            if st.prune_expired(now_s) > 0
                && let Err(error) = st.commit_or_revert(backup)
            {
                return storage_error(error);
            }
            let queues: BTreeMap<String, Value> = st
                .state
                .queues
                .iter()
                .map(|(k, q)| (k.clone(), json!({"items": q.entries.len(), "bytes": q.bytes})))
                .collect();
            let inbox =
                st.state.archive_work.values().filter(|work| work.targets.is_none()).count();
            (
                st.state.items.len(),
                st.state.withdrawals.len(),
                queues,
                st.state.metrics.clone(),
                inbox,
                st.state.archive_work.len() - inbox,
            )
        };
        let partitioned: Vec<String> =
            read_unpoisoned(&self.node.partitioned_peers).iter().cloned().collect();
        let fed_addr = read_unpoisoned(&self.node.fed_addr).clone();
        let carriage_ctl_addr = lock_unpoisoned(&self.carriage_ctl_addr).clone();

        let inner = lock_unpoisoned(&self.inner);
        json!({
            "ok": true,
            "node_id": self.node.node_id,
            "fed_addr": fed_addr,
            "carriage_ctl_addr": carriage_ctl_addr,
            "partitioned": partitioned,
            "fed_items_count": fed_items_count,
            "fed_withdrawals_count": fed_withdrawals_count,
            "fed_queues": fed_queues,
            "fed_metrics": fed_metrics,
            "archive_inbox_count": archive_inbox_count,
            "archive_outbox_count": archive_outbox_count,
            "archive_error": Value::Null,
            "vault_items_count": inner.vault.state.items.len(),
            "vault_revocations_count": inner.vault.state.revocations.len(),
            "vault_publishers_count": inner.vault.state.publishers.len(),
            "vault_max_bundle_version": inner.vault.state.max_bundle_version,
            "vault_max_revocation_seq": inner.vault.state.max_revocation_seq,
            "carriage_metrics": inner.state.metrics,
            "recent_events": inner.state.events,
        })
    }

    pub(crate) fn handle_ctl_request(&self, req: Value) -> Value {
        let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or("");
        match cmd {
            "status" => self.status_json(),
            "add_publisher" => {
                let id = req.get("publisher_id").and_then(Value::as_str).unwrap_or("").to_string();
                let pk =
                    req.get("public_key_hex").and_then(Value::as_str).unwrap_or("").to_string();
                let origins: Vec<String> = req
                    .get("allowed_origins")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                if id.is_empty() || pk.is_empty() || origins.is_empty() {
                    return json!({"ok": false, "error": "missing publisher_id, public_key_hex, or allowed_origins"});
                }
                let mut inner = lock_unpoisoned(&self.inner);
                match inner.vault.add_publisher(id.clone(), pk, origins) {
                    Ok(()) => json!({"ok": true, "publisher_id": id}),
                    Err(e) => json!({"ok": false, "error": e.to_string()}),
                }
            }
            "set_acl" => {
                let Some(origin) = req.get("origin").and_then(Value::as_str) else {
                    return json!({"ok": false, "error": "missing origin"});
                };
                let rule = AclRule {
                    origin: origin.to_string(),
                    path_prefix: req
                        .get("path_prefix")
                        .and_then(Value::as_str)
                        .unwrap_or("/")
                        .to_string(),
                    audience: req
                        .get("audience")
                        .and_then(Value::as_str)
                        .unwrap_or("*")
                        .to_string(),
                    reach: req.get("reach").and_then(Value::as_bool).unwrap_or(false),
                    store: req.get("store").and_then(Value::as_bool).unwrap_or(false),
                    serve: req.get("serve").and_then(Value::as_bool).unwrap_or(false),
                    forward: req.get("forward").and_then(Value::as_bool).unwrap_or(false),
                };
                let mut inner = lock_unpoisoned(&self.inner);
                match inner.vault.set_acl(rule.clone()) {
                    Ok(()) => json!({"ok": true, "rule": rule}),
                    Err(e) => json!({"ok": false, "error": e.to_string()}),
                }
            }
            "publish_bundle" => self.ctl_publish(req, false),
            "publish_revocation" => self.ctl_publish(req, true),
            "query" => self.ctl_query(req),
            "sync" => {
                let processed = self.process_inbound_items();
                self.node.flush_all_peers();
                match processed
                    .and_then(|processed| self.process_inbound_items().map(|next| processed + next))
                {
                    Ok(processed) => json!({"ok": true, "processed": processed}),
                    Err(error) => storage_error(error),
                }
            }
            "partition" => {
                let peer = req.get("peer_id").and_then(Value::as_str).unwrap_or("*");
                write_unpoisoned(&self.node.partitioned_peers).insert(peer.to_string());
                json!({"ok": true, "partitioned": peer})
            }
            "heal" => {
                let peer = req.get("peer_id").and_then(Value::as_str).unwrap_or("*");
                if peer == "*" {
                    write_unpoisoned(&self.node.partitioned_peers).clear();
                } else {
                    write_unpoisoned(&self.node.partitioned_peers).remove(peer);
                }
                self.node.notify_worker();
                self.node.notify_archive_worker();
                json!({"ok": true, "healed": peer})
            }
            "reload" => match self.node.reload() {
                Ok(()) => {
                    self.node.disable_blind_transit();
                    json!({"ok": true})
                }
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            },
            "shutdown" => {
                self.shutdown.store(true, Ordering::SeqCst);
                self.node.shutdown.store(true, Ordering::SeqCst);
                self.node.notify_worker();
                self.node.notify_archive_worker();
                json!({"ok": true})
            }
            other => json!({
                "ok": false,
                "code": "unknown_or_forbidden_cmd",
                "error": format!("unknown or forbidden carriage cmd: {other}")
            }),
        }
    }
}
