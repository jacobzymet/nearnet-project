//! Replica placement, refresh and eviction shared by study and trunk.
use super::{NUM_OBJECTS, US_PER_SEC, obj_size};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct CopyEntry {
    pub(crate) born: u64,
    pub(crate) received: u64,
    pub(crate) version: u64,
    pub(crate) charge: u64,
    pub(crate) last: u64,
    pub(crate) stored: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FillReject {
    /// The incoming reply itself had already passed its TTL by arrival time.
    ReplyExpired,
    /// A dependent update arrived with no resident base entry (absent or evicted).
    MissingBase,
    /// A dependent update arrived, but the resident base entry had a different version.
    VersionMismatch,
}

impl CopyEntry {
    /// True while the copy has not yet passed its freshness TTL at `now`.
    pub(crate) fn is_fresh_at(&self, now: u64, ttl: u64) -> bool {
        self.born <= now && now - self.born < ttl
    }

    /// True when the resident copy may serve a local request starting at `now`.
    /// Never allows serving stale content or a copy received in the future.
    pub(crate) fn is_servable(&self, now: u64, local_us: u64, ttl: u64) -> bool {
        self.born <= self.received
            && self.received <= now
            && (now - self.born).saturating_add(local_us) < ttl
    }

    /// True when retained resident bytes match the required base version (`version + 1 == base`).
    /// Retained bytes may support reconstruction even after serving expiry until evicted or replaced.
    pub(crate) fn supports_reconstruction(&self, base: u64) -> bool {
        base != 0 && self.version.checked_add(1) == Some(base)
    }

    /// Construct a new resident entry from an arriving reply.
    ///
    /// - The incoming reply itself must still be fresh at `now` (`now < born + ttl`).
    /// - A self-contained replacement (`base == 0`) installs independently without inheriting
    ///   previous byte charges.
    /// - A dependent update (`base != 0`) requires a resident entry with matching version
    ///   (`previous.version + 1 == base`), even if that retained base has already passed its
    ///   serving TTL. Outstanding background byte charge is inherited only while the prior
    ///   base was still fresh at `now`.
    pub(crate) fn receive(
        previous: Option<&Self>,
        now: u64,
        born: u64,
        ttl: u64,
        period: u64,
        stored: u64,
        transfer: (u64, u64),
    ) -> Result<Self, FillReject> {
        if born > now || now - born >= ttl {
            return Err(FillReject::ReplyExpired);
        }
        let (mut charge, base) = transfer;
        if base != 0 {
            let prev = previous.ok_or(FillReject::MissingBase)?;
            if !prev.supports_reconstruction(base) {
                return Err(FillReject::VersionMismatch);
            }
            if prev.is_fresh_at(now, ttl) {
                charge += prev.charge;
            }
        }
        Ok(Self { born, received: now, version: born / period, charge, last: now, stored })
    }
}

/// Pick replicas in priority order, skipping objects that no longer fit.
pub(crate) fn placement(
    scores: Option<&[u64]>,
    mut capacity: u64,
    index: u64,
) -> impl Iterator<Item = (usize, u64)> + use<> {
    let mut ids: Vec<_> = (0..NUM_OBJECTS).collect();
    if let Some(scores) = scores {
        // Stable sort preserves ascending ID for tied demand.
        ids.sort_by_key(|&id| std::cmp::Reverse(scores[id]));
    }
    ids.into_iter().filter_map(move |id| {
        let size = obj_size(id) + index;
        capacity = capacity.checked_sub(size)?;
        Some((id, size))
    })
}

pub(crate) fn refresh_interval(ttl: u64) -> u64 {
    (ttl / 2).clamp(300 * US_PER_SEC, 3600 * US_PER_SEC)
}

/// None skips a fresh copy in the first half of its TTL. A zero base denotes a self-contained
/// replacement. Any retained matching resident copy (even after serving expiry) may serve as a
/// reconstruction base for validation (dedup) or delta refresh until evicted or replaced.
pub(crate) fn refresh_request(
    old: Option<&CopyEntry>,
    now: u64,
    ttl: u64,
    period: u64,
    stored: u64,
    dedup: bool,
    delta: bool,
) -> Option<(u64, u64)> {
    if let Some(x) = old {
        let fresh = x.is_fresh_at(now, ttl);
        if x.version == now / period {
            if fresh && now + ttl / 2 < x.born + ttl {
                return None;
            }
            if dedup {
                return Some((256, x.version + 1));
            }
        } else if delta {
            return Some((stored / 4, x.version + 1));
        }
    }
    Some((stored, 0))
}

/// A validation that crosses a version boundary needs a full reply.
pub(crate) fn refresh_reply(payload: u64, base: u64, stored: u64, version: u64) -> (u64, u64) {
    if base != 0 && payload == 256 && base != version + 1 { (stored, 0) } else { (payload, base) }
}

/// Both simulators account for peak storage in their own metrics. Keep
/// the checkpoint representation limited to the entries and current usage.
#[derive(Default, Debug, Serialize, Deserialize)]
pub(crate) struct ReplicaCache<K: Ord> {
    pub(crate) items: BTreeMap<K, CopyEntry>,
    pub(crate) used: u64,
}

impl<K: Ord + Copy> ReplicaCache<K> {
    /// LRU eviction breaks ties in ascending key order.
    /// Returns `true` when `value` was installed, or `false` if rejected (oversized or older than
    /// an already-resident entry).
    pub(crate) fn insert(&mut self, key: K, value: CopyEntry, cap: u64, peak: &mut u64) -> bool {
        let Self { items, used } = self;
        if value.stored > cap || items.get(&key).is_some_and(|old| old.born >= value.born) {
            return false;
        }
        if let Some(old) = items.remove(&key) {
            *used -= old.stored;
        }
        while *used + value.stored > cap {
            let Some(evict_key) =
                items.iter().min_by_key(|(_, entry)| entry.last).map(|(key, _)| *key)
            else {
                break;
            };
            if let Some(removed) = items.remove(&evict_key) {
                *used -= removed.stored;
            }
        }
        *used += value.stored;
        *peak = (*peak).max(*used);
        items.insert(key, value);
        true
    }
}
