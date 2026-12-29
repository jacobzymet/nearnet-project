//! Trunk scenario configuration, deterministic mixing and apportionment, and arrival helpers.

use serde::{Deserialize, Serialize};

use crate::sim_common::{
    NUM_OBJECTS, SEED_SALT_GOLDEN, SEED_SALT_MULTIPLIER, US_PER_SEC, external_ranks, mix_u64, u01,
};

pub(crate) const LANDMARKS_US: [u64; 4] =
    [US_PER_SEC, 60 * US_PER_SEC, 3600 * US_PER_SEC, 86400 * US_PER_SEC];

// Fixed 64-bin histogram upper bounds (in microseconds) covering 0..=86400s in O(1) memory.
pub(crate) const HIST_BINS: usize = 64;
pub(crate) const HIST_EDGES_US: [u64; HIST_BINS] = [
    25_000,
    50_000,
    100_000,
    250_000,
    500_000,
    1_000_000,
    2_000_000,
    5_000_000,
    10_000_000,
    15_000_000,
    20_000_000,
    30_000_000,
    45_000_000,
    60_000_000,
    90_000_000,
    120_000_000,
    180_000_000,
    240_000_000,
    300_000_000,
    360_000_000,
    480_000_000,
    600_000_000,
    720_000_000,
    900_000_000,
    1_080_000_000,
    1_200_000_000,
    1_440_000_000,
    1_620_000_000,
    1_800_000_000,
    1_980_000_000,
    2_160_000_000,
    2_220_000_000,
    2_280_000_000,
    2_340_000_000,
    2_400_000_000,
    2_520_000_000,
    2_640_000_000,
    2_760_000_000,
    2_880_000_000,
    3_000_000_000,
    3_120_000_000,
    3_240_000_000,
    3_360_000_000,
    3_480_000_000,
    3_600_000_000,
    4_200_000_000,
    4_800_000_000,
    5_400_000_000,
    6_000_000_000,
    7_200_000_000,
    9_000_000_000,
    10_800_000_000,
    14_400_000_000,
    18_000_000_000,
    21_600_000_000,
    28_800_000_000,
    36_000_000_000,
    43_200_000_000,
    50_400_000_000,
    57_600_000_000,
    64_800_000_000,
    72_000_000_000,
    79_200_000_000,
    86_400_000_000,
];

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct BurstSpec {
    pub(crate) start_s: u64,
    pub(crate) end_s: u64,
    pub(crate) mult: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct RegionSpec {
    pub(crate) name: String,
    pub(crate) users: u64,
    #[serde(default = "default_one")]
    pub(crate) demand_mult: f64,
    #[serde(default)]
    pub(crate) capacity_share: Option<f64>,
    #[serde(default)]
    pub(crate) burst: Option<BurstSpec>,
    #[serde(default)]
    pub(crate) policy: Option<String>,
    #[serde(default)]
    pub(crate) light_s: Option<u64>,
}

fn default_one() -> f64 {
    1.0
}

fn default_subslots() -> usize {
    2
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct CaseConfig {
    pub(crate) horizon_s: u64,
    pub(crate) training_s: u64,
    pub(crate) slot_s: u64,
    #[serde(default = "default_subslots")]
    pub(crate) subslots: usize,
    pub(crate) patience_s: u64,
    pub(crate) async_deadline_s: u64,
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
    pub(crate) tasks_per_user: u64,
    #[serde(default)]
    pub(crate) overlap_detailed: bool,
    #[serde(default)]
    pub(crate) blackout: [u64; 2],
    #[serde(default)]
    pub(crate) weather: bool,
    #[serde(default)]
    pub(crate) uniform: bool,
    #[serde(default)]
    pub(crate) external: bool,
    #[serde(default)]
    pub(crate) policies: Vec<String>,
    #[serde(default)]
    pub(crate) modes: Vec<String>,
    pub(crate) regions: Vec<RegionSpec>,
}

impl CaseConfig {
    /// First invalid field, if any, checked before any simulation runs.
    pub(crate) fn first_invalid_field(&self) -> Option<&'static str> {
        let max_s = u64::MAX / US_PER_SEC;
        let horizon_divisible = self.slot_s > 0 && self.horizon_s.is_multiple_of(self.slot_s);
        let regions_valid = !self.regions.is_empty()
            && self.regions.iter().all(|region| {
                region.users > 0
                    && region.demand_mult.is_finite()
                    && region.demand_mult >= 0.0
                    && region.capacity_share.is_none_or(|share| share.is_finite() && share > 0.0)
                    && region.burst.as_ref().is_none_or(|burst| {
                        burst.mult.is_finite()
                            && burst.mult >= 0.0
                            && burst.start_s <= burst.end_s
                            && burst.end_s <= max_s
                    })
                    && region
                        .policy
                        .as_deref()
                        .is_none_or(|policy| matches!(policy, "direct" | "near"))
                    && region.light_s.is_none_or(|light_s| light_s <= max_s)
            });
        let policies_valid = !self.policies.is_empty()
            && self
                .policies
                .iter()
                .all(|policy| matches!(policy.as_str(), "direct" | "near" | "mixed"));
        let modes_valid = !self.modes.is_empty()
            && self
                .modes
                .iter()
                .all(|mode| matches!(mode.as_str(), "shared_fifo" | "matched_independent"));
        let horizon_fits = (u128::from(self.training_s) + u128::from(self.horizon_s))
            * u128::from(US_PER_SEC)
            <= u128::from(u64::MAX);
        let blackout_fits = self.blackout[0] <= self.blackout[1]
            && u128::from(self.blackout[1]) + u128::from(self.training_s) <= u128::from(max_s);
        [
            ("horizon_s", self.horizon_s > 0 && self.horizon_s <= max_s),
            ("training_s", self.training_s <= max_s),
            ("slot_s", self.slot_s > 0 && self.slot_s <= max_s),
            ("horizon_s_slot_s_multiple", horizon_divisible),
            ("horizon_training_bounds", horizon_fits),
            ("blackout", blackout_fits),
            (
                "subslots",
                (1..=10_000).contains(&self.subslots)
                    && self.slot_s.saturating_mul(US_PER_SEC) >= self.subslots as u64,
            ),
            ("patience_s", self.patience_s > 0 && self.patience_s <= 86_400),
            ("async_deadline_s", self.async_deadline_s > 0 && self.async_deadline_s <= 86_400),
            ("light_s", self.light_s <= max_s),
            ("local_ms", self.local_ms <= 86_400_000),
            ("loss_ppm", self.loss_ppm <= 1_000_000),
            ("up_bps", self.up_bps > 0),
            ("down_bps", self.down_bps > 0),
            ("packet", self.packet > 0),
            ("ttl_s", self.ttl_s > 0 && self.ttl_s <= max_s),
            ("version_s", self.version_s > 0 && self.version_s <= max_s),
            ("joules_byte", self.joules_byte > 0.0 && self.joules_byte.is_finite()),
            ("energy_j", self.energy_j >= 0.0 && self.energy_j.is_finite()),
            ("tasks_per_user", self.tasks_per_user > 0),
            ("policies", policies_valid),
            ("modes", modes_valid),
            ("regions", regions_valid),
        ]
        .into_iter()
        .find_map(|(field, ok)| (!ok).then_some(field))
    }

    pub(crate) fn validate(&self, case_name: &str) -> Result<(), String> {
        match self.first_invalid_field() {
            Some(field) => Err(format!("config parameters out of range for {case_name}: {field}")),
            None => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) enum Engine {
    Detailed,
    Cohort,
}

impl Engine {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Engine::Detailed => "detailed",
            Engine::Cohort => "cohort",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) enum TrunkMode {
    SharedFifo,
    MatchedIndependent,
}

impl TrunkMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            TrunkMode::SharedFifo => "shared_fifo",
            TrunkMode::MatchedIndependent => "matched_independent",
        }
    }
    pub(crate) fn parse(s: &str) -> Result<Self, String> {
        match s {
            "shared_fifo" => Ok(TrunkMode::SharedFifo),
            "matched_independent" => Ok(TrunkMode::MatchedIndependent),
            other => Err(format!("unknown trunk mode: {other}")),
        }
    }
}

pub(crate) fn object_weights(c: &CaseConfig) -> Result<[f64; NUM_OBJECTS], String> {
    let mut w = [0.0f64; NUM_OBJECTS];
    if c.external {
        let ranks = external_ranks()?;
        let sum: f64 = ranks.iter().sum::<u64>() as f64;
        if ranks.is_empty() || sum <= 0.0 {
            return Err("data/ranks.json has no positive rank weights".into());
        }
        for (i, &r) in ranks.iter().take(NUM_OBJECTS).enumerate() {
            w[i] = r as f64 / sum;
        }
    } else if c.uniform {
        w.fill(1.0 / NUM_OBJECTS as f64);
    } else {
        // Exact analytical bin probabilities of floor(64 * U^4) for U ~ Uniform(0, 1).
        for (i, slot) in w.iter_mut().enumerate() {
            let lo = (i as f64 / NUM_OBJECTS as f64).powf(0.25);
            let hi = ((i + 1) as f64 / NUM_OBJECTS as f64).powf(0.25);
            *slot = hi - lo;
        }
    }
    Ok(w)
}

/// Deterministic integer apportionment conserving `sum(out) == total` exactly.
/// Uses exact categorical draws for small counts (`<= 128`) to prevent low-count skew,
/// and exact floor + unbiased randomized remainder draws for larger counts (`O(len)`).
pub(crate) fn apportion(total: u64, weights: &[f64], tag: u64) -> Result<Vec<u64>, String> {
    let n = weights.len();
    let mut out = vec![0u64; n];
    if total == 0 || n == 0 {
        return Ok(out);
    }
    let wsum: f64 = weights.iter().sum();
    if wsum.is_nan() || wsum <= 0.0 {
        return Err("apportion requires positive weight sum".into());
    }
    if total <= 128 {
        let mut cdf = Vec::with_capacity(n);
        let mut acc = 0.0;
        for &w in weights {
            acc += w / wsum;
            cdf.push(acc);
        }
        if let Some(last) = cdf.last_mut() {
            *last = 1.0;
        }
        for i in 0..total {
            let u = u01(mix_u64(tag ^ i.wrapping_mul(SEED_SALT_GOLDEN)));
            let idx = cdf.partition_point(|&c| c <= u).min(n - 1);
            out[idx] += 1;
        }
        return Ok(out);
    }
    let mut assigned = 0u64;
    let mut fracs = Vec::with_capacity(n);
    for (i, &w) in weights.iter().enumerate() {
        let exact = (total as f64) * (w / wsum);
        let base = exact.floor() as u64;
        out[i] = base;
        assigned += base;
        fracs.push((i, exact - base as f64));
    }
    let rem = total - assigned;
    if rem > 0 {
        // Weighted deterministic selection without replacement using exponential keys.
        let mut scored: Vec<(f64, usize)> = fracs
            .into_iter()
            .map(|(i, f)| {
                let u =
                    u01(mix_u64(tag ^ (i as u64).wrapping_mul(SEED_SALT_MULTIPLIER))).max(1e-12);
                let key = if f <= 0.0 { f64::NEG_INFINITY } else { u.ln() / f };
                (key, i)
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        for &(_, idx) in scored.iter().take(rem as usize) {
            out[idx] += 1;
        }
    }
    if out.iter().sum::<u64>() != total {
        return Err("apportion failed to conserve total".into());
    }
    Ok(out)
}

/// Deterministic integer largest-remainder partitioning for exact matched capacity splits.
pub(crate) fn partition_u64(total: u64, shares: &[f64]) -> Result<Vec<u64>, String> {
    let n = shares.len();
    let sum: f64 = shares.iter().sum();
    if n == 0 || sum.is_nan() || sum <= 0.0 {
        return Err("partition requires positive shares".into());
    }
    let mut out = vec![0u64; n];
    let mut rem_pairs = Vec::with_capacity(n);
    let mut assigned = 0u64;
    for (i, &s) in shares.iter().enumerate() {
        let exact = (total as f64) * (s / sum);
        let base = exact.floor() as u64;
        out[i] = base;
        assigned += base;
        rem_pairs.push((exact - base as f64, i));
    }
    rem_pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let rem = total - assigned;
    for &(_, idx) in rem_pairs.iter().take(rem as usize) {
        out[idx] += 1;
    }
    if out.iter().sum::<u64>() != total {
        return Err("partition failed to conserve total".into());
    }
    Ok(out)
}
