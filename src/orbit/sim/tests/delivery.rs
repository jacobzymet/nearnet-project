//! Write confirmation and one-way telemetry delivery tests.

use super::common::{WorkloadRequest, make_req, make_two_station_scenario};
use crate::orbit::contacts::build_contact_plan;
use crate::orbit::kepler::EphemerisModel;
use crate::orbit::schema::{DropReason, PopulationSpec, RequestStatus};
use crate::orbit::sim::engine::simulate_policy;
use crate::orbit::sim::{ALL_POLICIES, generate_workload};

#[test]
fn direct_live_keeps_later_arrivals_and_does_not_loop_to_wait() {
    use crate::orbit::fixtures::{direct_link, surface_station};
    use crate::orbit::schema::OutageSpec;
    let mut scenario = make_two_station_scenario(1.0, 80_000, false, 30, vec![], vec![]);
    scenario.stations.push(surface_station("R", "relay", 0.0, 0));
    scenario.links = vec![
        direct_link("fast", "A", "R", 80_000, false),
        direct_link("slow", "A", "R", 16_000, false),
        direct_link("last", "R", "B", 80_000, false),
        direct_link("back", "R", "A", 40_000, false),
    ];
    scenario.outages.push(OutageSpec {
        id: "down".into(),
        link_id: "last".into(),
        start_s: 0.0,
        end_s: 4.0,
        reason: "maintenance".into(),
    });
    let simulate = |scenario: &crate::orbit::schema::Scenario, policy: &str, deadline_us| {
        let ephem = EphemerisModel::new(scenario);
        let (links, contacts, _) = build_contact_plan(scenario, &ephem).unwrap();
        let req = WorkloadRequest {
            req_bytes: 10_000,
            resp_bytes: 0,
            cacheable: false,
            deadline_us,
            ..make_req(1)
        };
        simulate_policy(policy, scenario, &links, &contacts, &[req]).requests.remove(0)
    };
    let live = simulate(&scenario, "direct", 7_000_000);
    assert_eq!(live.completed_us, Some(7_000_000));
    assert_eq!(live.hops[0].link_id, "slow");
    assert_eq!(live.total_contact_wait_us, 0);
    assert_eq!(simulate(&scenario, "direct", 6_999_999).status, RequestStatus::Dropped);
    scenario.links.retain(|link| link.id != "slow");
    assert_eq!(simulate(&scenario, "direct", 10_000_000).status, RequestStatus::Dropped);
    assert_eq!(simulate(&scenario, "cgr", 10_000_000).completed_us, Some(6_000_000));
}

#[test]
fn unconfirmed_writes_never_succeed_and_one_way_telemetry_separate() {
    // 1. Bidirectional link: zero-byte-response write must NEVER be delivered,
    //    while one-way telemetry (!is_write, resp_bytes=0) succeeds in 1 hop,
    //    and confirmed write (is_write, resp_bytes=64) succeeds in 2 hops.
    let scenario_bi = make_two_station_scenario(1.0, 10_000_000, true, 120, vec![], vec![]);
    let ephem_bi = EphemerisModel::new(&scenario_bi);
    let (directed_bi, contacts_bi, _) = build_contact_plan(&scenario_bi, &ephem_bi).unwrap();

    let zero_resp_write = WorkloadRequest {
        population_id: "p_write0".into(),
        resp_bytes: 0,
        is_write: true,
        cacheable: false,
        object_key: "p_write0:obj-0".into(),
        ..make_req(1)
    };
    let confirmed_write = WorkloadRequest {
        population_id: "p_write64".into(),
        created_us: 5_000_000,
        req_bytes: 512,
        resp_bytes: 64,
        is_write: true,
        cacheable: false,
        object_key: "p_write64:obj-0".into(),
        ..make_req(2)
    };
    let one_way_telem = WorkloadRequest {
        population_id: "p_telem".into(),
        created_us: 10_000_000,
        req_bytes: 512,
        resp_bytes: 0,
        cacheable: false,
        object_key: "p_telem:obj-0".into(),
        ..make_req(3)
    };

    for policy in ALL_POLICIES {
        let res = simulate_policy(
            policy,
            &scenario_bi,
            &directed_bi,
            &contacts_bi,
            &[zero_resp_write.clone(), confirmed_write.clone(), one_way_telem.clone()],
        );
        assert_eq!(res.requests[0].status, RequestStatus::Dropped, "policy {}", policy);
        assert_eq!(res.requests[0].drop_reason, Some(DropReason::UnconfirmedWrite));
        assert_eq!(res.requests[0].completed_us, None);
        assert_eq!(res.requests[0].latency_us, None);

        assert_eq!(res.requests[1].status, RequestStatus::Delivered, "policy {}", policy);
        assert_eq!(res.requests[1].hops.len(), 2);
        assert_eq!(res.requests[1].hops[0].phase, "request");
        assert_eq!(res.requests[1].hops[1].phase, "response");

        assert_eq!(res.requests[2].status, RequestStatus::Delivered, "policy {}", policy);
        assert_eq!(res.requests[2].hops.len(), 1);
        assert_eq!(res.requests[2].hops[0].phase, "request");
        assert!(!res.requests[2].cache_hit);
    }

    // 2. Unidirectional link A -> B: confirmed write cannot return ack -> dropped,
    //    while one-way telemetry still delivers!
    let scenario_uni = make_two_station_scenario(1.0, 10_000_000, false, 120, vec![], vec![]);
    let ephem_uni = EphemerisModel::new(&scenario_uni);
    let (directed_uni, contacts_uni, _) = build_contact_plan(&scenario_uni, &ephem_uni).unwrap();

    for policy in ALL_POLICIES {
        let res = simulate_policy(
            policy,
            &scenario_uni,
            &directed_uni,
            &contacts_uni,
            &[confirmed_write.clone(), one_way_telem.clone()],
        );
        assert_eq!(
            res.requests[0].status,
            RequestStatus::Dropped,
            "write without return confirmation must drop under {}",
            policy
        );
        assert_eq!(res.requests[0].completed_us, None);
        assert_eq!(
            res.requests[1].status,
            RequestStatus::Delivered,
            "one-way telemetry must deliver on unidirectional link under {}",
            policy
        );
    }

    // 3. generate_workload never marks resp_bytes == 0 telemetry as cacheable
    let telem_pop = PopulationSpec {
        id: "telem".to_string(),
        name: "Telemetry".to_string(),
        source_station: "A".to_string(),
        destination_station: "B".to_string(),
        request_count: 5,
        req_bytes: 512,
        resp_bytes: 0,
        write_fraction: 0.0,
        cacheable_fraction: 1.0,
        catalog_size: 2,
        ttl_s: 600,
        deadline_s: 3600,
        start_offset_s: 0,
        window_s: Some(10),
    };
    let s_telem = make_two_station_scenario(1.0, 10_000_000, false, 60, vec![], vec![telem_pop]);
    let w_telem = generate_workload(&s_telem).unwrap();
    assert!(w_telem.iter().all(|r| !r.is_write && !r.cacheable && r.resp_bytes == 0));
}

#[test]
fn even_sample_percentiles_use_empirical_ranks() {
    let scenario = make_two_station_scenario(1.0, 10_000_000, true, 120, vec![], vec![]);
    let ephem = EphemerisModel::new(&scenario);
    let (links, contacts, _) = build_contact_plan(&scenario, &ephem).unwrap();
    let requests = [make_req(1), WorkloadRequest { resp_bytes: 2000, ..make_req(2) }];
    let result = simulate_policy("direct", &scenario, &links, &contacts, &requests);
    let a = result.requests[0].latency_us.unwrap();
    let b = result.requests[1].latency_us.unwrap();
    assert_ne!(a, b);
    let p50 = a.min(b) as f64 / 1_000_000.0;
    let p95 = a.max(b) as f64 / 1_000_000.0;
    assert_eq!(result.summary.conditional_p50_s, Some(p50));
    assert_eq!(result.summary.conditional_p95_s, Some(p95));
}

#[test]
fn contact_wait_and_queue_congestion_are_reported_separately() {
    use crate::orbit::schema::OutageSpec;

    // Link AB is down [0s, 20s], then opens at 20s with 80 kbps (10 KB/s).
    let scenario = make_two_station_scenario(
        1.0,
        80_000,
        true,
        120,
        vec![OutageSpec {
            id: "o_init".into(),
            link_id: "AB".into(),
            start_s: 0.0,
            end_s: 20.0,
            reason: "pre_contact".into(),
        }],
        vec![],
    );
    let ephem = EphemerisModel::new(&scenario);
    let (links, contacts, _) = build_contact_plan(&scenario, &ephem).unwrap();

    // Two 10 KB one-way telemetry bundles arrive at t = 1s and t = 2s before contact opens at 20s.
    let r1 = WorkloadRequest {
        created_us: 1_000_000,
        req_bytes: 10_000,
        resp_bytes: 0,
        cacheable: false,
        ..make_req(1)
    };
    let r2 = WorkloadRequest {
        created_us: 2_000_000,
        req_bytes: 10_000,
        resp_bytes: 0,
        cacheable: false,
        ..make_req(2)
    };
    let result = simulate_policy("cgr", &scenario, &links, &contacts, &[r1, r2]);
    let t1 = &result.requests[0];
    let t2 = &result.requests[1];

    // First bundle waits 19s for contact window, 0s for busy transmitter.
    assert_eq!(t1.hops[0].contact_wait_us, 19_000_000);
    assert_eq!(t1.hops[0].queue_wait_us, 0);
    assert_eq!(t1.total_contact_wait_us, 19_000_000);
    assert_eq!(t1.total_queue_wait_us, 0);

    // Second bundle waits 18s for contact window, plus 1s behind first bundle on busy transmitter.
    assert_eq!(t2.hops[0].contact_wait_us, 18_000_000);
    assert_eq!(t2.hops[0].queue_wait_us, 1_000_000);
    assert_eq!(t2.total_contact_wait_us, 18_000_000);
    assert_eq!(t2.total_queue_wait_us, 1_000_000);
    assert_eq!(
        t2.hops[0].ready_us + t2.hops[0].contact_wait_us + t2.hops[0].queue_wait_us,
        t2.hops[0].tx_start_us
    );
}

#[test]
fn earth_mars_empirical_cdf_at_3000s_and_contact_vs_queue_wait() {
    use crate::orbit::schema::Scenario;
    use crate::orbit::sim::run_simulation;

    let raw = std::fs::read_to_string("scenarios/orbit_earth_mars.json")
        .expect("read orbit_earth_mars.json");
    let scenario: Scenario = serde_json::from_str(&raw).expect("parse orbit_earth_mars.json");
    let out = run_simulation(&scenario, Some("all")).expect("simulate earth-mars");

    // Direct Live delivered 8 of 56 requests by 3,000 s (~14.3%) with the active outage
    // under the corrected J2000 ecliptic obliquity frame.
    let direct = out.policies.iter().find(|p| p.policy == "direct").unwrap();
    assert_eq!(direct.summary.total_requests, 56);
    let delivered_by_3000 = direct
        .requests
        .iter()
        .filter(|r| r.latency_us.is_some_and(|lat| lat <= 3_000_000_000))
        .count();
    assert_eq!(delivered_by_3000, 8, "expected 8/56 direct deliveries by 3,000 s");
    let direct_by_3000 = direct
        .summary
        .cdf
        .iter()
        .rev()
        .find(|pt| pt.latency_s <= 3_000.0)
        .expect("cdf point <= 3000s")
        .fraction;
    assert!(
        (direct_by_3000 - (delivered_by_3000 as f64 / 56.0)).abs() < 1e-9,
        "expected {delivered_by_3000}/56 at 3000s, got {direct_by_3000}"
    );

    // Simulation checks: Contact Routing req 1 waits ~2,475 s for its first contact with 0 transmitter queue wait
    // under the corrected J2000 ecliptic obliquity frame.
    let cgr = out.policies.iter().find(|p| p.policy == "cgr").unwrap();
    let req1 = cgr.requests.iter().find(|r| r.id == 1).unwrap();
    assert!(
        req1.hops[0].contact_wait_us > 2_000_000_000,
        "expected ~2,475s contact wait, got {} us",
        req1.hops[0].contact_wait_us
    );
    assert_eq!(
        req1.hops[0].queue_wait_us, 0,
        "req 1 transmitted immediately when contact opened; queue_wait_us must be 0"
    );
    assert_eq!(
        req1.hops[0].ready_us + req1.hops[0].contact_wait_us + req1.hops[0].queue_wait_us,
        req1.hops[0].tx_start_us
    );
}

#[test]
fn invalid_orbit_parameters_clearance_ids_and_parents_are_rejected() {
    use crate::orbit::schema::{BodySpec, EditAction, OrbitElements, Scenario, ScenarioEdit};
    use crate::orbit::sim::run_simulation;

    let raw = std::fs::read_to_string("scenarios/orbit_earth_mars.json")
        .expect("read orbit_earth_mars.json");
    let base: Scenario = serde_json::from_str(&raw).expect("parse orbit_earth_mars.json");

    // 1. Eccentricity >= 1.0 (e.g. 1.2) rejected after edits with field-specific error.
    let mut bad_ecc = base.clone();
    let mut earth_orbit = bad_ecc.bodies[1].orbit.clone().unwrap();
    earth_orbit.eccentricity = 1.2;
    bad_ecc.edits.push(ScenarioEdit {
        id: "e_bad_ecc".into(),
        recorded_at_iso: "2026-01-01T00:00:00Z".into(),
        note: None,
        action: EditAction::UpdateBodyOrbit { body_id: "earth".into(), orbit: earth_orbit },
    });
    let err = run_simulation(&bad_ecc, Some("direct")).unwrap_err();
    assert!(err.contains("eccentricity"), "expected field-specific eccentricity error: {err}");

    // 2. Phobos orbiting Sun (periapsis ~9235 km inside Sun radius 695,700 km) rejected.
    let mut phobos_sun = base.clone();
    phobos_sun.edits.push(ScenarioEdit {
        id: "e_phobos_sun".into(),
        recorded_at_iso: "2026-01-01T00:00:00Z".into(),
        note: None,
        action: EditAction::AddBody {
            body: BodySpec {
                id: "phobos".into(),
                name: "Phobos".into(),
                parent: Some("sun".into()),
                radius_km: 11.27,
                occult_radius_km: None,
                rotation_period_s: 0.0,
                prime_meridian_deg: 0.0,
                obliquity_deg: 0.0,
                color: "#cfd8dc".into(),
                orbit: Some(OrbitElements {
                    semi_major_axis_km: 9376.0,
                    eccentricity: 0.015,
                    inclination_deg: 1.1,
                    raan_deg: 0.0,
                    arg_periapsis_deg: 0.0,
                    mean_anomaly_deg: 45.0,
                    mu_km3_s2: 42828.37,
                }),
            },
        },
    });
    let err = run_simulation(&phobos_sun, Some("direct")).unwrap_err();
    assert!(err.contains("periapsis") && err.contains("sun"), "expected clearance error: {err}");

    // 3. Phobos orbiting Mars succeeds.
    let mut phobos_mars = phobos_sun.clone();
    if let EditAction::AddBody { ref mut body } = phobos_mars.edits[0].action {
        body.parent = Some("mars".into());
    }
    assert!(run_simulation(&phobos_mars, Some("direct")).is_ok());

    // 4. Duplicate body ID rejected.
    let mut dup_body = base.clone();
    dup_body.bodies.push(dup_body.bodies[1].clone());
    let err = run_simulation(&dup_body, Some("direct")).unwrap_err();
    assert!(err.contains("duplicate body id"), "expected duplicate id error: {err}");

    // 5. Unknown parent body rejected.
    let mut bad_parent = base.clone();
    bad_parent.bodies[1].parent = Some("jupiter".into());
    let err = run_simulation(&bad_parent, Some("direct")).unwrap_err();
    assert!(err.contains("unknown body 'jupiter'"), "expected unknown parent error: {err}");

    // 6. Parent hierarchy cycle rejected.
    let mut cycle = base.clone();
    cycle.bodies[0].parent = Some("earth".into());
    let err = run_simulation(&cycle, Some("direct")).unwrap_err();
    assert!(err.contains("cycle"), "expected hierarchy cycle error: {err}");

    // 7. Unknown edit target rejected.
    let mut bad_target = base.clone();
    bad_target.edits.push(ScenarioEdit {
        id: "e_missing".into(),
        recorded_at_iso: "2026-01-01T00:00:00Z".into(),
        note: None,
        action: EditAction::UpdateBodyOrbit {
            body_id: "pluto".into(),
            orbit: base.bodies[1].orbit.clone().unwrap(),
        },
    });
    let err = run_simulation(&bad_target, Some("direct")).unwrap_err();
    assert!(err.contains("unknown body 'pluto'"), "expected edit target error: {err}");
}
