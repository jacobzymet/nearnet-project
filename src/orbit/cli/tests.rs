use super::*;
use crate::orbit::kepler::{Vec3, propagate_orbit, segment_intersects_sphere, solve_kepler};
use crate::orbit::schema::{EditAction, OrbitElements, OutageSpec, ScenarioEdit};
use crate::sim_common::test_support::cli_args;
use std::ops::Sub;

#[test]
fn kepler_equation_accuracy() {
    for &e in &[0.0, 0.0167, 0.0934, 0.5, 0.85] {
        for deg in (0..360).step_by(30) {
            let m = (deg as f64).to_radians();
            let ea = solve_kepler(m, e);
            let residual = (ea - e * ea.sin() - m).abs();
            assert!(residual < 1e-11, "residual={} for e={}, deg={}", residual, e, deg);
        }
    }
}

#[test]
fn circular_orbit_period_returns_to_start() {
    let orbit = OrbitElements {
        semi_major_axis_km: 7000.0,
        eccentricity: 0.0,
        inclination_deg: 51.6,
        raan_deg: 30.0,
        arg_periapsis_deg: 0.0,
        mean_anomaly_deg: 15.0,
        mu_km3_s2: 398_600.441_8,
    };
    let period = 2.0 * std::f64::consts::PI * (7000.0_f64.powi(3) / 398_600.441_8).sqrt();
    let (p0, _) = propagate_orbit(&orbit, 0.0);
    let (p1, _) = propagate_orbit(&orbit, period);
    assert!(p0.sub(p1).norm() < 1e-6);
}

#[test]
fn occlusion_segment_sphere() {
    let a = Vec3::new(-10.0, 0.0, 0.0);
    let b = Vec3::new(10.0, 0.0, 0.0);
    assert!(segment_intersects_sphere(a, b, Vec3::ZERO, 2.0));
    assert!(!segment_intersects_sphere(a, b, Vec3::new(0.0, 3.0, 0.0), 2.0));
    assert!(!segment_intersects_sphere(a, b, Vec3::new(15.0, 0.0, 0.0), 2.0));
}

#[test]
fn verification_suite_passes() {
    let report = run_verification_suite();
    assert!(report.passed, "Verification suite failed: {:?}", report.checks);
    assert_eq!(report.exhaustive_queries_tested, 480);
    assert!(
        report.checks.iter().any(|c| c.name == "exhaustive_small_routing_direct_vs_bruteforce")
    );
}

#[test]
fn body_and_station_ids_must_be_distinct_after_edits() {
    let mut base =
        crate::orbit::fixtures::two_station_scenario(1.0, 80000, true, 30, vec![], vec![]);
    let station = crate::orbit::fixtures::surface_station("origin", "relay", 0.0, 0);
    base.edits.push(ScenarioEdit {
        id: "add".into(),
        recorded_at_iso: String::new(),
        note: None,
        action: EditAction::AddStation { station: station.clone() },
    });
    assert!(base.apply_edits_validated().unwrap_err().contains("already used by a body"));
    base.edits.clear();
    base.stations.push(station);
    assert!(base.validate().unwrap_err().contains("already used by a body"));
}

#[test]
fn reproducible_edit_replay_injects_outage() {
    let mut base: Scenario =
        serde_json::from_str(include_str!("../../../scenarios/orbit_earth_mars.json")).unwrap();
    base.outages.clear();
    base.edits = vec![ScenarioEdit {
        id: "e1".to_string(),
        recorded_at_iso: "2026-01-01T00:00:00Z".to_string(),
        note: Some("test outage".to_string()),
        action: EditAction::InjectOutage {
            outage: OutageSpec {
                id: "o1".to_string(),
                link_id: base.links[0].id.clone(),
                start_s: 100.0,
                end_s: 200.0,
                reason: "solar_storm".to_string(),
            },
        },
    }];
    let applied = base.apply_edits_validated().unwrap();
    assert_eq!(applied.outages.len(), 1);
    assert_eq!(applied.outages[0].reason, "solar_storm");
}

#[test]
fn cli_argument_validation_and_help_do_not_panic() {
    let s = cli_args;
    assert!(parse_args(&s(&["orbit", "--help"])).unwrap().is_none());
    assert!(parse_args(&s(&["orbit"])).is_err());
    assert!(parse_args(&s(&["orbit", "bogus"])).is_err());
    assert!(parse_args(&s(&["orbit", "simulate"])).is_err());
    assert!(parse_args(&s(&["orbit", "simulate", "--bogus"])).is_err());
    assert!(parse_args(&s(&["orbit", "simulate", "--scenario"])).is_err());
    assert!(parse_args(&s(&["orbit", "simulate", "-s", "-", "-p", "bad"])).is_err());
    assert!(parse_args(&s(&["orbit", "ephemeris", "-s", "-", "-t", "1,bad"])).is_err());
    assert!(parse_args(&s(&["orbit", "verify", "--bogus"])).is_err());
    let parsed = parse_args(&s(&[
        "orbit",
        "simulate",
        "-s",
        "scenario.json",
        "--policy",
        "cache_cgr",
        "--out",
        "out.json",
    ]))
    .unwrap()
    .unwrap();
    assert!(matches!(
        parsed,
        OrbitCommand::Simulate {
            scenario,
            policy: Some(_),
            out: Some(_),
        } if scenario == "scenario.json"
    ));
    let parsed =
        parse_args(&s(&["orbit", "ephemeris", "-s", "s.json", "-t", "0, 10.5"])).unwrap().unwrap();
    assert!(matches!(
        parsed,
        OrbitCommand::Ephemeris { scenario, times, out: None }
            if scenario == "s.json" && times == vec![0.0, 10.5]
    ));
    assert!(matches!(
        parse_args(&s(&["orbit", "verify"])).unwrap().unwrap(),
        OrbitCommand::Verify { out: None }
    ));
}
