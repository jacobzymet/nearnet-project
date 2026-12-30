//! Cohort cache, latency histograms, and per-region accounting for the trunk simulator.

use crate::sim_common::{NUM_CLASSES, TaskClass};
use crate::trunk::config::{HIST_EDGES_US, LANDMARKS_US};

pub(crate) use crate::sim_common::cache::CopyEntry;
use crate::sim_common::cache::ReplicaCache;

pub(crate) type Cache = ReplicaCache<usize>;

#[derive(Clone, Debug)]
struct LatencyBin {
    upper: u64,
    count: u64,
    min: u64,
    max: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct LatencyHist {
    bins: Vec<LatencyBin>,
    total: u64,
}

impl Default for LatencyHist {
    fn default() -> Self {
        Self::new(0)
    }
}

impl LatencyHist {
    pub(crate) fn new(local_us: u64) -> Self {
        // Isolate the exact local delay even if remote completions share its original bin.
        let mut edges = HIST_EDGES_US.to_vec();
        edges.extend([local_us.saturating_sub(1), local_us]);
        edges.sort_unstable();
        edges.dedup();
        let bins = edges
            .into_iter()
            .map(|upper| LatencyBin { upper, count: 0, min: u64::MAX, max: 0 })
            .collect();
        Self { bins, total: 0 }
    }

    fn add_interval(&mut self, first: u64, last: u64, count: u64) {
        if count == 0 {
            return;
        }
        let start = self.bins.partition_point(|bin| bin.upper < first);
        // Invert count_within_bound to locate the first and last actual samples per bin.
        let at = |index: u64| {
            if count == 1 || last <= first {
                first
            } else {
                first
                    + (u128::from(last - first) * u128::from(index)).div_ceil(u128::from(count - 1))
                        as u64
            }
        };
        let mut assigned = 0;
        for bin in &mut self.bins[start..] {
            let cumulative = count_within_bound(first, last, count, bin.upper);
            if cumulative > assigned {
                bin.count += cumulative - assigned;
                bin.min = bin.min.min(at(assigned));
                bin.max = bin.max.max(at(cumulative - 1));
                assigned = cumulative;
            }
            if assigned == count {
                break;
            }
        }
        debug_assert_eq!(assigned, count);
        self.total += assigned;
    }

    pub(crate) fn quantile_us(&self, q: f64, denom_total: u64) -> Option<u64> {
        if denom_total == 0 {
            return None;
        }
        let target = ((q * denom_total as f64).ceil() as u64).max(1);
        if target > self.total {
            return None; // Rank falls among incomplete tasks.
        }
        let mut cum = 0;
        for bin in &self.bins {
            if cum + bin.count >= target {
                if bin.min == bin.max {
                    return Some(bin.min);
                }
                let fraction = (target - cum - 1) as f64 / (bin.count - 1) as f64;
                return Some(bin.min + ((bin.max - bin.min) as f64 * fraction).round() as u64);
            }
            cum += bin.count;
        }
        None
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
        self.hist.add_interval(local_us, local_us, count);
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
