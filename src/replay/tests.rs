use super::*;
use crate::arrival_us;

#[test]
fn virtual_federation_replay_exercises_all_six_phases_and_is_deterministic() {
    let args = ReplayArgs::default();
    let r1 = run_virtual_federation(&args).unwrap();
    let r2 = run_virtual_federation(&args).unwrap();

    assert_eq!(
        serde_json::to_string(&r1).unwrap(),
        serde_json::to_string(&r2).unwrap(),
        "virtual federation replay must be bit-for-bit deterministic"
    );
    assert!(r1.contact_blocked_returned_none);
    assert_eq!(r1.checkpoints.len(), 6);

    // Phase 1: enqueue while partitioned
    let p1 = &r1.checkpoints[0];
    assert_eq!(p1.phase, "partition_enqueue");
    assert!(!p1.contact_up);
    assert_eq!(p1.alpha.queue_items, 4);
    assert_eq!(p1.beta.items_status["item-valid"], "missing");

    // Phase 2: short lease expired during outage
    let p2 = &r1.checkpoints[1];
    assert_eq!(p2.phase, "outage_expiry");
    assert_eq!(p2.alpha.items_status["item-short-lease"], "expired");
    assert_eq!(p2.alpha.queue_items, 3);
    assert_eq!(p2.alpha.metrics.expired_dropped, 2);

    // Phase 3: restore, deliver valid data, queued import ACL conflict
    let p3 = &r1.checkpoints[2];
    assert_eq!(p3.phase, "restore_deliver_and_acl_conflict");
    assert!(p3.contact_up);
    assert_eq!(p3.alpha.queue_items, 0);
    assert_eq!(p3.beta.items_status["item-valid"], "active");
    assert_eq!(p3.beta.items_status["item-persist"], "active");
    assert_eq!(p3.beta.items_status["item-short-lease"], "missing");
    assert_eq!(p3.beta.items_status["item-acl-conflict"], "missing");
    assert_eq!(p3.beta.metrics.accepted_in, 2);
    assert_eq!(p3.beta.metrics.acl_denied, 1);
    assert_eq!(p3.alpha.metrics.remote_nacks, 1);

    // Phase 4: withdrawal propagation
    let p4 = &r1.checkpoints[3];
    assert_eq!(p4.phase, "withdrawal_propagation");
    assert_eq!(p4.alpha.items_status["item-valid"], "withdrawn");
    assert_eq!(p4.beta.items_status["item-valid"], "withdrawn");
    assert_eq!(p4.beta.items_status["item-persist"], "active");
    assert_eq!(p4.beta.metrics.withdrawals_accepted, 1);

    // Phase 5: restart + denial of stale replays
    let p5 = &r1.checkpoints[4];
    assert_eq!(p5.phase, "restart_and_stale_replay_denial");
    assert_eq!(p5.probes["stale_withdrawn_replay_nack"], "withdrawn");
    assert_eq!(p5.probes["stale_duplicate_replay_nack"], "duplicate_replay");
    assert_eq!(p5.probes["stale_expired_replay_nack"], "expired");
    assert_eq!(p5.beta.metrics.withdrawn_rejected, 1);
    assert_eq!(p5.beta.metrics.replay_rejected, 1);
    assert_eq!(p5.beta.metrics.expired_dropped, 1);

    // Phase 6: direct import ACL conflict probe
    let p6 = &r1.checkpoints[5];
    assert_eq!(p6.phase, "direct_import_acl_conflict_probe");
    assert_eq!(p6.probes["import_acl_conflict_nack"], "unauthorized_route");
    assert_eq!(p6.beta.items_status["item-acl-probe"], "missing");
    assert_eq!(p6.beta.metrics.acl_denied, 2);

    // Verify every wire event matches exact nearnet::arrival_us contact timing.
    assert!(!r1.wire_events.is_empty());
    for ev in &r1.wire_events {
        let expected_arr =
            arrival_us(ev.tx_start_us, ev.frame_bytes, args.bps, args.light_us, true).unwrap();
        assert_eq!(ev.arrive_us, expected_arr);
        let expected_resp_arr =
            arrival_us(ev.arrive_us, ev.response_bytes, args.bps, args.light_us, true).unwrap();
        assert_eq!(ev.response_arrive_us, expected_resp_arr);
    }
}

#[test]
fn packet_event_case_satisfies_causality_conservation_reassembly_and_loss_bounds() {
    let rep = run_packet_event_case(DEFAULT_SEED).unwrap();
    assert!(rep.passed);
    assert!(rep.primary_run.invariants.all_ok);
    assert!(rep.primary_run.counters.queue_dropped_packets > 0);
    assert!(rep.loss_validation.repeat_run_identical);
    assert_eq!(rep.loss_validation.zero_loss_channel_drops, 0);
    assert!(rep.loss_validation.zero_loss_non_overflow_all_reassembled);
    assert!(rep.loss_validation.sweep_within_3sigma_band);
    assert_eq!(rep.loss_validation.sweep_packets, 1000);
}

#[test]
fn cli_argument_validation_and_help_do_not_panic() {
    let s = crate::sim_common::test_support::cli_args;
    let defaults = parse_args(&s(&["replay"])).unwrap().unwrap();
    assert_eq!(defaults.base_unix_s, DEFAULT_BASE_UNIX_S);
    assert_eq!(defaults.bps, DEFAULT_BPS);
    assert_eq!(defaults.light_us, DEFAULT_LIGHT_US);
    assert_eq!(defaults.seed, DEFAULT_SEED);
    assert!(defaults.out_path.is_none());
    assert!(parse_args(&s(&["replay", "--help"])).unwrap().is_none());
    assert!(parse_args(&s(&["replay", "--bogus"])).is_err());
    assert!(parse_args(&s(&["replay", "--bps"])).is_err());
    assert!(parse_args(&s(&["replay", "--bps", "abc"])).is_err());
    assert!(parse_args(&s(&["replay", "--bps", "0"])).is_err());
    assert!(USAGE.contains("128000 bps"));
    let parsed = parse_args(&s(&[
        "replay",
        "--base-unix-s",
        "10",
        "--bps",
        "20",
        "--light-us",
        "30",
        "--seed",
        "40",
        "--out",
        "out.json",
    ]))
    .unwrap()
    .unwrap();
    assert_eq!(parsed.base_unix_s, 10);
    assert_eq!(parsed.bps, 20);
    assert_eq!(parsed.light_us, 30);
    assert_eq!(parsed.seed, 40);
    assert_eq!(parsed.out_path, Some(std::path::PathBuf::from("out.json")));
}
