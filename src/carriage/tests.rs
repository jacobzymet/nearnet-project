use super::{CarriageCommand, parse_args};
use crate::carriage::filter::check_bundle_public_carriable;
use crate::carriage::node::CarriageRecord;
use crate::vault::crypto::generate_keypair_hex;
use crate::vault::model::{BundleItem, BundlePayload};
use crate::vault::store::Vault;
use std::collections::BTreeMap;

fn sample_item(path: &str, cc: &str, online_only: bool) -> BundleItem {
    BundleItem {
        path: path.into(),
        content_type: "text/html".into(),
        body_utf8: Some(format!("<h1>{path}</h1>")),
        body_b64: None,
        cache_control: cc.into(),
        vary_headers: vec![],
        vary_values: BTreeMap::new(),
        etag: Some("\"v1\"".into()),
        online_only,
        private_principal: None,
        title: format!("Doc {path}"),
        links: vec![],
    }
}

#[test]
fn public_carriable_filter_blocks_private_nostore_and_online_only() {
    let (priv_k, _) = generate_keypair_hex().unwrap();
    let make = |item: BundleItem| {
        Vault::sign_bundle(
            BundlePayload {
                bundle_id: "b1".into(),
                origin: "earth.test".into(),
                publisher_id: "pub-earth".into(),
                version: 1,
                issued_at: 1000,
                expires_at: 2000,
                audience: "mars-region".into(),
                items: vec![item],
            },
            &priv_k,
        )
        .unwrap()
    };

    assert!(
        check_bundle_public_carriable(&make(sample_item("/ok", "public, max-age=60", false)))
            .is_ok()
    );
    assert!(check_bundle_public_carriable(&make(sample_item("/p", "private", false))).is_err());
    assert!(check_bundle_public_carriable(&make(sample_item("/ns", "no-store", false))).is_err());
    assert!(check_bundle_public_carriable(&make(sample_item("/oo", "public", true))).is_err());
}

#[test]
fn carriage_cache_control_filter_is_quote_aware() {
    let (key, _) = generate_keypair_hex().unwrap();
    let make = |item: BundleItem| {
        Vault::sign_bundle(
            BundlePayload {
                bundle_id: "b-cc".into(),
                origin: "earth.test".into(),
                publisher_id: "pub-earth".into(),
                version: 1,
                issued_at: 1000,
                expires_at: 2000,
                audience: "mars-region".into(),
                items: vec![item],
            },
            &key,
        )
        .unwrap()
    };

    assert!(
        check_bundle_public_carriable(&make(sample_item(
            "/quoted",
            "public, max-age=60, ext=\"a, no-store\"",
            false
        )))
        .is_ok()
    );
    assert!(
        check_bundle_public_carriable(&make(sample_item(
            "/later-no-store",
            "public, ext=\"a, b\", no-store",
            false
        )))
        .is_err()
    );
}

#[test]
fn carriage_record_rejects_arbitrary_unprotected_payload() {
    assert!(serde_json::from_str::<CarriageRecord>("arbitrary raw string").is_err());
    assert!(serde_json::from_str::<CarriageRecord>(r#"{"payload":"raw"}"#).is_err());
}

#[test]
fn cli_argument_validation_and_help_do_not_panic() {
    let s = |values: &[&str]| -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    };
    assert!(parse_args(&s(&["carriage"])).is_err());
    assert!(parse_args(&s(&["carriage", "--help"])).unwrap().is_none());
    assert!(parse_args(&s(&["carriage", "run"])).is_err());
    assert!(parse_args(&s(&["carriage", "run", "dir", "--bogus"])).is_err());
    assert!(parse_args(&s(&["carriage", "run", "dir", "--ctl-addr"])).is_err());
    assert!(parse_args(&s(&["carriage", "ctl", "addr"])).is_err());
    assert!(parse_args(&s(&["carriage", "keygen", "extra"])).is_err());
    assert!(parse_args(&s(&["carriage", "sign-bundle"])).is_err());
    assert!(parse_args(&s(&["carriage", "raw-send-probe"])).is_err());
    assert!(parse_args(&s(&["carriage", "bogus"])).is_err());
    assert!(matches!(
        parse_args(&s(&[
            "carriage",
            "run",
            "node",
            "--ctl-addr",
            "127.0.0.1:0",
            "--ready-file",
            "ready.json",
        ]))
        .unwrap(),
        Some(CarriageCommand::Run { .. })
    ));
    assert!(matches!(
        parse_args(&s(&["carriage", "sign-bundle", "--key", "k", "--in", "-"])).unwrap(),
        Some(CarriageCommand::SignBundle { .. })
    ));
}

mod recovery {
    use super::sample_item;
    use crate::carriage::node::{CarriageNode, CarriageRecord};
    use crate::fed::proto::{Envelope, EnvelopeKind, Frame, PublishItem, now_unix_s};
    use crate::fed::{PROTOCOL_VERSION, PUBLIC_EXPORT_CLASS};
    use crate::test_util::TestDir;
    use crate::vault::crypto::generate_keypair_hex;
    use crate::vault::model::{AclRule, BundlePayload, RevocationPayload};
    use crate::vault::store::Vault;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    struct Fixture {
        dir: TestDir,
        private_key: String,
    }

    impl Fixture {
        fn new(max_store_items: u64) -> Self {
            Self::with_peers(
                "relay",
                &["upstream", "first", "second"],
                max_store_items,
                generate_keypair_hex().unwrap(),
            )
        }

        fn with_peers(
            node_id: &str,
            neighbors: &[&str],
            max_store_items: u64,
            publisher: (String, String),
        ) -> Self {
            let dir = TestDir::new("carriage");
            let fed = dir.join("fed");
            fs::create_dir_all(&fed).unwrap();
            let output = Command::new("openssl")
                .current_dir(&fed)
                .args([
                    "req",
                    "-x509",
                    "-newkey",
                    "ed25519",
                    "-nodes",
                    "-subj",
                    &format!("/CN={node_id}"),
                    "-days",
                    "2",
                    "-keyout",
                    "key.pem",
                    "-out",
                    "cert.pem",
                ])
                .output()
                .expect("openssl must be available for carriage tests");
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));

            let peer = json!({
                "trust_certs": ["cert.pem"],
                "allow_import_routes": ["*"],
                "allow_export_routes": ["*"],
                "max_queue_items": 1
            });
            let peers: serde_json::Map<_, _> =
                neighbors.iter().map(|id| (id.to_string(), peer.clone())).collect();
            fs::write(
                fed.join("config.json"),
                serde_json::to_vec(&json!({
                    "node_id": node_id,
                    "listen_addr": "127.0.0.1:0",
                    "cert_path": "cert.pem",
                    "key_path": "key.pem",
                    "max_store_items": max_store_items,
                    "peers": peers,
                }))
                .unwrap(),
            )
            .unwrap();

            let (private_key, public_key) = publisher;
            let mut vault = Vault::open(&dir.join("vault")).unwrap();
            vault
                .add_publisher("test-publisher".into(), public_key, vec!["earth.test".into()])
                .unwrap();
            vault
                .set_acl(AclRule {
                    origin: "earth.test".into(),
                    path_prefix: "/".into(),
                    audience: "mars-region".into(),
                    reach: true,
                    store: true,
                    serve: true,
                    forward: true,
                })
                .unwrap();
            Self { dir, private_key }
        }

        fn open(&self) -> std::sync::Arc<CarriageNode> {
            CarriageNode::open(&self.dir).unwrap()
        }

        fn bundle(&self, version: u64) -> PublishItem {
            let now = now_unix_s();
            let bundle = Vault::sign_bundle(
                BundlePayload {
                    bundle_id: format!("bundle-{version}"),
                    origin: "earth.test".into(),
                    publisher_id: "test-publisher".into(),
                    version,
                    issued_at: now.saturating_sub(1),
                    expires_at: now + 600,
                    audience: "mars-region".into(),
                    items: vec![sample_item(
                        &format!("/path-{version}"),
                        "public, max-age=60",
                        false,
                    )],
                },
                &self.private_key,
            )
            .unwrap();
            envelope(
                &format!("random-transport-id-{version}"),
                CarriageRecord::SignedBundle { bundle },
            )
        }

        fn revocation(&self) -> PublishItem {
            let revocation = Vault::sign_revocation(
                RevocationPayload {
                    revocation_id: "withdraw-1".into(),
                    origin: "earth.test".into(),
                    publisher_id: "test-publisher".into(),
                    seq: 1,
                    issued_at: now_unix_s(),
                    revoke_bundle_id: Some("bundle-1".into()),
                    revoke_path: None,
                    revoke_before_version: None,
                    reason: "withdrawn".into(),
                },
                &self.private_key,
            )
            .unwrap();
            envelope("revocation-transport-id", CarriageRecord::SignedRevocation { revocation })
        }

        fn fail_journal_writes(&self) -> PathBuf {
            let obstruction = self.dir.join("fed/state.json.tmp");
            fs::create_dir(&obstruction).unwrap();
            obstruction
        }
    }

    fn envelope(id: &str, record: CarriageRecord) -> PublishItem {
        let now = now_unix_s();
        PublishItem {
            version: PROTOCOL_VERSION,
            id: id.into(),
            route: "archive/items".into(),
            origin: "upstream".into(),
            seq: 1,
            classification: PUBLIC_EXPORT_CLASS.into(),
            export_grant: true,
            created_at: now,
            expires_at: now + 600,
            hop_limit: 3,
            path: vec!["upstream".into()],
            payload: serde_json::to_string(&record).unwrap(),
        }
    }

    fn accept(node: &CarriageNode, item: &PublishItem) {
        assert_eq!(
            node.node.process_inbound_publish("upstream", item.clone()),
            Frame::Ack { id: item.id.clone(), kind: EnvelopeKind::Publish }
        );
    }

    #[test]
    fn signed_forwarding_avoids_cycles_and_deduplicates_a_three_hop_diamond() {
        let publisher = generate_keypair_hex().unwrap();
        let fixture = |id, peers: &[&str]| Fixture::with_peers(id, peers, 8, publisher.clone());
        let earth_dir = fixture("earth", &["relay-a", "relay-b"]);
        let a_dir = fixture("relay-a", &["earth", "relay-b", "relay-c"]);
        let b_dir = fixture("relay-b", &["relay-a", "earth", "mars"]);
        let c_dir = fixture("relay-c", &["relay-a", "mars"]);
        let mars_dir = fixture("mars", &["relay-b", "relay-c"]);
        let (earth, a, b, c, mars) =
            (earth_dir.open(), a_dir.open(), b_dir.open(), c_dir.open(), mars_dir.open());

        let CarriageRecord::SignedBundle { bundle } =
            serde_json::from_str(&earth_dir.bundle(1).payload).unwrap()
        else {
            panic!("expected signed bundle");
        };
        let reply = earth.handle_ctl_request(json!({
            "cmd": "publish_bundle", "bundle": bundle, "route": "archive/items", "hop_limit": 4,
        }));
        assert_eq!(reply["ok"], true);
        let queued = |from: &CarriageNode, to: &CarriageNode| {
            let store = from.node.store.lock().unwrap();
            let Some(Envelope::Publish(item)) = store.peek_queue(&to.node.node_id) else {
                panic!("missing publish from {} to {}", from.node.node_id, to.node.node_id);
            };
            item
        };
        let deliver = |from: &CarriageNode, to: &CarriageNode| {
            let item = queued(from, to);
            assert_eq!(
                to.node.process_inbound_publish(&from.node.node_id, item.clone()),
                Frame::Ack { id: item.id.clone(), kind: EnvelopeKind::Publish }
            );
            assert_eq!(to.process_inbound_items().unwrap(), 1);
            item
        };
        let original = deliver(&earth, &a);
        deliver(&a, &b);
        deliver(&a, &c);
        assert!(b.node.store.lock().unwrap().peek_queue("earth").is_none());
        let via_b = deliver(&b, &mars);
        let via_c = queued(&c, &mars);
        for (item, relay) in [(&via_b, "relay-b"), (&via_c, "relay-c")] {
            assert_eq!(item.origin, "earth");
            assert_eq!(item.seq, original.seq);
            assert_eq!(item.id, original.id);
            assert_eq!(item.path, ["earth", "relay-a", relay]);
            assert_eq!(item.hop_limit, 2);
        }
        // Even a misrouted copy must be rejected before reaching Earth's vault.
        assert!(matches!(earth.node.process_inbound_publish("relay-b", via_b),
            Frame::Nack { code, .. } if code == "loop_detected"));
        assert!(matches!(mars.node.process_inbound_publish("relay-c", via_c),
            Frame::Nack { code, .. } if code == "duplicate_replay"));
        assert_eq!(mars.process_inbound_items().unwrap(), 0);
        assert_eq!(mars.status_json()["carriage_metrics"]["bundles_ingested_remote"], 1);
        assert_eq!(mars.inner.lock().unwrap().vault.state.items.len(), 1);
    }

    #[test]
    fn vault_commit_recovers_per_peer_handoff_and_bounded_backpressure() {
        let fixture = Fixture::new(1);
        let node = fixture.open();
        let record = fixture.bundle(1);
        let mut filler = fixture.bundle(2);
        filler.id = "existing-queue-entry".into();
        {
            let mut store = node.node.store.lock().unwrap();
            store.enqueue_for_peer(
                "second",
                Envelope::Publish(filler.clone()),
                1,
                100_000,
                now_unix_s(),
            );
            store.save().unwrap();
        }
        accept(&node, &record);
        let obstruction = fixture.fail_journal_writes();
        assert!(node.process_inbound_items().is_err());
        assert_eq!(node.inner.lock().unwrap().vault.state.items.len(), 1);
        {
            let store = node.node.store.lock().unwrap();
            assert_eq!(store.state.archive_work.len(), 1);
            assert!(store.peek_queue("first").is_none());
        }
        drop(node);
        fs::remove_dir(obstruction).unwrap();

        let node = fixture.open();
        assert_eq!(node.process_inbound_items().unwrap(), 1);
        let status = node.status_json();
        assert_eq!(status["archive_outbox_count"], 1);
        assert_eq!(status["carriage_metrics"]["bundles_ingested_remote"], 1);
        let next_record = fixture.bundle(2);
        assert!(matches!(node.node.process_inbound_publish("upstream", next_record.clone()),
            Frame::Nack { code, .. } if code == "store_full"));
        {
            let store = node.node.store.lock().unwrap();
            let pending = store.state.archive_work.values().next().unwrap();
            assert_eq!(pending.targets.as_ref().unwrap(), &["second".to_string()].into());
            assert_eq!(store.peek_queue("first").unwrap().id(), record.id);
            assert!(!store.state.seen_items.contains_key(&next_record.id));
        }
        drop(node);

        let node = fixture.open();
        assert_eq!(node.process_inbound_items().unwrap(), 0);
        {
            let mut store = node.node.store.lock().unwrap();
            assert!(store.pop_matching("first", &record.id, false));
            assert!(store.pop_matching("second", &filler.id, false));
            store.save().unwrap();
        }
        assert_eq!(node.process_inbound_items().unwrap(), 0);
        {
            let store = node.node.store.lock().unwrap();
            assert!(store.state.archive_work.is_empty());
            assert!(store.peek_queue("first").is_none());
            assert_eq!(store.peek_queue("second").unwrap().id(), record.id);
            assert_eq!(store.state.metrics.queue_full_drops, 0);
        }
        assert!(matches!(node.node.process_inbound_publish("upstream", record.clone()),
            Frame::Nack { code, .. } if code == "duplicate_replay"));
        accept(&node, &next_record);
    }

    #[test]
    fn recovered_revocation_purges_queued_and_waiting_exports_by_signed_identity() {
        let fixture = Fixture::new(4);
        let node = fixture.open();
        let filler = fixture.bundle(2);
        {
            let mut store = node.node.store.lock().unwrap();
            store.enqueue_for_peer(
                "second",
                Envelope::Publish(filler.clone()),
                1,
                100_000,
                now_unix_s(),
            );
            store.save().unwrap();
        }
        let bundle = fixture.bundle(1);
        accept(&node, &bundle);
        node.process_inbound_items().unwrap();
        assert_eq!(node.status_json()["archive_outbox_count"], 1);

        let revocation = fixture.revocation();
        accept(&node, &revocation);
        let obstruction = fixture.fail_journal_writes();
        assert!(node.process_inbound_items().is_err());
        assert_eq!(node.inner.lock().unwrap().vault.state.revocations.len(), 1);
        drop(node);
        fs::remove_dir(obstruction).unwrap();

        let node = fixture.open();
        assert_eq!(node.process_inbound_items().unwrap(), 1);
        {
            let mut store = node.node.store.lock().unwrap();
            assert_eq!(store.peek_queue("first").unwrap().id(), revocation.id);
            assert!(store.pop_matching("second", &filler.id, false));
            store.save().unwrap();
        }
        node.process_inbound_items().unwrap();
        let store = node.node.store.lock().unwrap();
        assert!(store.state.archive_work.is_empty());
        assert_eq!(store.peek_queue("second").unwrap().id(), revocation.id);
    }

    #[test]
    fn local_publish_reports_durable_queue_backpressure() {
        let fixture = Fixture::new(4);
        let node = fixture.open();
        let filler = fixture.bundle(2);
        {
            let mut store = node.node.store.lock().unwrap();
            store.enqueue_for_peer(
                "second",
                Envelope::Publish(filler.clone()),
                1,
                100_000,
                now_unix_s(),
            );
            store.save().unwrap();
        }
        let CarriageRecord::SignedBundle { bundle } =
            serde_json::from_str(&fixture.bundle(1).payload).unwrap()
        else {
            panic!("expected signed bundle");
        };
        let reply = node.handle_ctl_request(json!({
            "cmd": "publish_bundle", "bundle": bundle, "route": "archive/items",
        }));
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["pending_peers"], json!(["second"]));
        assert_eq!(reply["queued_peers"], json!(["first", "upstream"]));
        drop(node);

        let node = fixture.open();
        {
            let mut store = node.node.store.lock().unwrap();
            assert!(store.pop_matching("second", &filler.id, false));
            store.save().unwrap();
        }
        node.process_inbound_items().unwrap();
        let store = node.node.store.lock().unwrap();
        assert!(store.state.archive_work.is_empty());
        assert_eq!(store.peek_queue("second").unwrap().id(), reply["fed_id"]);
    }

    #[test]
    fn startup_surfaces_ctl_bind_error_without_publishing_readiness() {
        let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let occupied_addr = occupied.local_addr().unwrap().to_string();

        let fixture = Fixture::new(4);
        let cfg_path = fixture.dir.join("fed/config.json");
        let mut cfg: serde_json::Value =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        cfg["ctl_addr"] = json!(occupied_addr);
        fs::write(&cfg_path, serde_json::to_vec(&cfg).unwrap()).unwrap();

        let ready_file = fixture.dir.join("ready.json");
        let node = fixture.open();
        let err = node.clone().run("127.0.0.1:0", Some(ready_file.clone())).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);
        assert!(!ready_file.exists(), "stale readiness file must not be written on bind failure");
        assert!(node.node.fed_addr.read().unwrap().is_empty());
        drop(occupied);
    }

    #[test]
    fn local_publish_returns_accepted_pending_and_recovers_after_vault_conflict() {
        let fixture = Fixture::new(4);
        let node = fixture.open();
        // Advance the on-disk Vault revision via a second writer so the node's cached
        // Vault handle encounters a transient storage conflict during finish_verification.
        let mut external = Vault::open(&fixture.dir.join("vault")).unwrap();
        external
            .set_acl(AclRule {
                origin: "earth.test".into(),
                path_prefix: "/".into(),
                audience: "mars-region".into(),
                reach: true,
                store: true,
                serve: true,
                forward: true,
            })
            .unwrap();

        let CarriageRecord::SignedBundle { bundle } =
            serde_json::from_str(&fixture.bundle(1).payload).unwrap()
        else {
            panic!("expected signed bundle");
        };
        let reply = node.handle_ctl_request(json!({
            "cmd": "publish_bundle",
            "bundle": bundle,
            "route": "archive/items",
        }));
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["accepted_pending"], true);
        assert_eq!(reply["status"], "accepted_pending");
        assert!(reply["ticket"].as_u64().is_some());
        let fed_id = reply["fed_id"].as_str().unwrap().to_string();
        drop(node);

        // Recovery on restart completes ingestion and enqueues to downstream peers.
        let reopened = fixture.open();
        assert_eq!(reopened.process_inbound_items().unwrap(), 1);
        assert_eq!(reopened.inner.lock().unwrap().vault.state.items.len(), 1);
        let store = reopened.node.store.lock().unwrap();
        assert!(store.state.archive_work.is_empty());
        assert_eq!(store.peek_queue("first").unwrap().id(), fed_id);
    }

    #[test]
    fn oversized_bundle_path_rejected_at_admission_and_invalid_disk_ticket_does_not_block() {
        let fixture = Fixture::new(8);
        let node = fixture.open();
        let now = now_unix_s();

        // Build a valid signed bundle whose path makes origin.len() + path.len() > 4,096 bytes.
        let long_path = format!("/{}", "p".repeat(4_100));
        let oversized_bundle = Vault::sign_bundle(
            BundlePayload {
                bundle_id: "bundle-long-path".into(),
                origin: "earth.test".into(),
                publisher_id: "test-publisher".into(),
                version: 1,
                issued_at: now.saturating_sub(1),
                expires_at: now + 600,
                audience: "mars-region".into(),
                items: vec![sample_item(&long_path, "public, max-age=60", false)],
            },
            &fixture.private_key,
        )
        .unwrap();

        // 1. Local publish must reject immediately (never return accepted_pending).
        let local_reply = node.handle_ctl_request(json!({
            "cmd": "publish_bundle",
            "bundle": oversized_bundle,
            "route": "archive/items",
        }));
        assert_eq!(local_reply["ok"], false, "expected rejection, got {local_reply}");
        assert!(local_reply.get("accepted_pending").is_none());
        assert!(local_reply["error"].as_str().unwrap().contains("vault_capacity:"));
        assert!(node.node.store.lock().unwrap().state.archive_work.is_empty());

        // 2. Inbound transport admission must reject BEFORE custody ACK.
        let inbound_oversized = envelope(
            "inbound-long-path",
            CarriageRecord::SignedBundle { bundle: oversized_bundle },
        );
        assert!(matches!(
            node.node.process_inbound_publish("upstream", inbound_oversized.clone()),
            Frame::Nack { code, .. } if code == "policy_rejected"
        ));
        assert!(node.node.store.lock().unwrap().state.archive_work.is_empty());

        // 3. Restart with an already-persisted invalid oversized ticket ahead of a valid ticket:
        // permanent RecordTooLarge ticket is removed and the valid ticket behind it applies!
        let valid_behind = fixture.bundle(2);
        {
            let mut st = node.node.store.lock().unwrap();
            st.state.archive_work.insert(
                10,
                crate::fed::store::ArchiveWork {
                    item: inbound_oversized,
                    local_clock: None,
                    targets: None,
                },
            );
            st.state.archive_work.insert(
                11,
                crate::fed::store::ArchiveWork {
                    item: valid_behind.clone(),
                    local_clock: None,
                    targets: None,
                },
            );
            st.save().unwrap();
        }
        drop(node);

        let reopened = fixture.open();
        assert_eq!(reopened.process_inbound_items().unwrap(), 2);
        assert_eq!(reopened.inner.lock().unwrap().vault.state.items.len(), 1);
        let st = reopened.node.store.lock().unwrap();
        assert!(st.state.archive_work.is_empty());
        assert_eq!(st.peek_queue("first").unwrap().id(), valid_behind.id);
    }

    #[test]
    fn full_revocation_ledger_is_rejected_at_inbound_and_local_admission_before_custody() {
        let fixture = Fixture::new(8);
        // Fill max_revocation_seq with 4,096 distinct origins directly in SQLite so the
        // revocation origin ledger is at MAX_ORIGINS for a new origin ("earth.test").
        {
            let db = rusqlite::Connection::open(fixture.dir.join("vault/vault.sqlite3")).unwrap();
            let tx = db.unchecked_transaction().unwrap();
            for i in 0..4_096 {
                let origin = format!("o{i}.example");
                tx.execute(
                    "INSERT INTO records VALUES (4, ?1, '', ?2)",
                    rusqlite::params![origin, b"1".as_slice()],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }

        let node = fixture.open();
        let rev_env = fixture.revocation();
        let CarriageRecord::SignedRevocation { revocation } =
            serde_json::from_str(&rev_env.payload).unwrap()
        else {
            panic!("expected revocation");
        };

        // Local submit rejects before custody.
        let local_reply = node.handle_ctl_request(json!({
            "cmd": "publish_revocation",
            "revocation": revocation,
            "route": "archive/revocations",
        }));
        assert_eq!(local_reply["ok"], false, "expected capacity rejection, got {local_reply}");
        assert!(local_reply["error"].as_str().unwrap().contains("vault_capacity:"));

        // Inbound transport policy ALSO rejects with policy_rejected before custody ACK!
        assert!(matches!(
            node.node.process_inbound_publish("upstream", rev_env),
            Frame::Nack { code, .. } if code == "policy_rejected"
        ));
        assert!(node.node.store.lock().unwrap().state.archive_work.is_empty());
    }

    #[test]
    fn carriage_transport_id_handles_spaces_slashes_unicode_and_long_vault_ids() {
        use crate::fed::proto::valid_item_id;

        let fixture = Fixture::new(8);
        let node = fixture.open();
        let now = now_unix_s();

        // Normal ASCII IDs keep the readable bundle:<origin>:<id> form.
        let simple_bundle = Vault::sign_bundle(
            BundlePayload {
                bundle_id: "bundle-v5".into(),
                origin: "earth.test".into(),
                publisher_id: "test-publisher".into(),
                version: 1,
                issued_at: now.saturating_sub(1),
                expires_at: now + 600,
                audience: "mars-region".into(),
                items: vec![sample_item("/simple", "public, max-age=60", false)],
            },
            &fixture.private_key,
        )
        .unwrap();
        let simple_reply = node.handle_ctl_request(json!({
            "cmd": "publish_bundle",
            "bundle": simple_bundle,
            "route": "archive/items",
        }));
        assert_eq!(simple_reply["ok"], true);
        assert_eq!(simple_reply["fed_id"], "bundle:earth.test:bundle-v5");

        // Vault-valid bundle_id with spaces, slashes, Unicode, `..`, and length > 128 derives
        // a deterministic, bounded bundle-sha256:<hex> transport ID.
        let tricky_bundle_id = format!("release 2026/01 .. ünicode {}", "z".repeat(130));
        let tricky_bundle = Vault::sign_bundle(
            BundlePayload {
                bundle_id: tricky_bundle_id,
                origin: "earth.test".into(),
                publisher_id: "test-publisher".into(),
                version: 2,
                issued_at: now.saturating_sub(1),
                expires_at: now + 600,
                audience: "mars-region".into(),
                items: vec![sample_item("/tricky", "public, max-age=60", false)],
            },
            &fixture.private_key,
        )
        .unwrap();
        let tricky_reply = node.handle_ctl_request(json!({
            "cmd": "publish_bundle",
            "bundle": tricky_bundle,
            "route": "archive/items",
        }));
        assert_eq!(tricky_reply["ok"], true, "{tricky_reply}");
        let bundle_fed_id = tricky_reply["fed_id"].as_str().unwrap();
        assert!(bundle_fed_id.starts_with("bundle-sha256:"), "{bundle_fed_id}");
        assert!(valid_item_id(bundle_fed_id));

        // Vault-valid revocation_id with spaces and slashes derives rev-sha256:<hex>.
        let tricky_rev = Vault::sign_revocation(
            RevocationPayload {
                revocation_id: "rev 2026/01 recall".into(),
                origin: "earth.test".into(),
                publisher_id: "test-publisher".into(),
                seq: 1,
                issued_at: now,
                revoke_bundle_id: Some("bundle-v5".into()),
                revoke_path: None,
                revoke_before_version: None,
                reason: "withdrawn".into(),
            },
            &fixture.private_key,
        )
        .unwrap();
        let rev_reply = node.handle_ctl_request(json!({
            "cmd": "publish_revocation",
            "revocation": tricky_rev,
            "route": "archive/revocations",
        }));
        assert_eq!(rev_reply["ok"], true, "{rev_reply}");
        let rev_fed_id = rev_reply["fed_id"].as_str().unwrap();
        assert!(rev_fed_id.starts_with("rev-sha256:"), "{rev_fed_id}");
        assert!(valid_item_id(rev_fed_id));

        // Colon in record_id must take the digest fallback so (origin="earth.test:443", id="x")
        // and (origin="earth.test", id="443:x") never map to the same transport ID.
        let with_port =
            crate::carriage::control::derive_transport_id("bundle", "earth.test:443", "x");
        let with_colon =
            crate::carriage::control::derive_transport_id("bundle", "earth.test", "443:x");
        assert_eq!(with_port, "bundle:earth.test:443:x");
        assert!(with_colon.starts_with("bundle-sha256:"), "{with_colon}");
        assert_ne!(with_port, with_colon);
        assert!(valid_item_id(&with_port));
        assert!(valid_item_id(&with_colon));
    }

    #[test]
    fn carriage_forwarded_frame_exceeding_max_frame_bytes_is_not_queued() {
        use crate::fed::MAX_FRAME_BYTES;

        // Relay has a 64-byte node_id so pushing it onto path adds ~67 bytes to the JSON frame.
        let relay_id = "carriage-".to_string() + &"r".repeat(55);
        assert_eq!(relay_id.len(), 64);
        let publisher = generate_keypair_hex().unwrap();
        let fixture = Fixture::with_peers(&relay_id, &["upstream", "downstream"], 8, publisher);
        let node = fixture.open();
        let now = now_unix_s();

        // Build a valid multi-hop signed bundle whose PublishItem payload stays <= MAX_PAYLOAD_BYTES
        // (65,536 B) and whose incoming JSON frame body is <= MAX_FRAME_BYTES (131,072 B),
        // so extending `path` with the 64-byte `relay_id` pushes the forwarded frame over 131,072 B.
        let mut hops: Vec<String> =
            (0..13).map(|i| format!("hop-{i:02}-{}", "h".repeat(57))).collect();
        hops.push("upstream".into());
        let origin = hops[0].clone();
        let long_id = "id-".to_string() + &"i".repeat(125);
        let long_route = "archive/".to_string() + &"x".repeat(120);
        let item = sample_item("/near-limit", "public, max-age=60", false);
        let make_env = |body: String| {
            let mut it = item.clone();
            it.body_utf8 = Some(body);
            let bundle = Vault::sign_bundle(
                BundlePayload {
                    bundle_id: "near-limit-b1".into(),
                    origin: "earth.test".into(),
                    publisher_id: "test-publisher".into(),
                    version: 1,
                    issued_at: now.saturating_sub(1),
                    expires_at: now + 600,
                    audience: "mars-region".into(),
                    items: vec![it],
                },
                &fixture.private_key,
            )
            .unwrap();
            let mut env = envelope(&long_id, CarriageRecord::SignedBundle { bundle });
            env.origin = origin.clone();
            env.route = long_route.clone();
            env.path = hops.clone();
            env
        };
        let base_env = make_env(String::new());
        let base_len = Envelope::Publish(base_env).encoded_body_len().unwrap();
        // Each `"` inside body_utf8 adds 4 bytes to the outer PublishItem JSON frame (`\\\"`),
        // while only adding 2 bytes (`\"`) to the inner CarriageRecord JSON string (`<= 65,536 B`).
        let quotes = (MAX_FRAME_BYTES - 10 - base_len) / 4;
        let inbound = make_env("\"".repeat(quotes));
        let inbound_len = Envelope::Publish(inbound.clone()).encoded_body_len().unwrap();
        assert!(inbound.payload.len() <= crate::fed::MAX_PAYLOAD_BYTES);
        assert!(inbound_len <= MAX_FRAME_BYTES && inbound_len + 60 > MAX_FRAME_BYTES);

        accept(&node, &inbound);
        assert_eq!(node.process_inbound_items().unwrap(), 1);
        // Stored locally in relay's Vault, but NOT enqueued to downstream (would exceed MAX_FRAME_BYTES).
        assert_eq!(node.inner.lock().unwrap().vault.state.items.len(), 1);
        let st = node.node.store.lock().unwrap();
        assert!(st.peek_queue("downstream").is_none());
        assert!(st.state.archive_work.is_empty());
        assert!(st.state.metrics.policy_rejected >= 1);
    }
}
