//! Station cache with capacity limits, freshness bounds, and invalidation watermarks.

use std::collections::{HashMap, VecDeque};

use crate::orbit::sim::workload::WorkloadRequest;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ObjectScope {
    pub(crate) destination: String,
    pub(crate) population_id: String,
    pub(crate) object_key: String,
}

impl ObjectScope {
    pub(crate) fn from_req(req: &WorkloadRequest) -> Self {
        Self {
            destination: req.destination.clone(),
            population_id: req.population_id.clone(),
            object_key: req.object_key.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct CacheKey {
    pub(crate) scope: ObjectScope,
    pub(crate) resp_bytes: u64,
}

impl CacheKey {
    pub(crate) fn from_req(req: &WorkloadRequest) -> Self {
        Self { scope: ObjectScope::from_req(req), resp_bytes: req.resp_bytes }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CacheEntry {
    pub(crate) key: CacheKey,
    pub(crate) bytes: u64,
    pub(crate) version: u64,
    pub(crate) born_us: u64,
    pub(crate) expires_us: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct InvalidationWatermark {
    pub(crate) min_version: u64,
    pub(crate) min_gen_us: u64,
}

#[derive(Debug, Default)]
pub(crate) struct StationCache {
    pub(crate) capacity_bytes: u64,
    pub(crate) used_bytes: u64,
    pub(crate) entries: VecDeque<CacheEntry>,
    pub(crate) invalidations: HashMap<ObjectScope, InvalidationWatermark>,
}

impl StationCache {
    pub(crate) fn new(capacity_bytes: u64) -> Self {
        Self {
            capacity_bytes,
            used_bytes: 0,
            entries: VecDeque::new(),
            invalidations: HashMap::new(),
        }
    }

    pub(crate) fn get_fresh(
        &mut self,
        key: &CacheKey,
        read_complete_us: u64,
        req_ttl_us: u64,
    ) -> bool {
        if let Some(pos) = self.entries.iter().position(|e| e.key == *key) {
            if read_complete_us >= self.entries[pos].expires_us {
                if let Some(expired) = self.entries.remove(pos) {
                    self.used_bytes = self.used_bytes.saturating_sub(expired.bytes);
                }
                return false;
            }
            let req_expires = self.entries[pos].born_us.saturating_add(req_ttl_us);
            if read_complete_us < req_expires {
                // Move to back (LRU)
                if let Some(entry) = self.entries.remove(pos) {
                    self.entries.push_back(entry);
                    return true;
                }
            }
        }
        false
    }

    pub(crate) fn invalidate_scope(&mut self, scope: &ObjectScope, version: u64, gen_us: u64) {
        let wm = self.invalidations.entry(scope.clone()).or_default();
        if version > wm.min_version || (version == wm.min_version && gen_us > wm.min_gen_us) {
            wm.min_version = version;
            wm.min_gen_us = gen_us;
        }
        let min_ver = wm.min_version;
        let min_gen = wm.min_gen_us;
        let mut removed_bytes = 0u64;
        self.entries.retain(|e| {
            let stale = e.key.scope == *scope
                && (e.version < min_ver || (e.version == min_ver && e.born_us < min_gen));
            if stale {
                removed_bytes = removed_bytes.saturating_add(e.bytes);
                false
            } else {
                true
            }
        });
        self.used_bytes = self.used_bytes.saturating_sub(removed_bytes);
    }

    pub(crate) fn put(
        &mut self,
        key: CacheKey,
        version: u64,
        born_us: u64,
        expires_us: u64,
        min_read_complete_us: u64,
    ) {
        let bytes = key.resp_bytes;
        if bytes == 0 || bytes > self.capacity_bytes || min_read_complete_us >= expires_us {
            return;
        }
        if let Some(wm) = self.invalidations.get(&key.scope)
            && (version < wm.min_version || (version == wm.min_version && born_us < wm.min_gen_us))
        {
            return;
        }
        // Purge already-unusable expired entries before checking/evicting fresh ones
        let mut expired_bytes = 0u64;
        self.entries.retain(|e| {
            if min_read_complete_us >= e.expires_us {
                expired_bytes = expired_bytes.saturating_add(e.bytes);
                false
            } else {
                true
            }
        });
        self.used_bytes = self.used_bytes.saturating_sub(expired_bytes);

        if let Some(pos) = self.entries.iter().position(|e| e.key == key) {
            let existing = &self.entries[pos];
            if existing.version > version
                || (existing.version == version
                    && (existing.born_us > born_us
                        || (existing.born_us == born_us && existing.expires_us >= expires_us)))
            {
                return;
            }
            if let Some(removed) = self.entries.remove(pos) {
                self.used_bytes = self.used_bytes.saturating_sub(removed.bytes);
            }
        }
        // Compare against remaining capacity without overflowing the byte counter.
        while self.used_bytes > self.capacity_bytes - bytes {
            if let Some(evicted) = self.entries.pop_front() {
                self.used_bytes = self.used_bytes.saturating_sub(evicted.bytes);
            } else {
                break;
            }
        }
        self.used_bytes = self.used_bytes.saturating_add(bytes);
        self.entries.push_back(CacheEntry { key, bytes, version, born_us, expires_us });
    }
}
