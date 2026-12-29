//! Persistent federation store: items, withdrawals, replay watermarks, peer queues, and limits.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::proto::{Envelope, PublishItem, WithdrawItem};
use crate::fs_util::write_atomic;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WithdrawalRecord {
    pub id: String,
    pub route: String,
    pub origin: String,
    pub seq: u64,
    pub created_at: u64,
    pub expires_at: u64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeenRecord {
    pub origin: String,
    #[serde(default)]
    pub route: String,
    #[serde(default)]
    pub seq: u64,
    pub expires_at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Metrics {
    pub published_local: u64,
    pub accepted_in: u64,
    pub delivered_out: u64,
    pub withdrawals_local: u64,
    pub withdrawals_accepted: u64,
    pub acl_denied: u64,
    pub non_public_blocked: u64,
    pub replay_rejected: u64,
    pub expired_dropped: u64,
    pub withdrawn_rejected: u64,
    pub tls_rejected: u64,
    pub malformed_frames: u64,
    pub policy_rejected: u64,
    pub queue_full_drops: u64,
    pub identity_mismatches: u64,
    pub origin_mismatches: u64,
    pub loop_rejected: u64,
    pub remote_nacks: u64,
    pub reloads: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PeerQueue {
    pub entries: VecDeque<Envelope>,
    pub bytes: usize,
}

/// Carriage custody lives in the same journal as transport replay state and peer queues.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ArchiveWork {
    pub item: PublishItem,
    pub local_clock: Option<(u64, u64)>,
    /// None until Vault processing finishes. Thereafter only peers still awaiting enqueue.
    pub targets: Option<BTreeSet<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PersistentState {
    pub next_seq: u64,
    pub items: BTreeMap<String, PublishItem>,
    pub withdrawals: BTreeMap<String, WithdrawalRecord>,
    #[serde(default)]
    pub route_withdraw_watermarks: BTreeMap<String, BTreeMap<String, u64>>,
    pub seen_items: BTreeMap<String, SeenRecord>,
    pub queues: BTreeMap<String, PeerQueue>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pending_withdrawals: BTreeMap<String, VecDeque<WithdrawItem>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) archive_work: BTreeMap<u64, ArchiveWork>,
    pub metrics: Metrics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnqueueOutcome {
    Enqueued,
    DuplicateInQueue,
    EvictedOldestForWithdraw,
    QueueFull,
}

pub struct DurableStore {
    path: PathBuf,
    pub state: PersistentState,
    pub max_store_items: usize,
    pub max_store_bytes: usize,
    pub max_seen_entries: usize,
}

impl DurableStore {
    pub fn load(
        dir: &Path,
        max_store_items: usize,
        max_store_bytes: usize,
        max_seen_entries: usize,
    ) -> io::Result<Self> {
        let path = dir.join("state.json");
        let state = if path.exists() {
            let raw = fs::read(&path)?;
            serde_json::from_slice(&raw)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
        } else {
            PersistentState::default()
        };
        Ok(Self { path, state, max_store_items, max_store_bytes, max_seen_entries })
    }

    pub fn save(&self) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(&self.state).map_err(io::Error::other)?;
        write_atomic(&self.path, &bytes)
    }

    /// Persist state durably; on I/O failure restore `backup` so in-memory state
    /// does not diverge from disk, and return the error to the caller.
    pub fn commit_or_revert(&mut self, backup: PersistentState) -> io::Result<()> {
        if let Err(e) = self.save() {
            self.state = backup;
            return Err(e);
        }
        Ok(())
    }

    pub fn route_withdraw_watermark(&self, origin: &str, route: &str) -> u64 {
        self.state
            .route_withdraw_watermarks
            .get(origin)
            .and_then(|routes| routes.get(route))
            .copied()
            .unwrap_or(0)
    }

    pub fn watermark_count(&self) -> usize {
        self.state.route_withdraw_watermarks.values().map(BTreeMap::len).sum()
    }

    pub fn is_seq_withdrawn(&self, origin: &str, route: &str, seq: u64) -> bool {
        let wm = self.route_withdraw_watermark(origin, route);
        wm > 0 && seq <= wm
    }

    fn advance_route_watermark(&mut self, origin: &str, route: &str, seq: u64) {
        let entry = self
            .state
            .route_withdraw_watermarks
            .entry(origin.to_string())
            .or_default()
            .entry(route.to_string())
            .or_insert(0);
        if seq > *entry {
            *entry = seq;
        }
    }

    /// Highest watermark value that can be folded for `(origin, route)` without withdrawing a
    /// live item or pending publish that still has a lower or equal sequence number.
    fn safe_watermark_ceiling(
        &self,
        origin: &str,
        route: &str,
        withdrawing_id: Option<&str>,
    ) -> u64 {
        let mut min_live: Option<u64> = None;
        let mut consider = |item: &PublishItem| {
            if Some(item.id.as_str()) == withdrawing_id {
                return;
            }
            if item.origin == origin && item.route == route {
                min_live = Some(min_live.map_or(item.seq, |current| current.min(item.seq)));
            }
        };
        for item in self.state.items.values() {
            consider(item);
        }
        for work in self.state.archive_work.values() {
            consider(&work.item);
        }
        for queue in self.state.queues.values() {
            for env in &queue.entries {
                if let Envelope::Publish(item) = env {
                    consider(item);
                }
            }
        }
        match min_live {
            Some(seq) => seq.saturating_sub(1),
            None => u64::MAX,
        }
    }

    fn try_fold_withdrawal(&mut self, rec: &WithdrawalRecord) -> bool {
        let ceiling = self.safe_watermark_ceiling(&rec.origin, &rec.route, Some(&rec.id));
        let foldable = rec.seq.min(ceiling);
        self.advance_route_watermark(&rec.origin, &rec.route, foldable);
        foldable >= rec.seq
    }

    fn has_route_watermark_slot(&self, origin: &str, route: &str) -> bool {
        self.state
            .route_withdraw_watermarks
            .get(origin)
            .is_some_and(|routes| routes.contains_key(route))
    }

    /// Recover the publish sequence even after expiry, while the replay record survives.
    pub fn local_item_seq(&self, origin: &str, route: &str, id: &str) -> Option<u64> {
        self.state
            .items
            .get(id)
            .filter(|item| item.origin == origin && item.route == route && item.seq > 0)
            .map(|item| item.seq)
            .or_else(|| {
                self.state
                    .seen_items
                    .get(id)
                    .filter(|rec| rec.origin == origin && rec.route == route && rec.seq > 0)
                    .map(|rec| rec.seq)
            })
    }

    pub fn next_seq(&mut self) -> u64 {
        self.state.next_seq = self.state.next_seq.saturating_add(1);
        self.state.next_seq
    }

    pub fn store_bytes(&self) -> usize {
        self.state
            .items
            .values()
            .chain(self.state.archive_work.values().map(|work| &work.item))
            .map(|item| item.payload.len())
            .sum()
    }

    pub(crate) fn stage_archive(
        &mut self,
        item_id: &str,
        local_clock: Option<(u64, u64)>,
    ) -> Option<u64> {
        let item = self.state.items.remove(item_id)?;
        let ticket = self.next_seq();
        self.state.archive_work.insert(ticket, ArchiveWork { item, local_clock, targets: None });
        Some(ticket)
    }

    fn prune_expired_seen(&mut self, now_s: u64) -> usize {
        let old: Vec<String> = self
            .state
            .seen_items
            .iter()
            .filter(|(_, rec)| rec.expires_at <= now_s)
            .map(|(id, _)| id.clone())
            .collect();
        let count = old.len();
        for id in old {
            self.state.seen_items.remove(&id);
        }
        count
    }

    pub fn prune_expired(&mut self, now_s: u64) -> usize {
        let mut expired_items = 0usize;
        let expired_ids: Vec<String> = self
            .state
            .items
            .iter()
            .filter(|(_, item)| item.expires_at <= now_s)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired_ids {
            self.state.items.remove(&id);
            expired_items += 1;
        }

        // Prune expired withdrawal tombstones while folding their sequence into the
        // monotone (origin, route) withdrawal watermark so stale items cannot resurrect.
        let expired_withdrawals: Vec<WithdrawalRecord> = self
            .state
            .withdrawals
            .values()
            .filter(|rec| rec.expires_at <= now_s)
            .cloned()
            .collect();
        let mut pruned_withdrawals = 0usize;
        for rec in expired_withdrawals {
            // Only retire a tombstone once its full sequence can be folded without withdrawing
            // live or queued publishes on the same (origin, route). Otherwise keep it (possibly
            // having advanced the watermark partially) until it becomes safe to fold.
            if self.try_fold_withdrawal(&rec) {
                self.state.withdrawals.remove(&rec.id);
                pruned_withdrawals += 1;
            }
        }

        // Only prune expired seen entries if we exceed max_seen_entries.
        let pruned_seen = if self.state.seen_items.len() > self.max_seen_entries {
            self.prune_expired_seen(now_s)
        } else {
            0
        };
        for q in self.state.queues.values_mut() {
            let before = q.entries.len();
            q.entries.retain(|env| env.expires_at() > now_s);
            let dropped = before - q.entries.len();
            if dropped > 0 {
                q.bytes = q.entries.iter().map(Envelope::encoded_len).sum();
                expired_items += dropped;
            }
        }
        let mut empty_pending_peers = Vec::new();
        for (peer_id, pending) in &mut self.state.pending_withdrawals {
            let before = pending.len();
            pending.retain(|w| w.expires_at > now_s);
            expired_items += before - pending.len();
            if pending.is_empty() {
                empty_pending_peers.push(peer_id.clone());
            }
        }
        for peer_id in empty_pending_peers {
            self.state.pending_withdrawals.remove(&peer_id);
        }
        if expired_items > 0 {
            self.state.metrics.expired_dropped += expired_items as u64;
        }
        expired_items + pruned_withdrawals + pruned_seen
    }

    pub fn insert_publish(&mut self, item: PublishItem, now_s: u64) -> Result<(), &'static str> {
        self.prune_expired(now_s);
        if self.state.withdrawals.contains_key(&item.id)
            || self.is_seq_withdrawn(&item.origin, &item.route, item.seq)
        {
            self.state.metrics.withdrawn_rejected += 1;
            return Err("withdrawn");
        }
        let existing_origin =
            self.state.seen_items.get(&item.id).map(|seen| &seen.origin).or_else(|| {
                self.state
                    .archive_work
                    .values()
                    .find(|work| work.item.id == item.id)
                    .map(|work| &work.item.origin)
            });
        if let Some(origin) = existing_origin {
            if origin != &item.origin {
                self.state.metrics.origin_mismatches += 1;
                return Err("origin_mismatch");
            }
            self.state.metrics.replay_rejected += 1;
            return Err("duplicate_replay");
        }
        if self.state.seen_items.len() >= self.max_seen_entries {
            self.prune_expired_seen(now_s);
            if self.state.seen_items.len() >= self.max_seen_entries {
                self.state.metrics.policy_rejected += 1;
                return Err("store_full");
            }
        }
        if self.state.items.len() + self.state.archive_work.len() >= self.max_store_items
            || self.store_bytes() + item.payload.len() > self.max_store_bytes
        {
            self.state.metrics.policy_rejected += 1;
            return Err("store_full");
        }
        self.state.seen_items.insert(
            item.id.clone(),
            SeenRecord {
                origin: item.origin.clone(),
                route: item.route.clone(),
                seq: item.seq,
                expires_at: item.expires_at,
            },
        );
        self.state.items.insert(item.id.clone(), item);
        Ok(())
    }

    pub fn apply_withdraw(&mut self, w: &WithdrawItem, now_s: u64) -> Result<(), &'static str> {
        self.prune_expired(now_s);
        if let Some(existing) = self.state.withdrawals.get(&w.id) {
            if existing.origin != w.origin {
                self.state.metrics.origin_mismatches += 1;
                return Err("origin_mismatch");
            }
            self.state.metrics.replay_rejected += 1;
            return Err("duplicate_replay");
        }
        if let Some(item) = self.state.items.get(&w.id) {
            if item.origin != w.origin {
                self.state.metrics.origin_mismatches += 1;
                return Err("origin_mismatch");
            }
            if item.route != w.route {
                self.state.metrics.acl_denied += 1;
                return Err("unauthorized_route");
            }
            if w.seq < item.seq {
                self.state.metrics.replay_rejected += 1;
                return Err("stale_sequence");
            }
        }
        if let Some(seen) = self.state.seen_items.get(&w.id) {
            if seen.origin != w.origin {
                self.state.metrics.origin_mismatches += 1;
                return Err("origin_mismatch");
            }
            if !seen.route.is_empty() && seen.route != w.route {
                self.state.metrics.acl_denied += 1;
                return Err("unauthorized_route");
            }
        }

        // If this withdrawal's sequence is already covered by a folded monotone watermark
        // and no active item with this id remains, treat it as a replay rather than thrashing.
        if self.is_seq_withdrawn(&w.origin, &w.route, w.seq)
            && !self.state.items.contains_key(&w.id)
        {
            self.state.metrics.replay_rejected += 1;
            return Err("duplicate_replay");
        }

        // Conservatively bound withdrawal tombstones and monotone route watermarks with no silent rollback.
        if self.max_seen_entries == 0 {
            self.state.metrics.policy_rejected += 1;
            return Err("store_full");
        }
        let need_new_wm_slot = !self.has_route_watermark_slot(&w.origin, &w.route);
        if need_new_wm_slot && self.watermark_count() >= self.max_seen_entries {
            self.state.metrics.policy_rejected += 1;
            return Err("store_full");
        }

        // If withdrawal tombstone map is at capacity, fold the earliest-expiring record that can
        // be safely folded into its monotone route watermark before removing it. Never drop
        // protection or over-withdraw live items; fail closed when no victim can be folded.
        while self.state.withdrawals.len() >= self.max_seen_entries {
            let victim = self
                .state
                .withdrawals
                .values()
                .filter(|rec| {
                    self.safe_watermark_ceiling(&rec.origin, &rec.route, Some(&rec.id)) >= rec.seq
                })
                .min_by(|a, b| {
                    a.expires_at
                        .cmp(&b.expires_at)
                        .then_with(|| a.seq.cmp(&b.seq))
                        .then_with(|| a.id.cmp(&b.id))
                })
                .cloned();
            let Some(victim) = victim else {
                self.state.metrics.policy_rejected += 1;
                return Err("store_full");
            };
            let vid = victim.id.clone();
            let victim_needs_slot = !self.has_route_watermark_slot(&victim.origin, &victim.route);
            let extra_slots = usize::from(victim_needs_slot)
                + usize::from(
                    need_new_wm_slot && (victim.origin != w.origin || victim.route != w.route),
                );
            if self.watermark_count() + extra_slots > self.max_seen_entries {
                self.state.metrics.policy_rejected += 1;
                return Err("store_full");
            }
            self.advance_route_watermark(&victim.origin, &victim.route, victim.seq);
            self.state.withdrawals.remove(&vid);
        }

        // Reserve monotone watermark slot for (origin, route) without lowering any existing watermark.
        self.advance_route_watermark(&w.origin, &w.route, 0);

        // Remove active item and any queued publish envelopes for this id.
        self.state.items.remove(&w.id);
        for q in self.state.queues.values_mut() {
            let before = q.entries.len();
            q.entries.retain(|env| !(matches!(env, Envelope::Publish(_)) && env.id() == w.id));
            if q.entries.len() != before {
                q.bytes = q.entries.iter().map(Envelope::encoded_len).sum();
            }
        }
        self.state.withdrawals.insert(
            w.id.clone(),
            WithdrawalRecord {
                id: w.id.clone(),
                route: w.route.clone(),
                origin: w.origin.clone(),
                seq: w.seq,
                created_at: w.created_at,
                expires_at: w.expires_at,
                reason: w.reason.clone(),
            },
        );
        Ok(())
    }

    pub fn enqueue_for_peer(
        &mut self,
        peer_id: &str,
        env: Envelope,
        max_items: usize,
        max_bytes: usize,
        now_s: u64,
    ) -> EnqueueOutcome {
        self.try_enqueue(peer_id, env, max_items, max_bytes, now_s, true)
    }

    pub(crate) fn enqueue_archive(
        &mut self,
        peer_id: &str,
        env: Envelope,
        max_items: usize,
        max_bytes: usize,
        now_s: u64,
    ) -> EnqueueOutcome {
        self.try_enqueue(peer_id, env, max_items, max_bytes, now_s, false)
    }

    fn try_enqueue(
        &mut self,
        peer_id: &str,
        env: Envelope,
        max_items: usize,
        max_bytes: usize,
        now_s: u64,
        count_full_drop: bool,
    ) -> EnqueueOutcome {
        let q = self.state.queues.entry(peer_id.to_string()).or_default();
        // Prune expired items in this queue first.
        let before = q.entries.len();
        q.entries.retain(|e| e.expires_at() > now_s);
        let dropped = before - q.entries.len();
        if dropped > 0 {
            q.bytes = q.entries.iter().map(Envelope::encoded_len).sum();
            self.state.metrics.expired_dropped += dropped as u64;
        }
        // Avoid queueing exact duplicates.
        if q.entries.iter().any(|e| e.id() == env.id() && e.is_withdraw() == env.is_withdraw()) {
            return EnqueueOutcome::DuplicateInQueue;
        }
        let need = env.encoded_len();
        if need > max_bytes || max_items == 0 {
            self.state.metrics.queue_full_drops += u64::from(count_full_drop);
            return EnqueueOutcome::QueueFull;
        }
        if q.entries.len() < max_items && q.bytes + need <= max_bytes {
            q.bytes += need;
            q.entries.push_back(env);
            return EnqueueOutcome::Enqueued;
        }
        // Withdrawals may evict oldest pending Publish items so revocation is not starved.
        if env.is_withdraw() {
            let mut evicted = false;
            while (q.entries.len() >= max_items || q.bytes + need > max_bytes)
                && let Some(pos) = q.entries.iter().position(|e| matches!(e, Envelope::Publish(_)))
            {
                if let Some(removed) = q.entries.remove(pos) {
                    q.bytes = q.bytes.saturating_sub(removed.encoded_len());
                    self.state.metrics.queue_full_drops += 1;
                    evicted = true;
                }
            }
            if q.entries.len() < max_items && q.bytes + need <= max_bytes {
                q.bytes += need;
                q.entries.push_back(env);
                return if evicted {
                    EnqueueOutcome::EvictedOldestForWithdraw
                } else {
                    EnqueueOutcome::Enqueued
                };
            }
        }
        self.state.metrics.queue_full_drops += u64::from(count_full_drop);
        EnqueueOutcome::QueueFull
    }

    pub fn pending_withdrawal_count(&self) -> usize {
        self.state.pending_withdrawals.values().map(VecDeque::len).sum()
    }

    pub fn promote_pending_withdrawals(
        &mut self,
        peer_id: &str,
        max_items: usize,
        max_bytes: usize,
        now_s: u64,
    ) -> usize {
        let mut promoted = 0usize;
        while let Some(front) =
            self.state.pending_withdrawals.get(peer_id).and_then(|q| q.front().cloned())
        {
            if front.expires_at <= now_s {
                if let Some(q) = self.state.pending_withdrawals.get_mut(peer_id) {
                    q.pop_front();
                }
                self.state.metrics.expired_dropped += 1;
                continue;
            }
            let env = Envelope::Withdraw(front);
            if !env.fits_frame_limit() {
                if let Some(q) = self.state.pending_withdrawals.get_mut(peer_id) {
                    q.pop_front();
                }
                self.state.metrics.policy_rejected += 1;
                continue;
            }
            match self.try_enqueue(peer_id, env, max_items, max_bytes, now_s, false) {
                EnqueueOutcome::Enqueued | EnqueueOutcome::EvictedOldestForWithdraw => {
                    if let Some(q) = self.state.pending_withdrawals.get_mut(peer_id) {
                        q.pop_front();
                    }
                    promoted += 1;
                }
                EnqueueOutcome::DuplicateInQueue => {
                    if let Some(q) = self.state.pending_withdrawals.get_mut(peer_id) {
                        q.pop_front();
                    }
                }
                EnqueueOutcome::QueueFull => break,
            }
        }
        if self.state.pending_withdrawals.get(peer_id).is_some_and(VecDeque::is_empty) {
            self.state.pending_withdrawals.remove(peer_id);
        }
        promoted
    }

    /// Enqueue a forwarded withdrawal for `peer_id`, persisting a bounded pending obligation
    /// when the peer queue is full of other withdrawals. Fails closed with `"store_full"` when
    /// neither the peer queue nor the bounded pending obligation buffer can hold it.
    pub fn enqueue_withdraw_or_defer(
        &mut self,
        peer_id: &str,
        w: WithdrawItem,
        max_items: usize,
        max_bytes: usize,
        now_s: u64,
    ) -> Result<bool, &'static str> {
        self.promote_pending_withdrawals(peer_id, max_items, max_bytes, now_s);
        let already_queued = self
            .state
            .queues
            .get(peer_id)
            .is_some_and(|q| q.entries.iter().any(|e| e.is_withdraw() && e.id() == w.id));
        let already_pending = self
            .state
            .pending_withdrawals
            .get(peer_id)
            .is_some_and(|q| q.iter().any(|p| p.id == w.id));
        if already_queued || already_pending {
            return Ok(false);
        }
        let env = Envelope::Withdraw(w.clone());
        let need = env.encoded_len();
        if max_items == 0 || need > max_bytes {
            self.state.metrics.queue_full_drops += 1;
            return Err("store_full");
        }
        if !self.state.pending_withdrawals.contains_key(peer_id) {
            match self.try_enqueue(peer_id, env, max_items, max_bytes, now_s, false) {
                EnqueueOutcome::Enqueued | EnqueueOutcome::EvictedOldestForWithdraw => {
                    return Ok(true);
                }
                EnqueueOutcome::DuplicateInQueue => return Ok(false),
                EnqueueOutcome::QueueFull => {}
            }
        }
        if self.pending_withdrawal_count() >= self.max_seen_entries {
            self.state.metrics.policy_rejected += 1;
            return Err("store_full");
        }
        self.state.pending_withdrawals.entry(peer_id.to_string()).or_default().push_back(w);
        Ok(true)
    }

    pub fn peek_queue(&self, peer_id: &str) -> Option<Envelope> {
        self.state.queues.get(peer_id).and_then(|q| q.entries.front().cloned())
    }

    pub fn pop_matching(&mut self, peer_id: &str, id: &str, is_withdraw: bool) -> bool {
        if let Some(q) = self.state.queues.get_mut(peer_id) {
            let matches_front = q
                .entries
                .front()
                .is_some_and(|front| front.id() == id && front.is_withdraw() == is_withdraw);
            if matches_front && let Some(removed) = q.entries.pop_front() {
                q.bytes = q.bytes.saturating_sub(removed.encoded_len());
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests;
