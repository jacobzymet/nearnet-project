//! Shared scenario builders for analytic verification and simulator fixtures.

use crate::orbit::kepler::C_KM_PER_S;
use crate::orbit::schema::{
    BodySpec, LinkSpec, OutageSpec, PopulationSpec, Scenario, StationPlacement, StationSpec,
};

pub(crate) const ORIGIN_BODY_ID: &str = "origin";
pub(crate) const DEFAULT_STATION_COLOR: &str = "#00e5ff";
pub(crate) const DEFAULT_TEST_CACHE_BYTES: u64 = 1024 * 1024;

pub(crate) fn origin_body() -> BodySpec {
    BodySpec {
        id: ORIGIN_BODY_ID.to_string(),
        name: "Origin".to_string(),
        parent: None,
        radius_km: 1.0,
        occult_radius_km: Some(0.0),
        rotation_period_s: 0.0,
        prime_meridian_deg: 0.0,
        obliquity_deg: 0.0,
        color: "#fff".to_string(),
        orbit: None,
    }
}

pub(crate) fn surface_station(id: &str, role: &str, alt_km: f64, cache_bytes: u64) -> StationSpec {
    StationSpec {
        id: id.to_string(),
        name: id.to_string(),
        role: role.to_string(),
        placement: StationPlacement::Surface {
            body: ORIGIN_BODY_ID.to_string(),
            lat_deg: 0.0,
            lon_deg: 0.0,
            alt_km,
        },
        cache_bytes,
        color: DEFAULT_STATION_COLOR.to_string(),
    }
}

pub(crate) fn direct_link(
    id: &str,
    from: &str,
    to: &str,
    bps: u64,
    bidirectional: bool,
) -> LinkSpec {
    LinkSpec {
        id: id.to_string(),
        from: from.to_string(),
        to: to.to_string(),
        bps,
        bidirectional,
        max_range_km: None,
        min_elevation_deg: -90.0,
        reference_distance_km: None,
        min_bps: None,
        acquisition_us: 0,
        overhead_per_mille: 0,
    }
}

pub(crate) fn two_station_scenario(
    light_s: f64,
    bps: u64,
    bidirectional: bool,
    duration_s: u64,
    outages: Vec<OutageSpec>,
    populations: Vec<PopulationSpec>,
) -> Scenario {
    Scenario {
        name: "sim_test".to_string(),
        description: "unit/integration test".to_string(),
        epoch_iso: "2026-01-01T00:00:00Z".to_string(),
        seed: 7,
        duration_s,
        contact_step_s: 10,
        trajectory_samples: 16,
        bodies: vec![origin_body()],
        stations: vec![
            surface_station("A", "client", 0.0, DEFAULT_TEST_CACHE_BYTES),
            surface_station("B", "authority", light_s * C_KM_PER_S, DEFAULT_TEST_CACHE_BYTES),
        ],
        links: vec![direct_link("AB", "A", "B", bps, bidirectional)],
        populations,
        outages,
        edits: vec![],
    }
}
