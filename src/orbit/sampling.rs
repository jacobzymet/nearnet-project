//! Shared ephemeris sampling helpers for simulation trajectories and CLI output.

use crate::orbit::kepler::EphemerisModel;
use crate::orbit::schema::Scenario;

pub(crate) struct SampledPositions {
    pub(crate) bodies: Vec<[f64; 3]>,
    pub(crate) stations: Vec<[f64; 3]>,
}

/// Sample body and station positions in scenario declaration order at `t_s`.
pub(crate) fn sample_scenario_positions(
    ephem: &EphemerisModel,
    scenario: &Scenario,
    t_s: f64,
) -> Result<SampledPositions, String> {
    let snapshot = ephem.snapshot(t_s)?;
    let bodies = scenario
        .bodies
        .iter()
        .map(|body| {
            snapshot
                .body_positions
                .get(&body.id)
                .copied()
                .map(|pos| pos.to_array())
                .ok_or_else(|| format!("missing body position for '{}'", body.id))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let stations = scenario
        .stations
        .iter()
        .map(|station| {
            snapshot
                .station_states
                .get(&station.id)
                .map(|state| state.pos.to_array())
                .ok_or_else(|| format!("missing station position for '{}'", station.id))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SampledPositions { bodies, stations })
}
