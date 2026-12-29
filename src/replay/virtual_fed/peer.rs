//! In-memory virtual peer with durable store persistence and unified inbound frame handling.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;

use crate::fed::proto::{
    Envelope, EnvelopeKind, Frame, PublishItem, ValidationError, WithdrawItem, route_allowed,
    validate_inbound_publish, validate_inbound_withdraw,
};
use crate::fed::store::{DurableStore, EnqueueOutcome};
use crate::fed::{MAX_HOPS, PROTOCOL_VERSION, PUBLIC_EXPORT_CLASS};
use crate::replay::TRACKED_IDS;
use crate::replay::virtual_fed::model::{PeerSnapshot, SemanticMetrics};

const MAX_STORE_ITEMS: usize = 1024;
const MAX_STORE_BYTES: usize = 4 * 1024 * 1024;
const MAX_SEEN_ENTRIES: usize = 4096;
const DEFAULT_HOP_LIMIT: u8 = 4;
const EXPORT_TTL_FLOOR_S: u64 = 1;

#[derive(Debug, Clone)]
pub(crate) struct VirtualPeerPolicy {
    pub(crate) allow_import_routes: Vec<String>,
    pub(crate) allow_export_routes: Vec<String>,
    pub(crate) max_ttl_s: u64,
    pub(crate) max_item_bytes: usize,
    pub(crate) max_queue_items: usize,
    pub(crate) max_queue_bytes: usize,
}

pub(crate) struct VirtualPeer {
    pub(crate) node_id: String,
    pub(crate) dir: PathBuf,
    pub(crate) store: DurableStore,
    pub(crate) peers: BTreeMap<String, VirtualPeerPolicy>,
    pub(crate) partitioned: bool,
    pub(crate) max_store_items: usize,
    pub(crate) max_store_bytes: usize,
    pub(crate) max_seen_entries: usize,
}

enum InboundItem {
    Publish(PublishItem),
    Withdraw(WithdrawItem),
}

impl InboundItem {
    fn id(&self) -> &str {
        match self {
            InboundItem::Publish(item) => &item.id,
            InboundItem::Withdraw(item) => &item.id,
        }
    }

    fn route(&self) -> &str {
        match self {
            InboundItem::Publish(item) => &item.route,
            InboundItem::Withdraw(item) => &item.route,
        }
    }

    fn kind(&self) -> EnvelopeKind {
        match self {
            InboundItem::Publish(_) => EnvelopeKind::Publish,
            InboundItem::Withdraw(_) => EnvelopeKind::Withdraw,
        }
    }

    fn store_label(&self) -> &'static str {
        match self {
            InboundItem::Publish(_) => "publish",
            InboundItem::Withdraw(_) => "withdraw",
        }
    }

    fn acl_detail(&self) -> &'static str {
        match self {
            InboundItem::Publish(_) => "route denied by local import ACL",
            InboundItem::Withdraw(_) => "withdrawal route denied by local import ACL",
        }
    }

    fn validate(
        &self,
        auth_peer_id: &str,
        self_node_id: &str,
        now_s: u64,
        max_item_bytes: usize,
        max_ttl_s: u64,
    ) -> Result<(), ValidationError> {
        match self {
            InboundItem::Publish(item) => validate_inbound_publish(
                item,
                auth_peer_id,
                self_node_id,
                now_s,
                max_item_bytes,
                max_ttl_s,
            ),
            InboundItem::Withdraw(item) => {
                validate_inbound_withdraw(item, auth_peer_id, self_node_id, now_s, max_ttl_s)
            }
        }
    }

    fn apply(self, store: &mut DurableStore, now_s: u64) -> Result<(), &'static str> {
        match self {
            InboundItem::Publish(item) => store.insert_publish(item, now_s),
            InboundItem::Withdraw(item) => store.apply_withdraw(&item, now_s),
        }
    }
}

impl VirtualPeer {
    pub(crate) fn open(
        node_id: &str,
        dir: PathBuf,
        peers: BTreeMap<String, VirtualPeerPolicy>,
    ) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        let store = DurableStore::load(&dir, MAX_STORE_ITEMS, MAX_STORE_BYTES, MAX_SEEN_ENTRIES)?;
        Ok(Self {
            node_id: node_id.to_string(),
            dir,
            store,
            peers,
            partitioned: false,
            max_store_items: MAX_STORE_ITEMS,
            max_store_bytes: MAX_STORE_BYTES,
            max_seen_entries: MAX_SEEN_ENTRIES,
        })
    }

    /// Persist durable state to `state.json` and reload from disk to model a full process restart.
    pub(crate) fn restart(&mut self) -> io::Result<()> {
        self.store.save()?;
        self.store = DurableStore::load(
            &self.dir,
            self.max_store_items,
            self.max_store_bytes,
            self.max_seen_entries,
        )?;
        Ok(())
    }

    fn enqueue_export(
        store: &mut DurableStore,
        peer_id: &str,
        envelope: Envelope,
        policy: &VirtualPeerPolicy,
        now_s: u64,
    ) {
        match store.enqueue_for_peer(
            peer_id,
            envelope,
            policy.max_queue_items,
            policy.max_queue_bytes,
            now_s,
        ) {
            EnqueueOutcome::Enqueued
            | EnqueueOutcome::DuplicateInQueue
            | EnqueueOutcome::EvictedOldestForWithdraw => {}
            EnqueueOutcome::QueueFull => {
                // The store records queue_full_drops in its metrics; keep the export result explicit.
            }
        }
    }

    pub(crate) fn local_publish(
        &mut self,
        now_s: u64,
        id: &str,
        route: &str,
        ttl_s: u64,
        payload: &str,
    ) -> io::Result<PublishItem> {
        let backup = self.store.state.clone();
        let seq = self.store.next_seq();
        let item = PublishItem {
            version: PROTOCOL_VERSION,
            id: id.to_string(),
            route: route.to_string(),
            origin: self.node_id.clone(),
            seq,
            classification: PUBLIC_EXPORT_CLASS.to_string(),
            export_grant: true,
            created_at: now_s,
            expires_at: now_s.saturating_add(ttl_s),
            hop_limit: DEFAULT_HOP_LIMIT.min(MAX_HOPS),
            path: vec![self.node_id.clone()],
            payload: payload.to_string(),
        };
        self.store
            .insert_publish(item.clone(), now_s)
            .map_err(|code| io::Error::other(format!("local insert_publish failed: {code}")))?;
        self.store.state.metrics.published_local += 1;

        for (peer_id, policy) in &self.peers {
            if route_allowed(&item.route, &policy.allow_export_routes) {
                Self::enqueue_export(
                    &mut self.store,
                    peer_id,
                    Envelope::Publish(item.clone()),
                    policy,
                    now_s,
                );
            }
        }
        self.store.commit_or_revert(backup)?;
        Ok(item)
    }

    pub(crate) fn local_withdraw(
        &mut self,
        now_s: u64,
        id: &str,
        route: &str,
        reason: &str,
        ttl_s: u64,
    ) -> io::Result<WithdrawItem> {
        let backup = self.store.state.clone();
        let seq = self
            .store
            .local_item_seq(&self.node_id, route, id)
            .unwrap_or_else(|| self.store.next_seq());
        let withdrawal = WithdrawItem {
            version: PROTOCOL_VERSION,
            id: id.to_string(),
            route: route.to_string(),
            origin: self.node_id.clone(),
            seq,
            created_at: now_s,
            expires_at: now_s.saturating_add(ttl_s.max(EXPORT_TTL_FLOOR_S)),
            hop_limit: DEFAULT_HOP_LIMIT.min(MAX_HOPS),
            path: vec![self.node_id.clone()],
            reason: reason.to_string(),
        };
        self.store
            .apply_withdraw(&withdrawal, now_s)
            .map_err(|code| io::Error::other(format!("local apply_withdraw failed: {code}")))?;
        self.store.state.metrics.withdrawals_local += 1;

        for (peer_id, policy) in &self.peers {
            if route_allowed(&withdrawal.route, &policy.allow_export_routes) {
                Self::enqueue_export(
                    &mut self.store,
                    peer_id,
                    Envelope::Withdraw(withdrawal.clone()),
                    policy,
                    now_s,
                );
            }
        }
        self.store.commit_or_revert(backup)?;
        Ok(withdrawal)
    }

    pub(crate) fn prune_and_commit(&mut self, now_s: u64) -> io::Result<usize> {
        let backup = self.store.state.clone();
        let pruned = self.store.prune_expired(now_s);
        if pruned > 0 {
            self.store.commit_or_revert(backup)?;
        }
        Ok(pruned)
    }

    pub(crate) fn process_inbound_frame(
        &mut self,
        auth_peer_id: &str,
        frame: Frame,
        now_s: u64,
    ) -> io::Result<Frame> {
        match frame {
            Frame::Publish(item) => {
                self.process_inbound_item(auth_peer_id, InboundItem::Publish(item), now_s)
            }
            Frame::Withdraw(withdrawal) => {
                self.process_inbound_item(auth_peer_id, InboundItem::Withdraw(withdrawal), now_s)
            }
            _ => Ok(Frame::Error {
                code: "protocol_error".into(),
                detail: "unexpected frame type".into(),
            }),
        }
    }

    fn process_inbound_item(
        &mut self,
        auth_peer_id: &str,
        item: InboundItem,
        now_s: u64,
    ) -> io::Result<Frame> {
        let item_id = item.id().to_string();
        let Some(peer_cfg) = self.peers.get(auth_peer_id).cloned() else {
            self.store.state.metrics.acl_denied += 1;
            self.store.save()?;
            return Ok(Frame::Nack {
                id: item_id,
                code: "unknown_peer".into(),
                detail: "unknown peer".into(),
            });
        };

        if let Err(err) = item.validate(
            auth_peer_id,
            &self.node_id,
            now_s,
            peer_cfg.max_item_bytes,
            peer_cfg.max_ttl_s,
        ) {
            match (&item, err.code) {
                (InboundItem::Publish(_), "non_public_export") => {
                    self.store.state.metrics.non_public_blocked += 1
                }
                (InboundItem::Publish(_), "policy_rejected") => {
                    self.store.state.metrics.policy_rejected += 1
                }
                (_, "expired") => self.store.state.metrics.expired_dropped += 1,
                (_, "identity_mismatch") => self.store.state.metrics.identity_mismatches += 1,
                (_, "origin_mismatch") => self.store.state.metrics.origin_mismatches += 1,
                (_, "loop_detected") => self.store.state.metrics.loop_rejected += 1,
                _ => self.store.state.metrics.malformed_frames += 1,
            }
            self.store.save()?;
            return Ok(Frame::Nack { id: item_id, code: err.code.into(), detail: err.detail });
        }

        if !route_allowed(item.route(), &peer_cfg.allow_import_routes) {
            self.store.state.metrics.acl_denied += 1;
            self.store.save()?;
            return Ok(Frame::Nack {
                id: item_id,
                code: "unauthorized_route".into(),
                detail: item.acl_detail().into(),
            });
        }

        let kind = item.kind();
        let store_label = item.store_label();
        let backup = self.store.state.clone();
        if let Err(code) = item.apply(&mut self.store, now_s) {
            self.store.save()?;
            return Ok(Frame::Nack {
                id: item_id,
                code: code.into(),
                detail: format!("store rejected {store_label}: {code}"),
            });
        }
        match kind {
            EnvelopeKind::Publish => self.store.state.metrics.accepted_in += 1,
            EnvelopeKind::Withdraw => self.store.state.metrics.withdrawals_accepted += 1,
        }
        self.store.commit_or_revert(backup)?;
        Ok(Frame::Ack { id: item_id, kind })
    }

    fn item_status(&mut self, id: &str, now_s: u64) -> io::Result<String> {
        self.prune_and_commit(now_s)?;
        let status = if let Some(item) = self.store.state.items.get(id) {
            if self.store.state.withdrawals.contains_key(id) {
                "withdrawn"
            } else if item.expires_at <= now_s {
                "expired"
            } else {
                "active"
            }
        } else if self
            .store
            .state
            .withdrawals
            .get(id)
            .is_some_and(|withdrawal| withdrawal.expires_at > now_s)
        {
            "withdrawn"
        } else if self.store.state.seen_items.contains_key(id) {
            "expired"
        } else {
            "missing"
        };
        Ok(status.to_string())
    }

    pub(crate) fn snapshot(
        &mut self,
        peer_queue_target: Option<&str>,
        now_s: u64,
    ) -> io::Result<PeerSnapshot> {
        self.prune_and_commit(now_s)?;
        let mut items_status = BTreeMap::new();
        let mut active_payloads = BTreeMap::new();
        for id in TRACKED_IDS {
            let status = self.item_status(id, now_s)?;
            if status == "active"
                && let Some(item) = self.store.state.items.get(id)
            {
                active_payloads.insert(id.to_string(), item.payload.clone());
            }
            items_status.insert(id.to_string(), status);
        }
        let queue_items = peer_queue_target
            .and_then(|peer_id| self.store.state.queues.get(peer_id))
            .map(|queue| queue.entries.len())
            .unwrap_or(0);
        Ok(PeerSnapshot {
            node_id: self.node_id.clone(),
            items_status,
            active_payloads,
            queue_items,
            metrics: SemanticMetrics::from(&self.store.state.metrics),
        })
    }
}
