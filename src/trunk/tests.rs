use super::*;
use crate::arrival_us;
use crate::sim_common::test_support::cli_args;
use crate::sim_common::{MAX_ARRIVAL_BYTES, TaskClass, US_PER_SEC, wire_arrival_us};
use crate::trunk::channel::{Net, NetBudget, SendRequest};

fn scenario_root() -> Value {
    serde_json::from_str(include_str!("../../scenarios/trunk.json")).unwrap()
}

#[test]
fn histogram_preserves_local_point_mass_and_observed_remote_bounds() {
    use super::cache::{LatencyHist, RegionStats};
    for local in [0, 25_000, 32_000] {
        let mut stats = RegionStats { hist: LatencyHist::new(local), ..Default::default() };
        stats.record_local(TaskClass::Service, 60, local);
        stats.record_remote(TaskClass::Read, 40, 20_000, 40_000);
        assert_eq!(stats.hist.quantile_us(0.5, 100), Some(local));
        assert_eq!(stats.hist.quantile_us(1.0, 100), Some(40_000));
        assert_eq!(stats.hist.quantile_us(0.95, 110), None);
    }
    let mut stats = RegionStats { hist: LatencyHist::new(25_000), ..Default::default() };
    stats.record_remote(TaskClass::Read, 2, 25_001, 49_999);
    assert_eq!(stats.hist.quantile_us(0.5, 2), Some(25_001));
    assert_eq!(stats.hist.quantile_us(0.95, 2), Some(49_999));
}

#[test]
fn wire_arrival_matches_lib_and_chunks_exact() {
    // Exact match to nearnet::arrival_us for normal sizes
    for (now, bytes, bps, light) in [
        (0, 125, 1000, 100),
        (5_000, 541_768, 512_000, 360 * US_PER_SEC),
        (123_456, 100_000_000, 240_000_000_000, 360 * US_PER_SEC),
    ] {
        assert_eq!(
            wire_arrival_us(now, bytes, bps, light, true).unwrap(),
            arrival_us(now, bytes, bps, light, true)
        );
    }
    assert_eq!(wire_arrival_us(0, 100, 0, 10, true), Ok(None));
    assert_eq!(wire_arrival_us(0, 100, 1000, 10, false), Ok(None));

    // Huge cohort (> MAX_ARRIVAL_BYTES ~ 2.3 TB) bit-exact with u128 ceiling
    let huge_bytes = MAX_ARRIVAL_BYTES * 3 + 123_457;
    let bps = 240_000_000_000u64;
    let now = 1_000_000u64;
    let light = 360 * US_PER_SEC;
    let expected = now + ((huge_bytes as u128 * 8_000_000).div_ceil(bps as u128) as u64) + light;
    assert_eq!(wire_arrival_us(now, huge_bytes, bps, light, true), Ok(Some(expected)));
}

#[test]
fn channel_fifo_drain_outage_and_caps() {
    let root = scenario_root();
    let mut c = load_case(&root, "overlap_64").unwrap();
    c.loss_ppm = 0;
    c.training_s = 0;
    c.blackout = [2, 5];
    let mut net = Net::new(
        NetBudget {
            up_bps: 8320,
            down_bps: 8320,
            queue_bytes: 10_000,
            energy_j: 100.0,
            max_energy_bytes: 10_000_000,
        },
        2,
    );
    // 1000 payload + 40 header = 1040 bytes @ 8320 bps = exactly 1.0 s per message.
    let request = |seconds, count, durable, region, key| SendRequest {
        now: seconds * US_PER_SEC,
        dir: 0,
        count,
        payload: 1000,
        durable,
        bg: false,
        region,
        light_us: 360 * US_PER_SEC,
        key,
    };
    let r1 = net.send_cohort(&c, &request(0, 2, false, 0, 1)).unwrap();
    assert_eq!(r1.survivors, 2);
    assert_eq!(r1.first_arr, 361 * US_PER_SEC);
    assert_eq!(r1.last_arr, 362 * US_PER_SEC);
    assert_eq!(net.links[0].queued, 2080);

    // At t = 1s, 1 of 2 messages in the cohort has drained!
    net.links[0].drain(US_PER_SEC);
    assert_eq!(net.links[0].queued, 1040);

    // At t = 2s (inside outage [2, 5)), non-durable drops, durable defers to t = 5s!
    let r2 = net.send_cohort(&c, &request(2, 3, false, 0, 2)).unwrap();
    assert_eq!(r2.survivors, 0);
    assert_eq!(r2.dropped_outage, 3);

    let r3 = net.send_cohort(&c, &request(2, 2, true, 0, 3)).unwrap();
    assert_eq!(r3.survivors, 2);
    assert_eq!(r3.first_arr, 366 * US_PER_SEC);
    assert_eq!(r3.last_arr, 367 * US_PER_SEC);

    // Non-durable arrival during outage MUST still drop even after durable pushed free > b!
    let r3b = net.send_cohort(&c, &request(3, 4, false, 0, 31)).unwrap();
    assert_eq!(r3b.survivors, 0);
    assert_eq!(r3b.dropped_outage, 4);

    // Queue cap partial admission: remaining queue is 10_000 - 2080 = 7920 => 7 msgs fit.
    let r4 = net.send_cohort(&c, &request(2, 10, true, 1, 4)).unwrap();
    assert_eq!(r4.survivors, 7);
    assert_eq!(r4.dropped_queue, 3);
}

#[test]
fn determinism_and_conservation_across_engines() {
    let root = scenario_root();
    let c = load_case(&root, "overlap_256").unwrap();
    for engine in [Engine::Detailed, Engine::Cohort] {
        let mut a = Sim::new(c.clone(), 101, "near", TrunkMode::SharedFifo, engine).unwrap();
        let mut b = Sim::new(c.clone(), 101, "near", TrunkMode::SharedFifo, engine).unwrap();
        a.run().unwrap();
        b.run().unwrap();
        let ja = a.summarize("overlap_256", "near").unwrap();
        let jb = b.summarize("overlap_256", "near").unwrap();
        assert_eq!(ja.to_string(), jb.to_string());
        assert_eq!(ja["conservation"]["all_ok"], Value::Bool(true));
    }
}

#[test]
fn direct_public_freshness_starts_on_the_response_leg() {
    let mut c = load_case(&scenario_root(), "overlap_256").unwrap();
    c.light_s = 360;
    c.patience_s = 3600;
    c.loss_ppm = 0;
    c.up_bps = 1_000_000_000;
    c.down_bps = 1_000_000_000;
    c.queue_bytes = 1_000_000_000;
    c.energy_j = 1_000_000.0;
    // Concentrate starts so both public classes occur in each region.
    c.slot_s = c.horizon_s;
    for engine in [Engine::Detailed, Engine::Cohort] {
        for ttl in [600, 300] {
            c.ttl_s = ttl;
            let mut sim =
                Sim::new(c.clone(), 101, "direct", TrunkMode::SharedFifo, engine).unwrap();
            sim.run().unwrap();
            for stats in &sim.stats {
                assert_eq!(stats.dropped_energy + stats.dropped_queue, 0);
                for class in [TaskClass::Read, TaskClass::Search] {
                    let i = class.index();
                    assert!(stats.class_started[i] > 0);
                    assert_eq!(stats.class_local[i], 0);
                    let expected = if ttl == 600 { stats.class_started[i] } else { 0 };
                    assert_eq!(
                        stats.class_completed[i], expected,
                        "{engine:?} {class:?} TTL {ttl}"
                    );
                }
                assert_eq!(stats.timed_out, if ttl == 300 { stats.public_eligible } else { 0 });
            }
        }
    }
}

#[test]
fn overlap_cohort_matches_detailed_within_bound() {
    let root = scenario_root();
    for case_name in ["overlap_256", "overlap_asymmetric_512", "overlap_outage_512"] {
        let c = load_case(&root, case_name).unwrap();
        for policy in ["direct", "near"] {
            for mode in [TrunkMode::SharedFifo, TrunkMode::MatchedIndependent] {
                let mut det = Sim::new(c.clone(), 101, policy, mode, Engine::Detailed).unwrap();
                let mut coh = Sim::new(c.clone(), 101, policy, mode, Engine::Cohort).unwrap();
                det.run().unwrap();
                coh.run().unwrap();
                let jd = det.summarize(case_name, policy).unwrap();
                let jc = coh.summarize(case_name, policy).unwrap();
                assert_eq!(
                    jd["totals"]["tasks_started"], jc["totals"]["tasks_started"],
                    "exact task start parity required"
                );
                let comp_err_pp = (jc["totals"]["completion_frac"].as_f64().unwrap()
                    - jd["totals"]["completion_frac"].as_f64().unwrap())
                .abs()
                    * 100.0;
                assert!(
                    comp_err_pp < 5.0,
                    "{case_name}/{policy}/{} completion err {comp_err_pp:.2} pp >= 5 pp",
                    mode.as_str()
                );
            }
        }
    }
}

#[test]
fn two_billion_users_memory_bounded_and_conserved() {
    let root = scenario_root();
    for case_name in [
        "scale_2b_balanced",
        "scale_2b_asymmetric_burst",
        "scale_2b_staggered",
        "scale_2b_tri_region",
    ] {
        let c = load_case(&root, case_name).unwrap();
        let mut sim = Sim::new(c, 101, "near", TrunkMode::SharedFifo, Engine::Cohort).unwrap();
        sim.run().unwrap();
        let j = sim.summarize(case_name, "near").unwrap();
        assert_eq!(j["represented_users"], 2_000_000_000u64);
        assert_eq!(j["conservation"]["all_ok"], Value::Bool(true));
        assert!(j["memory_bounds"]["max_event_queue_len"].as_u64().unwrap() < 20_000);
        assert!(j["memory_bounds"]["max_pending_segments"].as_u64().unwrap() < 20_000);
    }
}

#[test]
fn shared_fifo_vs_matched_independent_regimes() {
    let root = scenario_root();
    // 1. Asymmetric burst under direct: shared_fifo hurts quiet Station compared to matched_independent.
    let c_asym = load_case(&root, "scale_2b_asymmetric_burst").unwrap();
    let mut sh =
        Sim::new(c_asym.clone(), 101, "direct", TrunkMode::SharedFifo, Engine::Cohort).unwrap();
    let mut ind =
        Sim::new(c_asym, 101, "direct", TrunkMode::MatchedIndependent, Engine::Cohort).unwrap();
    sh.run().unwrap();
    ind.run().unwrap();
    let j_sh = sh.summarize("scale_2b_asymmetric_burst", "direct").unwrap();
    let j_ind = ind.summarize("scale_2b_asymmetric_burst", "direct").unwrap();
    let station_sh = j_sh["regions"][1]["completion_frac"].as_f64().unwrap();
    let station_ind = j_ind["regions"][1]["completion_frac"].as_f64().unwrap();
    assert!(
        station_sh < station_ind - 0.05,
        "expected shared_fifo cross-region interference on Station: sh={station_sh:.3} vs ind={station_ind:.3}"
    );

    // 2. Staggered bursts under direct: shared_fifo beats matched_independent via multiplexing.
    let c_stag = load_case(&root, "scale_2b_staggered").unwrap();
    let mut sh2 =
        Sim::new(c_stag.clone(), 101, "direct", TrunkMode::SharedFifo, Engine::Cohort).unwrap();
    let mut ind2 =
        Sim::new(c_stag, 101, "direct", TrunkMode::MatchedIndependent, Engine::Cohort).unwrap();
    sh2.run().unwrap();
    ind2.run().unwrap();
    let j_sh2 = sh2.summarize("scale_2b_staggered", "direct").unwrap();
    let j_ind2 = ind2.summarize("scale_2b_staggered", "direct").unwrap();
    let tot_sh2 = j_sh2["totals"]["completion_frac"].as_f64().unwrap();
    let tot_ind2 = j_ind2["totals"]["completion_frac"].as_f64().unwrap();
    assert!(
        tot_sh2 > tot_ind2 + 0.05,
        "expected shared_fifo statistical multiplexing gain: sh={tot_sh2:.3} vs ind={tot_ind2:.3}"
    );
}

#[test]
fn cli_argument_validation_and_help_do_not_panic() {
    let s = cli_args;
    assert!(parse_args(&s(&["trunk"])).is_err());
    assert!(parse_args(&s(&["trunk", "--help"])).unwrap().is_none());
    assert!(parse_args(&s(&["trunk", "--seeds", "1"])).is_err());
    assert!(parse_args(&s(&["trunk", "x.json", "--bogus"])).is_err());
    assert!(parse_args(&s(&["trunk", "x.json", "--seeds"])).is_err());
    assert!(parse_args(&s(&["trunk", "x.json", "--seeds", "abc"])).is_err());
    assert!(parse_args(&s(&["trunk", "x.json", "--seeds", "0"])).is_err());
    assert!(parse_args(&s(&["trunk", "x.json", "--case", ""])).is_err());
    let parsed =
        parse_args(&s(&["trunk", "x.json", "--seeds", "2", "--case", "c"])).unwrap().unwrap();
    assert_eq!(parsed.scenario, "x.json");
    assert_eq!(parsed.seed_limit, Some(2));
    assert_eq!(parsed.only_case.as_deref(), Some("c"));
    assert!(TrunkMode::parse("bogus").is_err());

    // Unknown case and zero seeds in scenario must return actionable errors.
    let dir = crate::test_util::TestDir::new("trunk-cli");
    let path = dir.join("trunk.json");
    let root = scenario_root();
    fs::write(&path, root.to_string()).unwrap();
    let err = run(&TrunkArgs {
        scenario: path.to_str().unwrap().into(),
        seed_limit: Some(1),
        only_case: Some("does_not_exist".into()),
    })
    .unwrap_err();
    assert!(err.contains("unknown case"), "unexpected error: {err}");

    let mut no_seeds = root.clone();
    no_seeds["seeds"] = serde_json::json!([]);
    fs::write(&path, no_seeds.to_string()).unwrap();
    let err = run(&TrunkArgs {
        scenario: path.to_str().unwrap().into(),
        seed_limit: None,
        only_case: None,
    })
    .unwrap_err();
    assert!(err.contains("no seeds"), "unexpected error: {err}");
}

#[test]
fn blackout_boundary_defers_zero_byte_remainders_and_cuts_fractional_overlap() {
    let root = scenario_root();
    let mut c = load_case(&root, "overlap_64").unwrap();
    c.loss_ppm = 0;
    c.training_s = 0;
    c.blackout = [2, 5];
    let make_net = || {
        Net::new(
            NetBudget {
                up_bps: 8320,
                down_bps: 8320,
                queue_bytes: 100_000,
                energy_j: 100.0,
                max_energy_bytes: 10_000_000,
            },
            2,
        )
    };
    let make_req = |now_us, count, durable, key| SendRequest {
        now: now_us,
        dir: 0,
        count,
        payload: 1000, // +40 header = 1040 bytes @ 8320 bps = 1.0 s/msg
        durable,
        bg: false,
        region: 0,
        light_us: 360 * US_PER_SEC,
        key,
    };

    // 1. Exact boundary: 3 durable msgs at t=0, blackout [2,5) -> 2 finish at t=2s, 3rd defers to t=5s.
    let mut net = make_net();
    let r = net.send_cohort(&c, &make_req(0, 3, true, 1)).unwrap();
    assert_eq!(r.survivors, 2);
    assert_eq!(r.first_arr, 361 * US_PER_SEC);
    assert_eq!(r.last_arr, 362 * US_PER_SEC);
    assert_eq!(r.dropped_outage, 0);
    assert_eq!(r.deferred_survivors, 1);
    assert_eq!(r.deferred_first_arr, 366 * US_PER_SEC);
    assert_eq!(r.deferred_last_arr, 366 * US_PER_SEC);
    assert_eq!(r.bytes_charged, 3 * 1040);

    // 2. Exact boundary, non-durable: 2 finish at t=2s, 3rd dropped (no partial bytes charged).
    let mut net = make_net();
    let r = net.send_cohort(&c, &make_req(0, 3, false, 2)).unwrap();
    assert_eq!(r.survivors, 2);
    assert_eq!(r.deferred_survivors, 0);
    assert_eq!(r.dropped_outage, 1);
    assert_eq!(r.bytes_charged, 2 * 1040);

    // 3. Start 1 us before blackout at 8320 bps: byte calculation rounds down to 0 ->
    //    no message is cut, entire durable cohort defers to t=5s.
    let mut net = make_net();
    let r = net.send_cohort(&c, &make_req(2 * US_PER_SEC - 1, 2, true, 3)).unwrap();
    assert_eq!(r.survivors, 0);
    assert_eq!(r.dropped_outage, 0);
    assert_eq!(r.deferred_survivors, 2);
    assert_eq!(r.deferred_first_arr, 366 * US_PER_SEC);
    assert_eq!(r.deferred_last_arr, 367 * US_PER_SEC);
    assert_eq!(r.bytes_charged, 2 * 1040);

    // 3b. Same 1 us before blackout for non-durable -> both dropped, 0 bytes charged.
    let mut net = make_net();
    let r = net.send_cohort(&c, &make_req(2 * US_PER_SEC - 1, 2, false, 4)).unwrap();
    assert_eq!(r.survivors, 0);
    assert_eq!(r.deferred_survivors, 0);
    assert_eq!(r.dropped_outage, 2);
    assert_eq!(r.bytes_charged, 0);

    // 4. Fractional overlap: start at t=0.5s with 3 durable msgs ->
    //    1 finishes at 1.5s, 2nd puts 520 bytes on wire and is cut/dropped (not retried), 3rd defers to t=5s.
    let mut net = make_net();
    let r = net.send_cohort(&c, &make_req(500_000, 3, true, 5)).unwrap();
    assert_eq!(r.survivors, 1);
    assert_eq!(r.dropped_outage, 1);
    assert_eq!(r.deferred_survivors, 1);
    assert_eq!(r.deferred_first_arr, 366 * US_PER_SEC);
    assert_eq!(r.bytes_charged, 1040 + 520 + 1040);

    // 4b. Fractional overlap, non-durable -> 1 finishes, 1 cut (520B), 1 dropped unsent.
    let mut net = make_net();
    let r = net.send_cohort(&c, &make_req(500_000, 3, false, 6)).unwrap();
    assert_eq!(r.survivors, 1);
    assert_eq!(r.deferred_survivors, 0);
    assert_eq!(r.dropped_outage, 2);
    assert_eq!(r.bytes_charged, 1040 + 520);
}

#[test]
fn trunk_tracks_dependent_update_attempts_receipts_installs_and_rejections() {
    use crate::trunk::cache::CopyEntry;
    use crate::trunk::cohort::Event;

    let root = scenario_root();
    let mut c = load_case(&root, "overlap_64").unwrap();
    c.loss_ppm = 0;
    c.training_s = 0;
    c.ttl_s = 600;
    c.version_s = 3600;
    c.light_s = 360;
    let mut sim = Sim::new(c, 101, "near", TrunkMode::SharedFifo, Engine::Cohort).unwrap();
    sim.events.clear();
    let stored = 65_536 + 1024;
    // Retained expired entry for object 0 (born=100s, expires=700s).
    sim.caches[0].insert(
        0,
        CopyEntry {
            born: 100 * US_PER_SEC,
            received: 460 * US_PER_SEC,
            version: 0,
            charge: 999,
            last: 460 * US_PER_SEC,
            stored,
        },
        sim.c.cache_bytes,
        &mut sim.stats[0].storage_peak_bytes,
    );
    // Object 0: valid dependent update on expired retained base -> installs, does not inherit expired charge.
    sim.push(800 * US_PER_SEC, Event::Pull { region: 0, id: 0, payload: 256, stored, base: 1 });
    // Object 1: evicted/absent base -> rejected.
    sim.push(801 * US_PER_SEC, Event::Pull { region: 0, id: 1, payload: 256, stored, base: 1 });
    sim.run().unwrap();
    assert_eq!(sim.nets[0].updates_attempted, 2);
    assert_eq!(sim.nets[0].updates_received, 2);
    assert_eq!(sim.nets[0].updates_installed, 1);
    assert_eq!(sim.nets[0].updates_rejected, 1);
    assert_eq!(sim.nets[0].updates, 1);
    assert_eq!(sim.caches[0].items[&0].born, 800 * US_PER_SEC);
    assert!(sim.caches[0].items[&0].charge < 999, "expired base charge must not be inherited");
}

#[test]
fn rollover_full_copy_installs_after_old_entry_expires() {
    use crate::trunk::cache::CopyEntry;
    use crate::trunk::cohort::Event;

    let root = scenario_root();
    let mut c = load_case(&root, "overlap_64").unwrap();
    c.loss_ppm = 0;
    c.training_s = 0;
    c.ttl_s = 1000;
    c.version_s = 500;
    c.light_s = 300;
    let mut sim = Sim::new(c, 101, "near", TrunkMode::SharedFifo, Engine::Cohort).unwrap();
    sim.events.clear();
    let stored = 65_536 + 1024;
    sim.caches[0].insert(
        0,
        CopyEntry { born: 0, received: 1, version: 0, charge: 0, last: 1, stored },
        sim.c.cache_bytes,
        &mut sim.stats[0].storage_peak_bytes,
    );
    sim.push(800 * US_PER_SEC, Event::Pull { region: 0, id: 0, payload: 256, stored, base: 1 });
    sim.run().unwrap();
    let entry = sim.caches[0]
        .items
        .get(&0)
        .expect("full fallback copy must install after old entry expires");
    assert_eq!(entry.version, 1);
    assert_eq!(entry.born, 800 * US_PER_SEC);
    assert_eq!(sim.nets[0].updates, 0);
}

#[test]
fn local_services_and_mirror_hits_time_out_only_after_patience() {
    let mut c = load_case(&scenario_root(), "overlap_64").unwrap();
    c.patience_s = 1;
    for engine in [Engine::Detailed, Engine::Cohort] {
        for ms in [1000, 1001] {
            c.local_ms = ms;
            let mut sim = Sim::new(c.clone(), 101, "near", TrunkMode::SharedFifo, engine).unwrap();
            sim.caches[0].insert(
                0,
                crate::trunk::cache::CopyEntry {
                    born: 0,
                    received: 0,
                    version: 0,
                    charge: 100,
                    last: 0,
                    stored: 100,
                },
                c.cache_bytes,
                &mut sim.stats[0].storage_peak_bytes,
            );
            sim.events.clear();
            sim.obj_weights.fill(0.0);
            sim.obj_weights[0] = 1.0;
            let ctx = crate::trunk::engine::SubslotContext {
                now: 0,
                slot: 0,
                sub: 0,
                sub_us: 1000,
                mid_t: 500,
            };
            let counts = [2, 2, 0, 0, 0, 2];
            match engine {
                Engine::Detailed => sim.expand_detailed(ctx, 0, &counts).unwrap(),
                Engine::Cohort => sim.expand_cohort(ctx, 0, 0, &counts).unwrap(),
            }
            sim.run().unwrap();
            let completed = if ms == 1000 { 6 } else { 0 };
            assert_eq!(sim.stats[0].completed_local, completed);
            assert_eq!(sim.stats[0].timed_out, 6 - completed);
            assert_eq!(sim.nets[0].used_background_bytes, if ms == 1000 { 100 } else { 0 });
        }
    }
}

#[test]
fn dependent_fills_inherit_only_outstanding_background_bytes() {
    use crate::trunk::cohort::Event;
    let c = load_case(&scenario_root(), "overlap_64").unwrap();
    let mut sim = Sim::new(c, 1, "near", TrunkMode::SharedFifo, Engine::Cohort).unwrap();
    sim.events.clear();
    for (born, charge, base, expected) in [(1, 100, 0, 100), (2, 10, 1, 110), (3, 80, 0, 80)] {
        sim.push(born, Event::Fill { region: 0, id: 0, born, charge, stored: 1024, base });
        sim.run().unwrap();
        assert_eq!(sim.caches[0].items[&0].charge, expected);
    }
}

#[test]
fn half_open_refresh_window_stops_scheduling_at_horizon_boundary() {
    let root = scenario_root();
    let c = load_case(&root, "scale_2b_balanced").unwrap();
    let mut sim = Sim::new(c, 101, "near", TrunkMode::SharedFifo, Engine::Cohort).unwrap();
    sim.run().unwrap();
    let j = sim.summarize("scale_2b_balanced", "near").unwrap();
    assert_eq!(j["conservation"]["all_ok"], Value::Bool(true));
    // The configured one-hour refresh interval divides the three-hour run
    // (one hour of training, two of demand). A refresh at the boundary
    // would consume bandwidth with no remaining starts to use its fills.
    let bg = j["resources"]["background_bytes"].as_u64().unwrap();
    let used_bg = j["resources"]["used_background_bytes"].as_u64().unwrap();
    assert_eq!(bg, used_bg, "no post-horizon wasted refresh bytes expected");
    assert!(bg > 0);
}

#[test]
fn matched_independent_rejects_zero_bps_partition() {
    let mut c = load_case(&scenario_root(), "overlap_64").unwrap();
    c.up_bps = 1;
    let err = Sim::new(c, 101, "direct", TrunkMode::MatchedIndependent, Engine::Cohort)
        .err()
        .expect("1 bps across two regions must fail matched_independent partitioning");
    assert!(err.contains("0 bps"), "unexpected error: {err}");
}

#[test]
fn cohort_pre_midpoint_fill_uses_subslot_start_cache_and_finer_subslots_track_detailed() {
    use crate::trunk::cohort::Event;

    // 1. A fill arriving strictly between subslot start (t=0) and midpoint (t=2.5s) is
    //    visible to later arrivals in `detailed`, whereas `cohort` evaluates cache state
    //    at subslot start (t=0) while stamping cohort starts at midpoint (t=2.5s).
    let mut c = load_case(&scenario_root(), "overlap_64").unwrap();
    c.training_s = 0;
    c.horizon_s = 5;
    c.slot_s = 5;
    c.subslots = 1; // single 5s subslot: start=0, mid_t=2.5s
    c.loss_ppm = 0;
    let mut local_hits = [0u64; 2];
    for (idx, engine) in [Engine::Detailed, Engine::Cohort].into_iter().enumerate() {
        let mut sim = Sim::new(c.clone(), 101, "near", TrunkMode::SharedFifo, engine).unwrap();
        sim.events.clear();
        sim.obj_weights.fill(0.0);
        sim.obj_weights[0] = 1.0;
        sim.push(0, Event::Subslot { slot: 0, sub: 0 });
        // Fill object 0 just before subslot midpoint (2.0s < 2.5s).
        sim.push(
            2 * US_PER_SEC,
            Event::Fill {
                region: 0,
                id: 0,
                born: 2 * US_PER_SEC,
                charge: 100,
                stored: 1024,
                base: 0,
            },
        );
        sim.run().unwrap();
        local_hits[idx] = sim.stats[0].class_local[TaskClass::Read.index()];
    }
    assert!(local_hits[0] > 0, "detailed sees pre-midpoint fill for later reads in the subslot");
    assert_eq!(local_hits[1], 0, "cohort evaluates cache at subslot start before the 2.0s fill");

    // 2. Compare finer subslot grouping (subslots=10 -> 1s) vs default (subslots=2 -> 5s)
    //    against the per-task detailed engine on overlap_256.
    let base = load_case(&scenario_root(), "overlap_256").unwrap();
    for subslots in [2usize, 10usize] {
        let mut fine = base.clone();
        fine.subslots = subslots;
        let mut det =
            Sim::new(fine.clone(), 101, "direct", TrunkMode::SharedFifo, Engine::Detailed).unwrap();
        det.run().unwrap();
        let det_comp = det.summarize("overlap_256", "direct").unwrap()["totals"]["completion_frac"]
            .as_f64()
            .unwrap();
        let mut coh = Sim::new(fine, 101, "direct", TrunkMode::SharedFifo, Engine::Cohort).unwrap();
        coh.run().unwrap();
        let summary = coh.summarize("overlap_256", "direct").unwrap();
        assert_eq!(summary["conservation"]["all_ok"], Value::Bool(true));
        let coh_comp = summary["totals"]["completion_frac"].as_f64().unwrap();
        assert!(
            (coh_comp - det_comp).abs() * 100.0 < 5.0,
            "subslots={subslots} diverged from detailed: coh={coh_comp:.4} vs det={det_comp:.4}"
        );
    }
}
