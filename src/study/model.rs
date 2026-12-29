//! Study configuration, network channel, cache, task, and event data models.

use serde::{Deserialize, Serialize};

use crate::arrival_us;
use crate::sim_common::{
    TaskClass, US_PER_SEC, batch_loss_probability, blackout_window, mix_u64, obj_size,
    validate_config_fields, weather_slowed, wire_bytes_for,
};

pub(crate) const DAY: u64 = 86_400 * US_PER_SEC;

/// Study network-send payload and queue policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StudyMode {
    Local,
    Direct,
    Durable,
    Cache,
    Predict,
    Popular,
    Near,
    NoDelta,
    NoIndex,
    NoDedup,
    NoRefresh,
    NoAdapt,
}

impl StudyMode {
    pub(crate) const ALL: [StudyMode; 12] = [
        StudyMode::Local,
        StudyMode::Direct,
        StudyMode::Durable,
        StudyMode::Cache,
        StudyMode::Predict,
        StudyMode::Popular,
        StudyMode::Near,
        StudyMode::NoDelta,
        StudyMode::NoIndex,
        StudyMode::NoDedup,
        StudyMode::NoRefresh,
        StudyMode::NoAdapt,
    ];

    pub(crate) fn parse(mode: &str) -> Result<Self, String> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.as_str() == mode)
            .ok_or_else(|| format!("unknown study mode: {mode}"))
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            StudyMode::Local => "local",
            StudyMode::Direct => "direct",
            StudyMode::Durable => "durable",
            StudyMode::Cache => "cache",
            StudyMode::Predict => "predict",
            StudyMode::Popular => "popular",
            StudyMode::Near => "near",
            StudyMode::NoDelta => "no_delta",
            StudyMode::NoIndex => "no_index",
            StudyMode::NoDedup => "no_dedup",
            StudyMode::NoRefresh => "no_refresh",
            StudyMode::NoAdapt => "no_adapt",
        }
    }

    pub(crate) fn mirror(self) -> bool {
        matches!(
            self,
            StudyMode::Near
                | StudyMode::Popular
                | StudyMode::NoDelta
                | StudyMode::NoIndex
                | StudyMode::NoDedup
                | StudyMode::NoRefresh
                | StudyMode::NoAdapt
        )
    }

    pub(crate) fn adaptive(self) -> bool {
        self.mirror() && !matches!(self, StudyMode::Popular | StudyMode::NoAdapt)
    }

    pub(crate) fn personal(self) -> bool {
        matches!(self, StudyMode::Cache | StudyMode::Predict)
    }

    pub(crate) fn durable(self) -> bool {
        self == StudyMode::Durable || self.mirror()
    }

    pub(crate) fn uses_existing_cache(self) -> bool {
        self != StudyMode::Popular
    }

    pub(crate) fn object_index_bytes(self) -> u64 {
        if matches!(self, StudyMode::NoIndex | StudyMode::Popular) {
            0
        } else {
            STUDY_OBJECT_INDEX_BYTES
        }
    }

    pub(crate) fn uses_dedup(self) -> bool {
        self != StudyMode::NoDedup
    }

    pub(crate) fn uses_delta(self) -> bool {
        self != StudyMode::NoDelta
    }

    pub(crate) fn refresh_enabled(self) -> bool {
        self != StudyMode::NoRefresh
    }

    pub(crate) fn is_popular(self) -> bool {
        self == StudyMode::Popular
    }

    pub(crate) fn is_no_index(self) -> bool {
        self == StudyMode::NoIndex
    }
}

const STUDY_OBJECT_INDEX_BYTES: u64 = 1024;
pub(crate) const TICK_VALIDATION_PAYLOAD: u64 = 128;
pub(crate) const PREFETCH_REQUEST_PAYLOAD: u64 = 512;

#[derive(Clone, Deserialize, Serialize, PartialEq)]
pub(crate) struct Config {
    pub(crate) tasks: usize,
    pub(crate) patience_s: u64,
    pub(crate) interval_s: u64,
    pub(crate) light_s: u64,
    pub(crate) up_bps: u64,
    pub(crate) down_bps: u64,
    pub(crate) cache_bytes: u64,
    pub(crate) queue_bytes: u64,
    pub(crate) energy_j: f64,
    pub(crate) joules_byte: f64,
    pub(crate) ttl_s: u64,
    pub(crate) version_s: u64,
    pub(crate) local_ms: u64,
    pub(crate) packet: u64,
    pub(crate) loss_ppm: u64,
    pub(crate) training_s: u64,
    pub(crate) users: usize,
    #[serde(default)]
    pub(crate) blackout: [u64; 2],
    #[serde(default)]
    pub(crate) shift: bool,
    #[serde(default)]
    pub(crate) weather: bool,
    #[serde(default)]
    pub(crate) uniform: bool,
    #[serde(default)]
    pub(crate) external: bool,
}

impl Config {
    pub(crate) fn deadline_us(&self, class: TaskClass) -> u64 {
        if class.is_async() { DAY } else { self.patience_s * US_PER_SEC }
    }

    pub(crate) fn validate(&self, case_name: &str) -> Result<(), String> {
        let max_s = u64::MAX / US_PER_SEC;
        let max_u64 = u128::from(u64::MAX);
        let schedule_fits = (u128::from(self.training_s)
            + self.tasks as u128 * u128::from(self.interval_s))
            * u128::from(US_PER_SEC)
            <= max_u64;
        let blackout_fits = self.blackout[0] <= self.blackout[1]
            && u128::from(self.blackout[1]) + u128::from(self.training_s) <= u128::from(max_s);
        validate_config_fields(
            case_name,
            &[
                ("tasks", self.tasks > 0 && self.tasks <= 100_000),
                ("users", self.users > 0 && self.users <= 100_000),
                ("packet", self.packet > 0),
                ("version_s", self.version_s > 0 && self.version_s <= max_s),
                ("ttl_s", self.ttl_s > 0 && self.ttl_s <= max_s),
                ("patience_s", self.patience_s > 0 && self.patience_s <= max_s),
                ("interval_s", self.interval_s > 0 && self.interval_s <= max_s),
                ("training_s", self.training_s <= max_s),
                ("light_s", self.light_s <= max_s),
                ("local_ms", self.local_ms <= u64::MAX / 1_000),
                ("blackout", blackout_fits),
                ("schedule", schedule_fits),
                ("loss_ppm", self.loss_ppm <= 1_000_000),
                ("up_bps", self.up_bps > 0),
                ("down_bps", self.down_bps > 0),
                ("joules_byte", self.joules_byte > 0.0 && self.joules_byte.is_finite()),
                ("energy_j", self.energy_j >= 0.0 && self.energy_j.is_finite()),
            ],
        )
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Metrics {
    #[serde(rename = "bytes")]
    pub(crate) total_bytes: u64,
    #[serde(rename = "up")]
    pub(crate) up_bytes: u64,
    #[serde(rename = "background")]
    pub(crate) background_bytes: u64,
    pub(crate) seed_bytes: u64,
    #[serde(rename = "used_background")]
    pub(crate) used_background_bytes: u64,
    pub(crate) updates: u64,
    #[serde(default)]
    pub(crate) updates_attempted: u64,
    #[serde(default)]
    pub(crate) updates_received: u64,
    #[serde(default)]
    pub(crate) updates_installed: u64,
    #[serde(default)]
    pub(crate) updates_rejected: u64,
    #[serde(rename = "queue_peak")]
    pub(crate) queue_peak_bytes: u64,
    #[serde(rename = "storage_peak")]
    pub(crate) storage_peak_bytes: u64,
    pub(crate) drops: u64,
    pub(crate) violations: u64,
    pub(crate) packets: u64,
    pub(crate) compute_us: u64,
    pub(crate) timeouts: u64,
    #[serde(default)]
    pub(crate) expired: u64,
    pub(crate) energy_j: f64,
}

#[derive(Serialize, Deserialize, Default)]
pub(crate) struct Channel {
    pub(crate) free: u64,
    pub(crate) pending: std::collections::VecDeque<(u64, u64)>,
    pub(crate) queued: u64,
}

/// Delivery, loss, and background-accounting options for one send.
#[derive(Clone, Copy)]
pub(crate) struct SendOptions {
    pub(crate) durable: bool,
    pub(crate) background: bool,
    pub(crate) key: u64,
    pub(crate) packet_fidelity: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Net {
    pub(crate) links: [Channel; 2],
    #[serde(rename = "m")]
    pub(crate) metrics: Metrics,
}

impl Net {
    pub(crate) fn send(
        &mut self,
        config: &Config,
        now: u64,
        dir: usize,
        payload_bytes: u64,
        opts: SendOptions,
    ) -> Option<u64> {
        let SendOptions { durable, background: bg, key, packet_fidelity } = opts;
        let link = &mut self.links[dir];
        let metrics = &mut self.metrics;
        while let Some(&(t, b)) = link.pending.front() {
            if t > now {
                break;
            }
            link.pending.pop_front();
            link.queued -= b;
        }
        let (outage_start, outage_end) = blackout_window(config.training_s, config.blackout);
        // Non-durable sends arriving during an active outage are dropped immediately, even if an
        // earlier durable send has already advanced the transmitter cursor past the outage.
        if outage_start < outage_end && now >= outage_start && now < outage_end && !durable {
            metrics.drops += 1;
            return None;
        }
        let mut start = now.max(link.free);
        let rate = if dir == 0 { config.up_bps } else { config.down_bps };
        let wire = |t: u64| {
            if weather_slowed(config.weather, t) && rate > 0 { (rate / 4).max(1) } else { rate }
        };
        let pkts = payload_bytes.div_ceil(config.packet);
        let bytes = wire_bytes_for(payload_bytes, config.packet);
        let mut end = arrival_us(start, bytes, wire(start), 0, true)?;
        if outage_start < outage_end && start < outage_end && end > outage_start {
            // A transmission cut by a surprise outage is lost. Only a known current outage can be queued through.
            if start < outage_start {
                let sent = (((outage_start - start) as u128 * wire(start) as u128) / 8_000_000)
                    .min(bytes as u128) as u64;
                if (metrics.total_bytes + sent) as f64 * config.joules_byte <= config.energy_j
                    && link.queued + sent <= config.queue_bytes
                {
                    link.free = outage_start;
                    link.queued += sent;
                    link.pending.push_back((outage_start, sent));
                    metrics.queue_peak_bytes = metrics.queue_peak_bytes.max(link.queued);
                    metrics.total_bytes += sent;
                    if dir == 0 {
                        metrics.up_bytes += sent
                    }
                    if bg {
                        metrics.background_bytes += sent
                    }
                    if now < config.training_s * US_PER_SEC {
                        metrics.seed_bytes += sent
                    }
                }
                metrics.drops += 1;
                return None;
            }
            if !durable {
                metrics.drops += 1;
                return None;
            }
            start = outage_end;
            end = arrival_us(start, bytes, wire(start), 0, true)?;
        }
        if link.queued + bytes > config.queue_bytes
            || (metrics.total_bytes + bytes) as f64 * config.joules_byte > config.energy_j
        {
            metrics.drops += 1;
            return None;
        }
        link.free = end;
        link.queued += bytes;
        link.pending.push_back((end, bytes));
        metrics.queue_peak_bytes = metrics.queue_peak_bytes.max(link.queued);
        metrics.total_bytes += bytes;
        if dir == 0 {
            metrics.up_bytes += bytes
        }
        if bg {
            metrics.background_bytes += bytes
        }
        if now < config.training_s * US_PER_SEC {
            metrics.seed_bytes += bytes
        }
        let mut lost = false;
        if packet_fidelity {
            for i in 0..pkts {
                lost |= crate::sim_common::splitmix64(key.wrapping_add(i)) % US_PER_SEC
                    < config.loss_ppm;
                metrics.packets += 1;
            }
        } else {
            let prob = batch_loss_probability(config.loss_ppm, pkts);
            lost = (mix_u64(key) as f64 / u64::MAX as f64) < prob;
        }
        if lost {
            metrics.drops += 1;
            None
        } else {
            Some(end + config.light_s * US_PER_SEC)
        }
    }
}

pub(crate) use crate::sim_common::cache::CopyEntry;
use crate::sim_common::cache::ReplicaCache;

pub(crate) type Cache = ReplicaCache<(usize, usize)>;

#[derive(Serialize, Deserialize, Default)]
pub(crate) struct Task {
    pub(crate) start: u64,
    #[serde(rename = "kind")]
    pub(crate) class: TaskClass,
    pub(crate) id: usize,
    pub(crate) user: usize,
    pub(crate) wait: Option<u64>,
    pub(crate) local: bool,
    pub(crate) age: Option<u64>,
}

#[derive(Serialize, Deserialize, Ord, PartialOrd, Eq, PartialEq)]
pub(crate) enum Event {
    Fill { user: usize, id: usize, born_us: u64, charge: u64, stored: u64, base_version: u64 },
    LegPref { user: usize, id: usize, created_us: u64 },
    Tick,
    Pull { id: usize, payload: u64, stored: u64, base_version: u64 },
    Start { task_idx: usize },
    Leg { task_idx: usize, leg: u64 },
    Prefetch { user: usize, id: usize },
    Answer { task_idx: usize, born_us: u64 },
}

/// Per-packet wire overhead plus pull request bookkeeping bytes.
pub(crate) fn pull_response_charge(payload: u64, packet: u64) -> u64 {
    wire_bytes_for(payload, packet) + wire_bytes_for(TICK_VALIDATION_PAYLOAD, packet)
}

/// Per-object prefetch fill plus request bookkeeping bytes.
pub(crate) fn prefetch_fill_charge(size: u64, packet: u64) -> u64 {
    wire_bytes_for(size, packet) + wire_bytes_for(PREFETCH_REQUEST_PAYLOAD, packet)
}

/// Stable copy package size helper for study task objects.
pub(crate) fn object_size(id: usize) -> u64 {
    obj_size(id)
}
