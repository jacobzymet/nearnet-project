//! Contact-plan outage segmentation, schema round-trip, and acquisition tests.

use super::common::{make_two_station_scenario, surface_station};
use crate::orbit::contacts::build_contact_plan;
use crate::orbit::kepler::EphemerisModel;
use crate::orbit::schema::{OutageSpec, PopulationSpec, RequestStatus, SimulationOutput};
use crate::orbit::sim::{ALL_POLICIES, run_simulation};

#[test]
fn scheduled_outages_treated_as_announced_contacts_and_schema_preserved() {
    let pop = PopulationSpec {
        id: "ops".to_string(),
        name: "Ops".to_string(),
        source_station: "A".to_string(),
        destination_station: "B".to_string(),
        request_count: 4,
        req_bytes: 512,
        resp_bytes: 2048,
        write_fraction: 0.25,
        cacheable_fraction: 0.75,
        catalog_size: 2,
        ttl_s: 600,
        deadline_s: 120,
        start_offset_s: 15,
        window_s: Some(10),
    };
    let scenario = make_two_station_scenario(
        1.0,
        10_000_000,
        true,
        120,
        vec![OutageSpec {
            id: "sched_1".to_string(),
            link_id: "AB".to_string(),
            start_s: 10.0,
            end_s: 40.0,
            reason: "scheduled_maintenance".to_string(),
        }],
        vec![pop],
    );

    let out = run_simulation(&scenario, Some("all")).unwrap();
    assert_eq!(out.policies.len(), ALL_POLICIES.len());
    assert!(
        out.down_intervals.iter().any(|d| d.reason == "outage:scheduled_maintenance"),
        "scheduled outage must appear in down_intervals"
    );
    // Contacts must be split around [10s, 40s] (announced contacts)
    assert!(out.contacts.iter().all(|c| c.end_us <= 10_000_000 || c.start_us >= 40_000_000));

    // During [15s, 25s] outage: direct has no live path -> 0 delivered;
    // cgr / cache_cgr know the announced contact at 40s -> deliver all requests!
    let direct = out.policies.iter().find(|p| p.policy == "direct").unwrap();
    let cgr = out.policies.iter().find(|p| p.policy == "cgr").unwrap();
    let cache_cgr = out.policies.iter().find(|p| p.policy == "cache_cgr").unwrap();
    assert_eq!(direct.summary.delivered, 0);
    assert_eq!(cgr.summary.delivered, 4);
    assert_eq!(cache_cgr.summary.delivered, 4);

    // UI schema round-trip compatibility & trace invariants
    let json = serde_json::to_string(&out).expect("serialize SimulationOutput");
    let parsed: SimulationOutput =
        serde_json::from_str(&json).expect("deserialize SimulationOutput");
    for p in &parsed.policies {
        assert_eq!(p.summary.delivered + p.summary.dropped, p.summary.total_requests);
        for t in &p.requests {
            match t.status {
                RequestStatus::Delivered => {
                    assert!(t.completed_us.is_some());
                    assert!(t.latency_us.is_some());
                    assert!(t.drop_reason.is_none());
                }
                RequestStatus::Dropped => {
                    assert!(t.completed_us.is_none());
                    assert!(t.latency_us.is_none());
                    assert!(t.drop_reason.is_some());
                }
                RequestStatus::Pending => panic!("unexpected status: pending"),
            }
        }
    }

    // Keep shared fixture builder exercised for extending scenarios.
    let _ = surface_station("Z", "relay", 0.0, 0);
}

#[test]
fn link_acquisition_restarts_after_outages_and_coding_consumes_capacity() {
    let mut scenario = make_two_station_scenario(
        1.0,
        10_000,
        true,
        10,
        vec![OutageSpec {
            id: "o".into(),
            link_id: "AB".into(),
            start_s: 1.0,
            end_s: 3.0,
            reason: "gap".into(),
        }],
        vec![],
    );
    scenario.links[0].acquisition_us = 2_000_000;
    scenario.links[0].overhead_per_mille = 250;
    let (_, contacts, down) =
        build_contact_plan(&scenario, &EphemerisModel::new(&scenario)).unwrap();
    assert_eq!(contacts.len(), 2);
    for c in contacts {
        assert_eq!((c.start_us, c.end_us, c.bps), (5_000_000, 10_000_000, 8_000));
    }
    assert_eq!(down.iter().filter(|d| d.reason == "acquisition").count(), 4);
    scenario.links[0].overhead_per_mille = u64::MAX;
    let (_, contacts, down) =
        build_contact_plan(&scenario, &EphemerisModel::new(&scenario)).unwrap();
    assert!(contacts.is_empty());
    assert_eq!(down.iter().filter(|d| d.reason == "zero_payload_rate").count(), 2);
}

#[test]
fn invalid_policy_or_clock_is_rejected_before_sampling() {
    let mut sc = make_two_station_scenario(1.0, 10_000_000, true, 120, vec![], vec![]);
    assert!(run_simulation(&sc, Some("unknown")).is_err());
    sc.duration_s = u64::MAX;
    assert!(run_simulation(&sc, None).is_err());
    sc.duration_s = 120;
    sc.contact_step_s = 0;
    assert!(run_simulation(&sc, None).is_err());
}

#[test]
fn earth_obliquity_maps_north_pole_to_positive_ecliptic_y() {
    use std::collections::HashMap;
    let mut sc = make_two_station_scenario(1.0, 10_000_000, true, 120, vec![], vec![]);
    sc.bodies[0].obliquity_deg = 23.44;
    sc.bodies[0].rotation_period_s = 86_164.0;
    sc.bodies[0].prime_meridian_deg = 0.0;
    sc.stations[0].placement = crate::orbit::schema::StationPlacement::Surface {
        body: sc.bodies[0].id.clone(),
        lat_deg: 90.0,
        lon_deg: 0.0,
        alt_km: 0.0,
    };
    let ephem = EphemerisModel::new(&sc);
    let mut cache = HashMap::new();
    let st = ephem.station_state(&sc.stations[0].id, 0.0, &mut cache).unwrap();
    let n = st.surface_normal.expect("surface station must have a normal");
    let ob = 23.44_f64.to_radians();
    assert!(n.x.abs() < 1e-12);
    assert!((n.y - ob.sin()).abs() < 1e-12, "expected +sin(ob)={}, got {}", ob.sin(), n.y);
    assert!((n.z - ob.cos()).abs() < 1e-12, "expected +cos(ob)={}, got {}", ob.cos(), n.z);

    // Also verify equatorial point at lon=90 deg tilts to -sin(ob) in Z and +cos(ob) in Y.
    sc.stations[0].placement = crate::orbit::schema::StationPlacement::Surface {
        body: sc.bodies[0].id.clone(),
        lat_deg: 0.0,
        lon_deg: 90.0,
        alt_km: 0.0,
    };
    let ephem_eq = EphemerisModel::new(&sc);
    let mut cache_eq = HashMap::new();
    let st_eq = ephem_eq.station_state(&sc.stations[0].id, 0.0, &mut cache_eq).unwrap();
    let ne = st_eq.surface_normal.unwrap();
    assert!(ne.x.abs() < 1e-12);
    assert!((ne.y - ob.cos()).abs() < 1e-12);
    assert!((ne.z + ob.sin()).abs() < 1e-12);
}

#[test]
fn implicit_distance_floor_caps_at_reference_rate_while_preserving_proximity_gain() {
    use crate::orbit::contacts::{DirectedLink, effective_bps};

    let link = DirectedLink {
        link_id: "low_rate".into(),
        from: "A".into(),
        to: "B".into(),
        bps: 500,
        max_range_km: None,
        min_elevation_deg: 0.0,
        reference_distance_km: Some(1_000.0),
        min_bps: None,
        acquisition_us: 0,
        overhead_per_mille: 0,
    };
    // At reference distance, implicit floor must not inflate 500 bps to 1,000 bps.
    assert_eq!(effective_bps(&link, 1_000.0), 500);
    // Closer than reference distance still allows proximity gain up to 4x.
    assert_eq!(effective_bps(&link, 500.0), 2_000);
    // Explicit min_bps below bps still works.
    let mut explicit = link.clone();
    explicit.min_bps = Some(100);
    assert_eq!(effective_bps(&explicit, 2_000.0), 125);
    assert_eq!(effective_bps(&explicit, 10_000.0), 100);
}

#[test]
fn overlapping_outage_and_horizon_preserves_layers_and_union_matches_downtime() {
    use crate::orbit::contacts::union_downtime_us;

    let scenario: crate::orbit::schema::Scenario =
        serde_json::from_str(include_str!("../../../../scenarios/orbit_cislunar.json")).unwrap();
    let ephem = EphemerisModel::new(&scenario);
    let (_, contacts, down) = build_contact_plan(&scenario, &ephem).unwrap();
    let link_id = "direct_lunar_houston";
    let from = "shackleton_base";

    assert!(
        down.iter()
            .any(|d| d.link_id == link_id && d.from == from && d.reason.starts_with("outage:"))
    );
    assert!(
        down.iter()
            .any(|d| d.link_id == link_id && d.from == from && d.reason.starts_with("horizon:"))
    );
    let up_us: u64 = contacts
        .iter()
        .filter(|c| c.link_id == link_id && c.from == from)
        .map(|c| c.end_us - c.start_us)
        .sum();
    let down_union_us = union_downtime_us(&down, link_id, from);
    assert_eq!(up_us + down_union_us, scenario.duration_s * 1_000_000);
}

#[test]
fn large_contact_step_bisection_converges_within_tolerance() {
    let mut coarse: crate::orbit::schema::Scenario =
        serde_json::from_str(include_str!("../../../../scenarios/orbit_earth_mars.json")).unwrap();
    coarse.outages.clear();
    coarse.duration_s = 86_400;
    let mut fine = coarse.clone();
    coarse.contact_step_s = 3_600;
    fine.contact_step_s = 10;

    let (_, c_coarse, _) = build_contact_plan(&coarse, &EphemerisModel::new(&coarse)).unwrap();
    let (_, c_fine, _) = build_contact_plan(&fine, &EphemerisModel::new(&fine)).unwrap();
    let first_coarse = c_coarse
        .iter()
        .find(|c| c.link_id == "direct_mars_goldstone" && c.from == "jezero_base")
        .expect("expected direct_mars_goldstone contact");
    let first_fine = c_fine
        .iter()
        .find(|c| c.link_id == "direct_mars_goldstone" && c.from == "jezero_base")
        .expect("expected direct_mars_goldstone contact");
    assert!(
        first_coarse.start_us.abs_diff(first_fine.start_us) <= 200_000,
        "3600s coarse step boundary {} differed too much from fine step {}",
        first_coarse.start_us,
        first_fine.start_us
    );
}

#[test]
fn workload_rejects_positive_requests_with_no_valid_window() {
    use crate::orbit::sim::generate_workload;

    let mut sc = make_two_station_scenario(
        1.0,
        10_000_000,
        true,
        120,
        vec![],
        vec![PopulationSpec {
            id: "late".into(),
            name: "Late".into(),
            source_station: "A".into(),
            destination_station: "B".into(),
            request_count: 3,
            req_bytes: 512,
            resp_bytes: 512,
            write_fraction: 0.0,
            cacheable_fraction: 0.0,
            catalog_size: 1,
            ttl_s: 60,
            deadline_s: 60,
            start_offset_s: 120,
            window_s: None,
        }],
    );
    assert!(sc.validate().unwrap_err().contains("start_offset_s"));
    assert!(generate_workload(&sc).unwrap_err().contains("start_offset_s"));

    sc.populations[0].start_offset_s = 10;
    sc.populations[0].window_s = Some(0);
    assert!(sc.validate().unwrap_err().contains("window_s"));
    assert!(generate_workload(&sc).unwrap_err().contains("window_s"));

    // Zero request_count with out-of-range offset is harmless and allowed.
    sc.populations[0].request_count = 0;
    sc.populations[0].start_offset_s = 120;
    sc.validate().unwrap();
    assert!(generate_workload(&sc).unwrap().is_empty());
}
