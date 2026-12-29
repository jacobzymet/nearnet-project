//! Cohort cache, latency histograms, and per-region accounting for the trunk simulator.

use crate::sim_common::{NUM_CLASSES, TaskClass};
use crate::trunk::config::{HIST_BINS, HIST_EDGES_US, LANDMARKS_US};

pub(crate) use crate::sim_common::cache::CopyEntry;
use crate::sim_common::cache::ReplicaCache;

pub(crate) type Cache = ReplicaCache<usize>;

#[derive(Clone, Debug)]
pub(crate) struct LatencyHist {
    pub(crate) counts: [u64; HIST_BINS],
    pub(crate) total: u64,
}

impl Default for LatencyHist {
    fn default() -> Self {
        Self { counts: [0; HIST_BINS], total: 0 }
    }
}

impl LatencyHist {
    pub(crate) fn add_point(&mut self, w: u64, count: u64) {
        if count == 0 {
            return;
        }
        let idx = HIST_EDGES_US.partition_point(|&e| e < w).min(HIST_BINS - 1);
        self.counts[idx] += count;
        self.total += count;
    }

    pub(crate) fn add_interval(&mut self, w_first: u64, w_last: u64, count: u64) {
        if count == 0 {
            return;
        }
        if count == 1 || w_first >= w_last {
            self.add_point(w_first, count);
            return;
        }
        let lo_bin = HIST_EDGES_US.partition_point(|&e| e < w_first).min(HIST_BINS - 1);
        let hi_bin = HIST_EDGES_US.partition_point(|&e| e < w_last).min(HIST_BINS - 1);
        if lo_bin == hi_bin {
            self.counts[lo_bin] += count;
            self.total += count;
            return;
        }
        // Distribute `count` linearly across bins [lo_bin..=hi_bin] with exact conservation.
        let span = (w_last - w_first) as f64;
        let mut assigned = 0u64;
        for b in lo_bin..=hi_bin {
            let b_lo = if b == 0 { 0 } else { HIST_EDGES_US[b - 1] };
            let b_hi = HIST_EDGES_US[b];
            let seg_lo = w_first.max(b_lo);
            let seg_hi = w_last.min(b_hi);
            let share = if b == hi_bin {
                count - assigned
            } else if seg_hi > seg_lo {
                (((seg_hi - seg_lo) as f64 / span) * count as f64).round() as u64
            } else {
                0
            };
            let take = share.min(count - assigned);
            self.counts[b] += take;
            assigned += take;
        }
        if assigned < count {
            self.counts[hi_bin] += count - assigned;
        }
        self.total += count;
    }

    pub(crate) fn quantile_us(&self, q: f64, denom_total: u64) -> Option<u64> {
        if denom_total == 0 {
            return None;
        }
        let target = ((q * denom_total as f64).ceil() as u64).max(1);
        if target > self.total {
            return None; // > completion fraction => +infinity
        }
        let mut cum = 0u64;
        for b in 0..HIST_BINS {
            let c = self.counts[b];
            if cum + c >= target {
                let lo = if b == 0 { 0 } else { HIST_EDGES_US[b - 1] };
                let hi = HIST_EDGES_US[b];
                if c == 0 || lo == hi {
                    return Some(hi);
                }
                let within = target - cum;
                let frac = within as f64 / c as f64;
                return Some(lo + ((hi - lo) as f64 * frac).round() as u64);
            }
            cum += c;
        }
        Some(HIST_EDGES_US[HIST_BINS - 1])
    }
}

#[derive(Default, Debug)]
pub(crate) struct RegionStats {
    pub(crate) storage_peak_bytes: u64,
    pub(crate) tasks_started: u64,
    pub(crate) completed_local: u64,
    pub(crate) completed_remote: u64,
    pub(crate) dropped_queue: u64,
    pub(crate) dropped_energy: u64,
    pub(crate) dropped_outage: u64,
    pub(crate) dropped_loss: u64,
    pub(crate) timed_out: u64,
    pub(crate) within_landmarks: [u64; 4],
    pub(crate) class_started: [u64; NUM_CLASSES],
    pub(crate) class_completed: [u64; NUM_CLASSES],
    pub(crate) class_local: [u64; NUM_CLASSES],
    pub(crate) public_eligible: u64,
    pub(crate) public_local: u64,
    pub(crate) violations: u64,
    pub(crate) min_remote_latency_us: u64,
    pub(crate) hist: LatencyHist,
}

impl RegionStats {
    pub(crate) fn record_local(&mut self, class: TaskClass, count: u64, local_us: u64) {
        if count == 0 {
            return;
        }
        let index = class.index();
        self.completed_local += count;
        self.class_completed[index] += count;
        self.class_local[index] += count;
        if class.is_public() {
            self.public_local += count;
        }
        for (i, &h) in LANDMARKS_US.iter().enumerate() {
            if local_us <= h {
                self.within_landmarks[i] += count;
            }
        }
        self.hist.add_point(local_us, count);
    }

    pub(crate) fn record_remote(
        &mut self,
        class: TaskClass,
        count: u64,
        w_first: u64,
        w_last: u64,
    ) {
        if count == 0 {
            return;
        }
        let index = class.index();
        self.completed_remote += count;
        self.class_completed[index] += count;
        if self.min_remote_latency_us == 0 || w_first < self.min_remote_latency_us {
            self.min_remote_latency_us = w_first;
        }
        for (i, &h) in LANDMARKS_US.iter().enumerate() {
            let n_in = count_within_bound(w_first, w_last, count, h);
            self.within_landmarks[i] += n_in;
        }
        self.hist.add_interval(w_first, w_last, count);
    }

    pub(crate) fn completed_total(&self) -> u64 {
        self.completed_local + self.completed_remote
    }
}

pub(crate) fn count_within_bound(w_first: u64, w_last: u64, count: u64, bound: u64) -> u64 {
    if count == 0 || w_first > bound {
        return 0;
    }
    if w_last <= bound || count == 1 || w_first >= w_last {
        return count;
    }
    let span = (w_last - w_first) as u128;
    let allow = (bound - w_first) as u128;
    (((allow * (count - 1) as u128) / span) as u64 + 1).min(count)
}
