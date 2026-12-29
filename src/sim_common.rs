//! Shared deterministic simulation primitives used by trunk, study, orbit, and replay.
//!
//! All helpers here preserve the exact arithmetic, ordering, and serialization shapes
//! of the simulators that use them.

pub(crate) mod cache;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::arrival_us;

/// Microseconds per second.
pub(crate) const US_PER_SEC: u64 = 1_000_000;
/// Wire framing header bytes charged once per packet/message.
pub(crate) const WIRE_HEADER_BYTES: u64 = 40;
/// Largest byte count for which `arrival_us` can multiply by 8_000_000 without overflow.
pub(crate) const MAX_ARRIVAL_BYTES: u64 = u64::MAX / 8_000_000;
/// Fixed catalog size used by the trunk and study simulators.
pub(crate) const NUM_OBJECTS: usize = 64;
/// Number of task classes shared by trunk and study.
pub(crate) const NUM_CLASSES: usize = 6;
pub(crate) const CLASS_NAMES: [&str; NUM_CLASSES] =
    ["read", "search", "private", "write", "async", "service"];
pub(crate) const CLASS_PROBS: [f64; NUM_CLASSES] = [0.55, 0.10, 0.10, 0.10, 0.10, 0.05];
pub(crate) const BASE_OBJECT_SIZE_BYTES: u64 = 65_536;
pub(crate) const OBJECT_SIZE_TIERS: usize = 4;

/// SplitMix64 increment (golden ratio) and finalizer multipliers.
pub(crate) const SPLITMIX_GAMMA: u64 = 0x9e37_79b9_7f4a_7c15;
pub(crate) const SPLITMIX_MUL_1: u64 = 0xbf58_476d_1ce4_e5b9;
pub(crate) const SPLITMIX_MUL_2: u64 = 0x94d0_49bb_1331_11eb;
/// Seed salts used to derive independent deterministic streams.
pub(crate) const SEED_SALT_GOLDEN: u64 = 0x9e37_79b9_7f4a_7c15;
pub(crate) const SEED_SALT_MULTIPLIER: u64 = 0x517c_c1b7_2722_0a95;

/// SplitMix64 mixing finalizer without the state increment.
pub(crate) fn mix_u64(mut n: u64) -> u64 {
    n = (n ^ (n >> 30)).wrapping_mul(SPLITMIX_MUL_1);
    n = (n ^ (n >> 27)).wrapping_mul(SPLITMIX_MUL_2);
    n ^ (n >> 31)
}

/// Single SplitMix64 draw: add the golden-ratio increment, then finalize.
pub(crate) fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(SPLITMIX_GAMMA);
    mix_u64(x)
}

/// Advance a SplitMix64 state and return the next output.
pub(crate) fn next_splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(SPLITMIX_GAMMA);
    mix_u64(*state)
}

/// Convert 64 random bits into a 53-bit uniform double in `[0, 1)`.
pub(crate) fn u01(bits: u64) -> f64 {
    ((bits >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
}

/// Task classes shared by the trunk and study simulators.
///
/// Variant order matches the legacy numeric `kind` ordering used for event ties.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum TaskClass {
    #[default]
    Read,
    Search,
    Private,
    Write,
    Async,
    Service,
}

impl TaskClass {
    pub(crate) const ALL: [TaskClass; NUM_CLASSES] = [
        TaskClass::Read,
        TaskClass::Search,
        TaskClass::Private,
        TaskClass::Write,
        TaskClass::Async,
        TaskClass::Service,
    ];

    pub(crate) fn from_index(index: usize) -> Result<Self, String> {
        Self::ALL.get(index).copied().ok_or_else(|| format!("invalid task class index: {index}"))
    }

    pub(crate) fn index(self) -> usize {
        self as usize
    }

    pub(crate) fn as_str(self) -> &'static str {
        CLASS_NAMES[self.index()]
    }

    /// Read and search classes are public/cacheable.
    pub(crate) fn is_public(self) -> bool {
        matches!(self, TaskClass::Read | TaskClass::Search)
    }

    /// Read, search, and private tasks address catalog objects during expansion.
    pub(crate) fn has_object_catalog(self) -> bool {
        matches!(self, TaskClass::Read | TaskClass::Search | TaskClass::Private)
    }

    /// Write, async, and service tasks use the larger fixed leg payloads.
    pub(crate) fn is_bulk(self) -> bool {
        matches!(self, TaskClass::Write | TaskClass::Async | TaskClass::Service)
    }

    pub(crate) fn is_async(self) -> bool {
        matches!(self, TaskClass::Async)
    }

    pub(crate) fn is_service(self) -> bool {
        matches!(self, TaskClass::Service)
    }

    pub(crate) fn is_search(self) -> bool {
        matches!(self, TaskClass::Search)
    }
}

impl Serialize for TaskClass {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.index() as u64)
    }
}

impl<'de> Deserialize<'de> for TaskClass {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let index = u64::deserialize(deserializer)?;
        let index = usize::try_from(index).map_err(serde::de::Error::custom)?;
        TaskClass::from_index(index).map_err(serde::de::Error::custom)
    }
}

/// Deterministic object size for catalog entry `id`.
pub(crate) fn obj_size(id: usize) -> u64 {
    BASE_OBJECT_SIZE_BYTES << (id % OBJECT_SIZE_TIERS)
}

/// Deterministic object size for an explicit tier in `0..4`.
pub(crate) fn size_from_tier(tier: usize) -> u64 {
    BASE_OBJECT_SIZE_BYTES << tier
}

/// Payload bytes plus per-packet wire headers.
pub(crate) fn wire_bytes_for(payload: u64, packet: u64) -> u64 {
    payload + payload.div_ceil(packet) * WIRE_HEADER_BYTES
}

/// Leg payload size by task class, hop leg, and object size tier.
pub(crate) fn leg_payload(class: TaskClass, leg: u64, size_tier: usize) -> u64 {
    match leg {
        0 => 64,
        1 => 40,
        2 => 512,
        3 => 3200,
        4 | 6 => {
            if class.is_bulk() {
                2048
            } else {
                512
            }
        }
        5 if class.is_search() => 4096,
        _ => {
            if class.is_bulk() {
                512
            } else {
                size_from_tier(size_tier)
            }
        }
    }
}

/// Final hop leg index: search-dependent reads use leg 7, all others leg 5.
pub(crate) fn final_leg_for(class: TaskClass) -> u64 {
    if class.is_search() { 7 } else { 5 }
}

pub(crate) fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// Exact serialization + propagation arrival time routed through `nearnet::arrival_us`.
///
/// Chunks at exact zero-remainder multiples of `bps / gcd(bps, 8_000_000)` only if `bytes`
/// exceeds `MAX_ARRIVAL_BYTES` (~2.3 TB), ensuring overflow-freedom and bit-exactness.
/// Returns `Ok(None)` when the link is down, `bps == 0`, or the checked arrival calculation
/// overflows; returns `Err` only when the rate cannot be chunked without overflow.
pub(crate) fn wire_arrival_us(
    now: u64,
    bytes: u64,
    bps: u64,
    light_us: u64,
    up: bool,
) -> Result<Option<u64>, String> {
    if !up || bps == 0 {
        return Ok(None);
    }
    if bytes <= MAX_ARRIVAL_BYTES {
        return Ok(arrival_us(now, bytes, bps, light_us, true));
    }
    let unit = bps / gcd_u64(bps, 8_000_000);
    if unit > MAX_ARRIVAL_BYTES {
        return Err(format!("bps={bps} has chunk unit {unit} exceeding MAX_ARRIVAL_BYTES"));
    }
    let chunk = (MAX_ARRIVAL_BYTES / unit) * unit;
    let mut t = now;
    let mut rem = bytes;
    while rem > MAX_ARRIVAL_BYTES {
        let Some(next_t) = arrival_us(t, chunk, bps, 0, true) else {
            return Ok(None);
        };
        t = next_t;
        rem -= chunk;
    }
    Ok(arrival_us(t, rem, bps, light_us, true))
}

/// Paired blackout window in microseconds after training.
pub(crate) fn blackout_window(training_s: u64, blackout: [u64; 2]) -> (u64, u64) {
    ((blackout[0] + training_s) * US_PER_SEC, (blackout[1] + training_s) * US_PER_SEC)
}

/// Whether weather slows the link at virtual time `t_us`.
pub(crate) fn weather_slowed(weather: bool, t_us: u64) -> bool {
    weather && (t_us / US_PER_SEC / 3600) % 3 == 1
}

/// Deterministic packet-loss probability for a batch of `packets`.
pub(crate) fn batch_loss_probability(loss_ppm: u64, packets: u64) -> f64 {
    if loss_ppm == 0 {
        0.0
    } else if loss_ppm >= US_PER_SEC {
        1.0
    } else {
        1.0 - (1.0 - loss_ppm as f64 / US_PER_SEC as f64).powf(packets as f64)
    }
}

/// Load the shared catalog rank weights fixture.
pub(crate) fn external_ranks() -> Result<Vec<u64>, String> {
    serde_json::from_str(include_str!("../data/ranks.json"))
        .map_err(|error| format!("invalid data/ranks.json: {error}"))
}

/// Merge a case object over the scenario root and deserialize it as `T`.
pub(crate) fn merge_case_config<T: DeserializeOwned>(
    root: &Value,
    case_name: &str,
) -> Result<T, String> {
    let mut merged = root.clone();
    let case = root
        .get("cases")
        .and_then(Value::as_object)
        .and_then(|cases| cases.get(case_name))
        .and_then(Value::as_object)
        .ok_or_else(|| format!("invalid case config: {case_name}"))?;
    for (key, value) in case {
        merged[key] = value.clone();
    }
    serde_json::from_value(merged)
        .map_err(|error| format!("invalid config for {case_name}: {error}"))
}

/// Return the shared "out of range" error when any named range check fails.
pub(crate) fn validate_config_fields(
    case_name: &str,
    checks: &[(&str, bool)],
) -> Result<(), String> {
    if let Some((field, _)) = checks.iter().find(|(_, ok)| !*ok) {
        return Err(format!("config parameters out of range for {case_name}: {field}"));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod test_support {
    /// Convert string literals into owned CLI argv vectors for parser tests.
    pub(crate) fn cli_args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }
}
