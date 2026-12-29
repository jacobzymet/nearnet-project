use super::*;
use crate::sim_common::test_support::cli_args;
use crate::sim_common::{US_PER_SEC, mix_u64 as mix};
use crate::study::model::{Net, SendOptions, StudyMode};

fn scenario() -> Config {
    config(&serde_json::from_str(include_str!("../../scenarios/study.json")).unwrap(), "nominal")
        .unwrap()
}

#[test]
fn checkpoint_roundtrip_resumes_deterministically() {
    let c = scenario();
    let mut a = State::init(&c, 1, 0).unwrap();
    a.run(&c, 1, StudyMode::Near, false, 30000 * US_PER_SEC);
    let mut b: State = ciborium::from_reader({
        let mut bytes = vec![];
        ciborium::into_writer(&a, &mut bytes).unwrap();
        std::io::Cursor::new(bytes)
    })
    .unwrap();
    for s in [&mut a, &mut b] {
        s.run(&c, 1, StudyMode::Near, false, u64::MAX)
    }
    assert_eq!(serde_json::to_string(&a.tasks).unwrap(), serde_json::to_string(&b.tasks).unwrap());
}

fn outage_case() -> Config {
    let mut c = scenario();
    c.loss_ppm = 0;
    c.training_s = 0;
    c.blackout = [2, 5];
    c.up_bps = 8320;
    c
}

fn send_packet(net: &mut Net, c: &Config, seconds: u64, durable: bool) -> Option<u64> {
    net.send(
        c,
        seconds * US_PER_SEC,
        0,
        1000,
        SendOptions { durable, background: false, key: 1, packet_fidelity: true },
    )
}

#[test]
fn net_send_handles_fifo_outage_queue_and_loss_controls() {
    let mut c = outage_case();
    let mut n = Net::default();
    for i in 1..=2 {
        assert_eq!(send_packet(&mut n, &c, 0, false), Some((360 + i) * US_PER_SEC));
    }
    assert_eq!(send_packet(&mut n, &c, 2, false), None);
    assert_eq!(send_packet(&mut n, &c, 2, true), Some(366 * US_PER_SEC));
    c.queue_bytes = 10;
    assert_eq!(send_packet(&mut n, &c, 2, true), None);
    assert_eq!(n.metrics.total_bytes, 3120);
}

#[test]
fn non_durable_send_during_outage_drops_after_a_durable_send_advances_the_link() {
    let c = outage_case();
    let mut n = Net::default();
    assert_eq!(send_packet(&mut n, &c, 2, true), Some(366 * US_PER_SEC));
    assert_eq!(send_packet(&mut n, &c, 3, false), None);
    assert_eq!(n.metrics.drops, 1);
    assert_eq!(n.metrics.total_bytes, 1040);
}

#[test]
fn generated_cache_sizes_preserve_invariants_and_causality() {
    let mut c = scenario();
    c.tasks = 120;
    for seed in 1..100 {
        c.cache_bytes = mix(seed) % 1_000_000;
        let mut a = State::init(&c, seed, 1).unwrap();
        a.run(&c, seed, StudyMode::Near, true, u64::MAX);
        assert_eq!(a.cache.used, a.cache.items.values().map(|x| x.stored).sum::<u64>());
        assert!(a.cache.used <= c.cache_bytes);
        assert!(
            a.tasks
                .iter()
                .all(|t| t.local || t.wait.is_none_or(|v| v >= 6 * c.light_s * US_PER_SEC))
        );
    }
}

#[test]
fn cli_argument_validation_and_help_do_not_panic() {
    let s = cli_args;
    assert!(parse_args(&s(&["study"])).is_err());
    assert!(parse_args(&s(&["study", "scenario.json"])).is_err());
    assert!(parse_args(&s(&["study", "--help"])).unwrap().is_none());
    assert!(parse_args(&s(&["study", "scenario.json", "bad"])).is_err());
    assert!(parse_args(&s(&["study", "scenario.json", "flow", "x"])).is_err());
    assert!(parse_args(&s(&["study", "scenario.json", "flow", "0"])).is_err());
    assert!(parse_args(&s(&["study", "a", "flow", "2", "dir", "extra"])).is_err());
    let parsed = parse_args(&s(&["study", "scenario.json", "flow"])).unwrap().unwrap();
    assert_eq!(parsed.scenario, "scenario.json");
    assert_eq!(parsed.fidelity, "flow");
    assert_eq!(parsed.limit, 10);
    assert!(parsed.checkpoint_dir.is_none());
    let parsed = parse_args(&s(&["study", "a.json", "packet", "3", "/tmp/x"])).unwrap().unwrap();
    assert_eq!(parsed.limit, 3);
    assert_eq!(parsed.checkpoint_dir.as_deref(), Some("/tmp/x"));
}

#[test]
fn run_rejects_empty_scenario_selections() {
    let dir = crate::test_util::TestDir::new("study-empty");
    let path = dir.join("empty.json");
    let base: Value = serde_json::from_str(include_str!("../../scenarios/study.json")).unwrap();
    for (field, empty_val, expected_err) in [
        ("cases", json!({}), "no cases"),
        ("seeds", json!([]), "no seeds"),
        ("regions", json!([]), "no regions"),
        ("policies", json!([]), "no policies"),
    ] {
        let mut mutated = base.clone();
        mutated[field] = empty_val;
        fs::write(&path, mutated.to_string()).unwrap();
        let args = StudyArgs {
            scenario: path.to_str().unwrap().into(),
            fidelity: "flow".into(),
            limit: 1,
            checkpoint_dir: None,
        };
        let err = run(&args).unwrap_err();
        assert!(err.contains(expected_err), "{field}: unexpected error {err}");
    }
}

#[test]
fn retained_base_reconstructs_fresh_reply_never_serves_stale_and_tracks_counters() {
    use crate::sim_common::cache::{FillReject, refresh_request};
    use crate::study::model::{CopyEntry, Event};

    let mut c = scenario();
    c.loss_ppm = 0;
    c.training_s = 0;
    c.ttl_s = 600;
    c.version_s = 3600;
    c.light_s = 360;
    c.local_ms = 10;
    let ttl = c.ttl_s * US_PER_SEC;
    let version = c.version_s * US_PER_SEC;
    let stored = 65_536 + 1024;

    // 1. Retained expired entry can still request and reconstruct a fresh dependent reply,
    //    never gets served while stale, and does not carry over expired unused charge.
    let expired_base = CopyEntry {
        born: 100 * US_PER_SEC,
        received: 460 * US_PER_SEC,
        version: 0,
        charge: 50_000,
        last: 460 * US_PER_SEC,
        stored,
    };
    let now = 800 * US_PER_SEC; // age 700s >= ttl 600s -> expired for serving
    assert!(!expired_base.is_fresh_at(now, ttl));
    assert!(!expired_base.is_servable(now, 10_000, ttl));
    assert_eq!(
        refresh_request(Some(&expired_base), now, ttl, version, stored, true, true),
        Some((256, 1))
    );
    let rebuilt = CopyEntry::receive(
        Some(&expired_base),
        now,
        500 * US_PER_SEC, // fresh reply: age 300s < 600s
        ttl,
        version,
        stored,
        (464, 1),
    )
    .expect("retained expired matching base must reconstruct fresh reply");
    assert_eq!(rebuilt.charge, 464, "expired base charge must not be inherited");
    assert!(rebuilt.is_servable(now, 10_000, ttl));

    // 2. Rejections: reply expired in transit, evicted base, and version mismatch.
    assert_eq!(
        CopyEntry::receive(
            Some(&expired_base),
            now,
            100 * US_PER_SEC,
            ttl,
            version,
            stored,
            (464, 1)
        )
        .unwrap_err(),
        FillReject::ReplyExpired
    );
    assert_eq!(
        CopyEntry::receive(None, now, 500 * US_PER_SEC, ttl, version, stored, (464, 1))
            .unwrap_err(),
        FillReject::MissingBase
    );
    assert_eq!(
        CopyEntry::receive(
            Some(&expired_base),
            now,
            500 * US_PER_SEC,
            ttl,
            version,
            stored,
            (464, 2)
        )
        .unwrap_err(),
        FillReject::VersionMismatch
    );

    // 3. End-to-end event loop: stale read misses locally, dependent update after expiry installs,
    //    evicted/mismatched dependent updates are counted as rejected separately from installs.
    let mut s = State::init(&c, 1, 0).unwrap();
    s.events.clear();
    s.tasks[0].class = crate::sim_common::TaskClass::Read;
    s.tasks[0].id = 0;
    s.tasks[0].start = 750 * US_PER_SEC;
    s.cache.insert((0, 0), expired_base, c.cache_bytes, &mut s.net.metrics.storage_peak_bytes);
    // Read at t=750s must NOT serve stale copy (expired at 700s).
    s.events.push(std::cmp::Reverse((750 * US_PER_SEC, Event::Start { task_idx: 0 })));
    s.run(&c, 1, StudyMode::Near, false, 750 * US_PER_SEC);
    assert!(!s.tasks[0].local, "stale retained entry must never be served locally");
    assert_eq!(s.net.metrics.violations, 0);

    // Pull for object 0 (matching retained expired base) -> succeeds and installs.
    s.events.push(std::cmp::Reverse((
        800 * US_PER_SEC,
        Event::Pull { id: 0, payload: 256, stored, base_version: 1 },
    )));
    // Pull for object 1 (absent / evicted base) -> received but rejected.
    s.events.push(std::cmp::Reverse((
        801 * US_PER_SEC,
        Event::Pull { id: 1, payload: 256, stored, base_version: 1 },
    )));
    // Pull for object 2 (version mismatch: resident v=0, delta asks base=2) -> received but rejected.
    s.cache.insert(
        (0, 2),
        CopyEntry {
            born: 500 * US_PER_SEC,
            received: 500 * US_PER_SEC,
            version: 0,
            charge: 100,
            last: 500 * US_PER_SEC,
            stored,
        },
        c.cache_bytes,
        &mut s.net.metrics.storage_peak_bytes,
    );
    s.events.push(std::cmp::Reverse((
        802 * US_PER_SEC,
        Event::Pull { id: 2, payload: stored / 4, stored, base_version: 2 },
    )));
    s.run(&c, 1, StudyMode::Near, false, 3_000 * US_PER_SEC);
    assert_eq!(s.net.metrics.updates_attempted, 3);
    assert_eq!(s.net.metrics.updates_received, 3);
    assert_eq!(s.net.metrics.updates_installed, 1);
    assert_eq!(s.net.metrics.updates_rejected, 2);
    assert_eq!(s.net.metrics.updates, 1);
    assert_eq!(s.cache.items[&(0, 0)].born, 800 * US_PER_SEC);
    assert_eq!(s.net.metrics.violations, 0);
}

#[test]
fn rollover_full_copy_installs_even_after_old_entry_expires() {
    use crate::study::model::{CopyEntry, Event, prefetch_fill_charge, pull_response_charge};

    // Dynamic overhead must scale with packet size rather than hardcoding packet=1200.
    assert_eq!(pull_response_charge(256, 1200), 296 + 168);
    assert_eq!(pull_response_charge(256, 100), 376 + 208);
    assert_eq!(prefetch_fill_charge(1000, 1200), 1040 + 552);
    assert_eq!(prefetch_fill_charge(1000, 256), 1160 + 592);

    // High-rate surprise outage partial transmission must not overflow u64.
    let mut high = scenario();
    high.loss_ppm = 0;
    high.training_s = 0;
    high.blackout = [20_000, 21_000];
    high.down_bps = 100_000_000_000;
    high.queue_bytes = u64::MAX / 2;
    high.energy_j = 1e18;
    let mut net = Net::default();
    assert!(
        net.send(
            &high,
            19_999 * US_PER_SEC,
            1,
            20_000_000_000,
            SendOptions { durable: false, background: false, key: 1, packet_fidelity: false },
        )
        .is_none()
    );
    assert!(net.metrics.total_bytes > 0);

    // When a validation pull arrives after a version rollover, the full fallback must
    // install even if the stale local entry has already expired during the RTT.
    let mut c = scenario();
    c.loss_ppm = 0;
    c.training_s = 0;
    c.ttl_s = 1000;
    c.version_s = 500;
    c.light_s = 300;
    let mut s = State::init(&c, 1, 0).unwrap();
    s.events.clear();
    let stored = 65_536 + 1024;
    s.cache.insert(
        (0, 0),
        CopyEntry { born: 0, received: 1, version: 0, charge: 0, last: 1, stored },
        c.cache_bytes,
        &mut s.net.metrics.storage_peak_bytes,
    );
    // Pull arrives at t = 800s (version = 1 != base_version - 1 = 0), reply arrives after t = 1100s (> ttl 1000s).
    s.events.push(std::cmp::Reverse((
        800 * US_PER_SEC,
        Event::Pull { id: 0, payload: 256, stored, base_version: 1 },
    )));
    s.run(&c, 1, StudyMode::Near, false, 2_000 * US_PER_SEC);
    let entry = s
        .cache
        .items
        .get(&(0, 0))
        .expect("full fallback copy must install after old entry expires");
    assert_eq!(entry.version, 1);
    assert_eq!(entry.born, 800 * US_PER_SEC);
    assert_eq!(s.net.metrics.updates, 0);
}

#[test]
fn local_completions_respect_inclusive_deadlines_and_async_budget() {
    let mut c = scenario();
    c.patience_s = 1;
    for ms in [1000, 1001] {
        c.local_ms = ms;
        for mode in [StudyMode::Local, StudyMode::Direct] {
            let mut state = State::init(&c, 101, 0).unwrap();
            state.run(&c, 101, mode, false, u64::MAX);
            let mut checked = 0;
            for t in &state.tasks {
                if mode == StudyMode::Local || t.class.is_service() {
                    let success = ms == 1000 || t.class.is_async();
                    assert_eq!(t.wait, success.then_some(ms * 1000));
                    assert_eq!(t.local, success);
                    checked += 1;
                }
            }
            assert!(checked > 0);
            if mode == StudyMode::Local {
                assert_eq!(
                    state.net.metrics.timeouts,
                    state.tasks.iter().filter(|t| !t.local).count() as u64
                );
            }
        }
    }
}

#[test]
fn checkpoint_rejects_changed_inputs_even_with_the_same_filename() {
    let dir = crate::test_util::TestDir::new("study-inputs");
    let scenario_path = dir.join("input.json");
    let args = StudyArgs {
        scenario: scenario_path.to_str().unwrap().into(),
        fidelity: "flow".into(),
        limit: 1,
        checkpoint_dir: Some(dir.to_str().unwrap().into()),
    };
    let mut root: Value = serde_json::from_str(include_str!("../../scenarios/study.json")).unwrap();
    root["cases"] = json!({"custom":{}});
    root["policies"] = json!(["direct"]);
    root["regions"] = json!(["Mars"]);
    root["tasks"] = json!(10);
    let save = |cfg: &Value| fs::write(&scenario_path, cfg.to_string()).unwrap();
    save(&root);
    run(&args).unwrap();
    run(&args).unwrap();
    for (field, value) in [("tasks", 11), ("patience_s", 1), ("local_ms", 50)] {
        let mut changed = root.clone();
        changed[field] = json!(value);
        save(&changed);
        assert!(run(&args).unwrap_err().contains("checkpoint inputs changed"));
    }
    save(&root);
    run(&args).unwrap();
}

#[test]
fn late_personal_cache_hit_does_not_use_background_credit() {
    let mut c = scenario();
    c.tasks = 1;
    c.patience_s = 1;
    c.local_ms = 1001;
    let mut state = State::init(&c, 101, 0).unwrap();
    let task = &mut state.tasks[0];
    task.class = crate::sim_common::TaskClass::Read;
    let key = (task.user, task.id);
    state.cache.items.insert(
        key,
        model::CopyEntry { born: 0, received: 0, version: 0, charge: 100, last: 0, stored: 100 },
    );
    state.run(&c, 101, StudyMode::Cache, false, u64::MAX);
    assert_eq!(state.tasks[0].wait, None);
    assert_eq!(state.net.metrics.timeouts, 1);
    assert_eq!(state.cache.items[&key].charge, 100);
    assert_eq!(state.net.metrics.used_background_bytes, 0);
}

#[test]
fn loss_keys_distinguish_seed_region_transfer_and_leg() {
    use super::sim::{Transfer::*, loss_key};
    // Previously mix(101) ^ mix(6 * 16 + 5) forced a drop in both regions.
    let key = loss_key(101, 0, Demand, &[6, 5]);
    assert_ne!(key, 0);
    assert_ne!(key, loss_key(101, 1, Demand, &[6, 5]));
    assert_ne!(key, loss_key(101, 0, Demand, &[5, 6]));
    assert_ne!(key, loss_key(102, 0, Demand, &[6, 5]));
    let mut keys = std::collections::BTreeSet::new();
    for kind in [Demand, RefreshRequest, RefreshReply, PrefetchRequest, PrefetchReply] {
        assert!(keys.insert(loss_key(101, 0, kind, &[0, 0])));
    }
}

#[test]
fn background_credit_follows_dependencies_once_and_stops_at_full_replacement() {
    use super::model::Event;
    let c = scenario();
    let mut s = State::init(&c, 1, 0).unwrap();
    s.events.clear();
    s.tasks[0].class = crate::sim_common::TaskClass::Read;
    s.tasks[0].id = 0;
    let fill = |born_us, charge, base_version| Event::Fill {
        user: 0,
        id: 0,
        born_us,
        charge,
        stored: 1024,
        base_version,
    };
    let version = c.version_s * US_PER_SEC;
    let hit = || Event::Start { task_idx: 0 };
    for (time, event) in [
        (1, fill(1, 100, 0)),
        (2, fill(2, 10, 1)),
        (version, fill(version, 25, 1)),
        (version + 1, hit()),
        (version + 2, hit()),
        (version + 3, fill(version + 3, 5, 2)),
        (version + 4, hit()),
        (version + 5, fill(version + 5, 9, 2)),
        (version + 6, fill(version + 6, 80, 0)),
        (version + 7, hit()),
    ] {
        s.events.push(std::cmp::Reverse((time, event)));
    }
    for (offset, expected) in [(1, 135), (2, 135), (4, 140), (7, 220)] {
        s.run(&c, 1, StudyMode::Near, false, version + offset);
        assert_eq!(s.net.metrics.used_background_bytes, expected);
    }
}

#[test]
fn ttl_expired_remote_responses_are_counted_separately() {
    let mut c = scenario();
    c.ttl_s = 1;
    c.loss_ppm = 0;
    let mut state = State::init(&c, 101, 0).unwrap();
    state.run(&c, 101, StudyMode::Direct, false, u64::MAX);
    assert_eq!(state.net.metrics.drops, 0);
    assert_eq!(state.net.metrics.timeouts, 0);
    let failed_public =
        state.tasks.iter().filter(|t| t.class.is_public() && t.wait.is_none()).count() as u64;
    assert!(failed_public > 0);
    assert_eq!(state.net.metrics.expired, failed_public);
}
