use super::super::proto::PublishItem;
use super::super::{PROTOCOL_VERSION, PUBLIC_EXPORT_CLASS};
use super::*;
use crate::test_util::TestDir;

fn sample_publish(id: &str, expires_at: u64) -> PublishItem {
    PublishItem {
        version: PROTOCOL_VERSION,
        id: id.into(),
        route: "mars.weather/sol1".into(),
        origin: "mars-a".into(),
        seq: 1,
        classification: PUBLIC_EXPORT_CLASS.into(),
        export_grant: true,
        created_at: 1000,
        expires_at,
        hop_limit: 4,
        path: vec!["mars-a".into()],
        payload: "payload".into(),
    }
}

#[test]
fn durable_store_survives_reload_and_enforces_withdrawal_and_bounds() {
    let dir = TestDir::new("store-reload");

    let mut store = DurableStore::load(dir.path(), 100, 100_000, 500).unwrap();
    let item1 = sample_publish("item-1", 2000);
    store.insert_publish(item1.clone(), 1000).unwrap();
    // Replay rejected
    assert_eq!(store.insert_publish(item1.clone(), 1000), Err("duplicate_replay"));

    // Bounded queue rejects when full
    assert_eq!(
        store.enqueue_for_peer("peer-b", Envelope::Publish(item1.clone()), 1, 4096, 1000),
        EnqueueOutcome::Enqueued
    );
    let item2 = sample_publish("item-2", 2000);
    assert_eq!(
        store.enqueue_for_peer("peer-b", Envelope::Publish(item2.clone()), 1, 4096, 1000),
        EnqueueOutcome::QueueFull
    );

    // Withdraw evicts queued publish and leaves tombstone
    let w = WithdrawItem {
        version: PROTOCOL_VERSION,
        id: "item-1".into(),
        route: "mars.weather/sol1".into(),
        origin: "mars-a".into(),
        seq: 2,
        created_at: 1001,
        expires_at: 2000,
        hop_limit: 4,
        path: vec!["mars-a".into()],
        reason: "retracted".into(),
    };
    store.apply_withdraw(&w, 1001).unwrap();
    assert_eq!(
        store.enqueue_for_peer("peer-b", Envelope::Withdraw(w.clone()), 1, 4096, 1001),
        EnqueueOutcome::Enqueued
    );
    store.save().unwrap();

    // Reload simulates restart
    let mut reloaded = DurableStore::load(dir.path(), 100, 100_000, 500).unwrap();
    assert!(reloaded.state.items.is_empty());
    assert!(reloaded.state.withdrawals.contains_key("item-1"));
    assert_eq!(reloaded.insert_publish(item1, 1002), Err("withdrawn"));
    assert!(reloaded.peek_queue("peer-b").is_some());
}

#[test]
fn stale_item_rejected_after_withdrawal_expires_via_monotone_watermark() {
    let dir = TestDir::new("store-watermark");

    let mut store = DurableStore::load(dir.path(), 100, 100_000, 500).unwrap();
    let stale = PublishItem { seq: 1, expires_at: 5000, ..sample_publish("item-stale", 5000) };
    let w = WithdrawItem {
        version: PROTOCOL_VERSION,
        id: "item-stale".into(),
        route: "mars.weather/sol1".into(),
        origin: "mars-a".into(),
        seq: 2,
        created_at: 1001,
        expires_at: 1500,
        hop_limit: 4,
        path: vec!["mars-a".into()],
        reason: "retracted".into(),
    };
    store.apply_withdraw(&w, 1001).unwrap();
    assert!(store.state.withdrawals.contains_key("item-stale"));

    // Advance past withdrawal expiry: tombstone is pruned, watermark advances monotonically to 2.
    assert_eq!(store.prune_expired(1501), 1);
    assert!(!store.state.withdrawals.contains_key("item-stale"));
    assert_eq!(store.route_withdraw_watermark("mars-a", "mars.weather/sol1"), 2);
    store.save().unwrap();

    // Watermark persists across restart and blocks stale items with seq <= 2 even after expiry.
    let mut reloaded = DurableStore::load(dir.path(), 100, 100_000, 500).unwrap();
    assert_eq!(reloaded.insert_publish(stale, 1502), Err("withdrawn"));
    let stale_other_id = PublishItem {
        id: "item-stale-copy".into(),
        seq: 2,
        expires_at: 5000,
        ..sample_publish("item-stale-copy", 5000)
    };
    assert_eq!(reloaded.insert_publish(stale_other_id, 1502), Err("withdrawn"));

    // Fresh item with seq > watermark is allowed.
    let fresh = PublishItem {
        id: "item-fresh".into(),
        seq: 3,
        expires_at: 5000,
        ..sample_publish("item-fresh", 5000)
    };
    assert_eq!(reloaded.insert_publish(fresh, 1502), Ok(()));

    // Earlier withdrawal seq cannot roll back watermark.
    let older_w = WithdrawItem { id: "item-older".into(), seq: 1, expires_at: 1600, ..w };
    assert_eq!(reloaded.apply_withdraw(&older_w, 1503), Err("duplicate_replay"));
    assert_eq!(reloaded.route_withdraw_watermark("mars-a", "mars.weather/sol1"), 2);
}

#[test]
fn withdrawing_an_old_item_does_not_tombstone_a_live_newer_item() {
    let dir = TestDir::new("store-safe-fold");
    let mut store = DurableStore::load(dir.path(), 100, 100_000, 500).unwrap();
    let mut item_a = sample_publish("item-a", 5000);
    item_a.seq = 1;
    let mut item_b = sample_publish("item-b", 5000);
    item_b.seq = 2;
    store.insert_publish(item_a, 1000).unwrap();
    store.insert_publish(item_b.clone(), 1000).unwrap();

    // A fresh higher withdrawal seq (as a node-wide counter would allocate) must not fold past
    // the live item-b sequence.
    let w_a = WithdrawItem {
        version: PROTOCOL_VERSION,
        id: "item-a".into(),
        route: "mars.weather/sol1".into(),
        origin: "mars-a".into(),
        seq: 3,
        created_at: 1001,
        expires_at: 1500,
        hop_limit: 4,
        path: vec!["mars-a".into()],
        reason: "retracted".into(),
    };
    store.apply_withdraw(&w_a, 1001).unwrap();
    assert_eq!(store.prune_expired(1501), 0);
    assert!(store.state.withdrawals.contains_key("item-a"));
    assert_eq!(store.route_withdraw_watermark("mars-a", "mars.weather/sol1"), 1);
    assert_eq!(store.insert_publish(item_b.clone(), 1502), Err("duplicate_replay"));

    // Once no live lower-seq item remains, both tombstones fold fully and block stale replays.
    let w_b = WithdrawItem { id: "item-b".into(), seq: 4, ..w_a.clone() };
    store.apply_withdraw(&w_b, 1502).unwrap();
    assert_eq!(store.prune_expired(1503), 2);
    assert_eq!(store.route_withdraw_watermark("mars-a", "mars.weather/sol1"), 4);
    let stale_b = PublishItem { id: "item-b".into(), seq: 2, ..item_b };
    assert_eq!(store.insert_publish(stale_b, 1504), Err("withdrawn"));
}

#[test]
fn withdrawal_and_watermark_storage_bounded_without_silent_rollback() {
    let dir = TestDir::new("store-bounded-wm");

    let mut store = DurableStore::load(dir.path(), 100, 100_000, 2).unwrap();
    for seq in 1..=5u64 {
        let w = WithdrawItem {
            version: PROTOCOL_VERSION,
            id: format!("w-{seq}"),
            route: "mars.weather/sol1".into(),
            origin: "mars-a".into(),
            seq,
            created_at: 1000 + seq,
            expires_at: 5000 + seq,
            hop_limit: 4,
            path: vec!["mars-a".into()],
            reason: "retracted".into(),
        };
        store.apply_withdraw(&w, 1000 + seq).unwrap();
        assert!(store.state.withdrawals.len() <= 2);
    }
    // Evicted withdrawals 1..=3 folded into monotone watermark = 3.
    assert_eq!(store.route_withdraw_watermark("mars-a", "mars.weather/sol1"), 3);
    let stale =
        PublishItem { id: "w-1".into(), seq: 1, expires_at: 9000, ..sample_publish("w-1", 9000) };
    assert_eq!(store.insert_publish(stale, 1010), Err("withdrawn"));

    // Second distinct route consumes the 2nd watermark slot.
    let w_r2 = WithdrawItem {
        version: PROTOCOL_VERSION,
        id: "w-r2".into(),
        route: "mars.weather/sol2".into(),
        origin: "mars-a".into(),
        seq: 10,
        created_at: 1010,
        expires_at: 5010,
        hop_limit: 4,
        path: vec!["mars-a".into()],
        reason: "retracted".into(),
    };
    store.apply_withdraw(&w_r2, 1010).unwrap();
    assert_eq!(store.watermark_count(), 2);

    // Third distinct route fails closed with store_full rather than rolling back an existing watermark.
    let w_r3 =
        WithdrawItem { id: "w-r3".into(), route: "mars.weather/sol3".into(), seq: 11, ..w_r2 };
    assert_eq!(store.apply_withdraw(&w_r3, 1011), Err("store_full"));
    assert_eq!(store.watermark_count(), 2);
    // Accepting w_r2 evicted w-4 from withdrawals and monotonically raised sol1's watermark to 4.
    assert_eq!(store.route_withdraw_watermark("mars-a", "mars.weather/sol1"), 4);

    // Unexpired seen_items are bounded without silently dropping replay protection.
    let p1 = PublishItem {
        id: "seen-1".into(),
        route: "mars.other/a".into(),
        seq: 20,
        expires_at: 9000,
        ..sample_publish("seen-1", 9000)
    };
    let p2 = PublishItem {
        id: "seen-2".into(),
        route: "mars.other/b".into(),
        seq: 21,
        expires_at: 9000,
        ..sample_publish("seen-2", 9000)
    };
    let p3 = PublishItem {
        id: "seen-3".into(),
        route: "mars.other/c".into(),
        seq: 22,
        expires_at: 9000,
        ..sample_publish("seen-3", 9000)
    };
    store.insert_publish(p1, 1012).unwrap();
    store.insert_publish(p2, 1012).unwrap();
    assert_eq!(store.insert_publish(p3, 1012), Err("store_full"));
    assert_eq!(store.state.seen_items.len(), 2);
}

#[test]
fn commit_or_revert_rolls_back_memory_on_save_failure() {
    let dir = TestDir::new("store-save-fail");

    let mut store = DurableStore::load(dir.path(), 100, 100_000, 500).unwrap();
    // Force atomic temp-file creation to fail by occupying state.json.tmp as a directory.
    fs::create_dir_all(dir.path().join("state.json.tmp")).unwrap();

    let backup = store.state.clone();
    store.insert_publish(sample_publish("unpersisted", 5000), 1000).unwrap();
    assert!(store.commit_or_revert(backup).is_err());
    assert!(!store.state.items.contains_key("unpersisted"));
    assert!(!store.state.seen_items.contains_key("unpersisted"));
}

#[test]
fn expired_publish_sequence_survives_reload_only_for_matching_identity() {
    let dir = TestDir::new("expired-sequence");
    let mut store = DurableStore::load(&dir, 10, 4096, 10).unwrap();
    let item = sample_publish("old", 1100);
    store.insert_publish(item.clone(), 1000).unwrap();
    assert_eq!(store.prune_expired(1100), 1);
    store.save().unwrap();
    let mut store = DurableStore::load(&dir, 10, 4096, 10).unwrap();
    assert!(!store.state.items.contains_key("old"));
    assert_eq!(store.local_item_seq(&item.origin, &item.route, "old"), Some(item.seq));
    assert_eq!(store.local_item_seq("other", &item.route, "old"), None);
    assert_eq!(store.local_item_seq(&item.origin, "other", "old"), None);

    let legacy = serde_json::from_str(r#"{"origin":"mars-a","expires_at":1100}"#).unwrap();
    store.state.seen_items.insert("old".into(), legacy);
    assert_eq!(store.local_item_seq(&item.origin, &item.route, "old"), None);
}

#[test]
fn apply_withdraw_enforces_route_and_sequence_and_inbound_ttl_cap() {
    let dir = TestDir::new("withdraw-acl-ttl");
    let mut store = DurableStore::load(&dir, 10, 4096, 10).unwrap();
    let mut item = sample_publish("doc-1", 2000);
    item.seq = 5;
    store.insert_publish(item.clone(), 1000).unwrap();

    let mk_withdraw = |route: &str, seq: u64, expires_at: u64| WithdrawItem {
        version: PROTOCOL_VERSION,
        id: "doc-1".into(),
        route: route.into(),
        origin: item.origin.clone(),
        seq,
        created_at: 1000,
        expires_at,
        hop_limit: 4,
        path: vec![item.origin.clone()],
        reason: "test".into(),
    };

    // Cross-route withdrawal with same origin must be rejected.
    let wrong_route = mk_withdraw("mars.other/x", 6, 2000);
    assert_eq!(store.apply_withdraw(&wrong_route, 1000), Err("unauthorized_route"));
    assert!(store.state.items.contains_key("doc-1"));

    // Lower sequence than active item must be rejected.
    let low_seq = mk_withdraw(&item.route, 4, 2000);
    assert_eq!(store.apply_withdraw(&low_seq, 1000), Err("stale_sequence"));
    assert!(store.state.items.contains_key("doc-1"));

    // Inbound withdrawal exceeding peer max_ttl_s must be rejected.
    let huge_ttl = mk_withdraw(&item.route, 6, 1000 + 86_400);
    let err =
        crate::fed::proto::validate_inbound_withdraw(&huge_ttl, &item.origin, "mars-b", 1000, 3600)
            .unwrap_err();
    assert_eq!(err.code, "policy_rejected");
}
