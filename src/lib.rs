//! Deterministic network, archive, and orbital simulation tools.
//!
//! Binary entry points map to modules as follows:
//! - `orbit` (`src/bin/orbit.rs`): [`orbit`], Keplerian ephemeris, contacts, CGR simulation, and verification.
//! - `study` (`src/bin/study.rs`): [`study`], independent regional-cell task simulation.
//! - `trunk` (`src/bin/trunk.rs`): [`trunk`], shared-link contention with detailed and cohort engines.
//! - `gate` (`src/bin/gate.rs`): [`gate`], allowlisted CONNECT router.
//! - `vault` (`src/bin/vault.rs`): [`vault`], signed bundle and revocation archive.
//! - `carriage` (`src/bin/carriage.rs`): [`carriage`], vault and federation carriage node.
//! - `peer` (`src/bin/peer.rs`): [`fed`], mTLS federation node.
//! - `replay` (`src/bin/replay.rs`): [`replay`], deterministic virtual federation and packet replay.
//!
//! All serialization and propagation timing uses the integer-microsecond rule in
//! [`arrival_us`]. Simulators use discrete-event heaps driven by explicit inputs and
//! never read the wall clock. Stateful file, socket, and wall-clock side effects live in
//! `fed::node`, `fed::store`, `vault::store`, `vault::cli`, `carriage::node`,
//! `carriage::control`, `gate`, and the CLI input/output paths.

pub mod carriage;
mod cli;
pub mod fed;
mod fs_util;
pub mod gate;
pub mod orbit;
pub mod replay;
pub(crate) mod sim_common;
pub mod study;
pub mod trunk;
pub(crate) mod util;
pub mod vault;

#[cfg(test)]
mod test_util;

/// Time from enqueue at an idle transmitter to last bit received.
pub fn arrival_us(now: u64, bytes: u64, bps: u64, light_us: u64, up: bool) -> Option<u64> {
    if !up || bps == 0 {
        return None;
    }
    now.checked_add(bytes.checked_mul(8_000_000)?.div_ceil(bps))?.checked_add(light_us)
}

#[cfg(test)]
mod tests;
