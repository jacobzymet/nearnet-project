use super::sample_item;
use crate::test_util::TestDir;
use crate::vault::actions::{ActionCreateRequest, ActionTransitionRequest};
use crate::vault::crypto::generate_keypair_hex;
use crate::vault::model::*;
use crate::vault::query::RevalidateRequest;
use crate::vault::store::Vault;
use std::collections::BTreeMap;

#[test]
fn publisher_authority_expiry_revocation_replay_restart_clock_acl_cache_actions() {
    let dir = TestDir::new("full");
    let (priv_a, pub_a) = generate_keypair_hex().unwrap();
    let (priv_rogue, pub_rogue) = generate_keypair_hex().unwrap();

    let mut v = Vault::open(&dir).unwrap();
    v.add_publisher("pub-earth".into(), pub_a, vec!["earth.test".into()]).unwrap();
    v.add_publisher("pub-rogue".into(), pub_rogue, vec!["other.test".into()]).unwrap();

    // Distinct reach/store/serve/forward ACLs
    v.set_acl(AclRule {
        origin: "earth.test".into(),
        path_prefix: "/".into(),
        audience: "mars-region".into(),
        reach: true,
        store: true,
        serve: true,
        forward: true,
    })
    .unwrap();
    v.set_acl(AclRule {
        origin: "earth.test".into(),
        path_prefix: "/staged".into(),
        audience: "mars-region".into(),
        reach: true,
        store: true,
        serve: false, // Can store, cannot serve!
        forward: true,
    })
    .unwrap();
    v.set_acl(AclRule {
        origin: "global.test".into(),
        path_prefix: "/".into(),
        audience: "*".into(),
        reach: true,
        store: false, // Global no-mirror
        serve: false,
        forward: true,
    })
    .unwrap();
    v.set_acl(AclRule {
        origin: "earth-only.test".into(),
        path_prefix: "/".into(),
        audience: "*".into(),
        reach: false,
        store: false,
        serve: false,
        forward: false,
    })
    .unwrap();

    assert!(v.check_acl(AclOp::Reach, "global.test", "/", "mars-region"));
    assert!(!v.check_acl(AclOp::Store, "global.test", "/", "mars-region"));
    assert!(!v.check_acl(AclOp::Reach, "earth-only.test", "/", "mars-region"));
    assert!(v.check_acl(AclOp::Store, "earth.test", "/staged", "mars-region"));
    assert!(!v.check_acl(AclOp::Serve, "earth.test", "/staged", "mars-region"));

    // Unauthorized publisher for earth.test rejected
    let rogue_bundle = Vault::sign_bundle(
        BundlePayload {
            bundle_id: "b-rogue".into(),
            origin: "earth.test".into(),
            publisher_id: "pub-rogue".into(),
            version: 1,
            issued_at: 1000,
            expires_at: 2000,
            audience: "mars-region".into(),
            items: vec![sample_item("/doc", "public, max-age=300")],
        },
        &priv_rogue,
    )
    .unwrap();
    assert!(
        v.ingest_bundle(rogue_bundle, 1010, 5)
            .unwrap_err()
            .to_string()
            .contains("unauthorized_publisher_origin")
    );

    // Tampered signature rejected
    let mut tampered = super::signed_earth_bundle(
        &priv_a,
        "b-tamper",
        1,
        1000,
        2000,
        vec![sample_item("/doc", "public, max-age=300")],
    );
    tampered.payload.expires_at = 9999;
    assert!(
        v.ingest_bundle(tampered, 1010, 5).unwrap_err().to_string().contains("invalid_signature")
    );

    // Valid bundle v1 with no-store, private, online-only, Vary, and staged items
    let mut vary_item = sample_item("/variant", "public, max-age=300");
    vary_item.vary_headers = vec!["X-Theme".into()];
    vary_item.vary_values.insert("X-Theme".into(), "dark".into());

    let mut online_item = sample_item("/live-only", "public, max-age=60");
    online_item.online_only = true;

    let b1 = super::signed_earth_bundle(
        &priv_a,
        "b-v1",
        1,
        1000,
        1600,
        vec![
            sample_item("/reference", "public, max-age=300"),
            sample_item("/staged", "public, max-age=600"),
            sample_item("/nostore", "no-store"),
            sample_item("/priv", "private, max-age=60"),
            online_item,
            vary_item,
        ],
    );
    let rep = v.ingest_bundle(b1.clone(), 1010, 5).unwrap();
    assert_eq!(rep.stored_paths, vec!["/reference", "/staged", "/variant"]);
    assert_eq!(rep.skipped.len(), 3);

    // Serve ACL blocks /staged even though stored
    let q_staged = super::mars_query(&v, "/staged", 1020, 5);
    assert_eq!(q_staged.status, "acl_serve_denied");

    // Hit for /reference
    let q_hit = super::mars_query(&v, "/reference", 1020, 5);
    assert!(q_hit.allowed);
    assert_eq!(q_hit.age_s, Some(20));

    // Vary match vs mismatch (X-Theme preserved)
    let mut h_ok = BTreeMap::new();
    h_ok.insert("X-Theme".into(), "dark".into());
    assert!(v.query("earth.test", "/variant", "mars-region", 1020, 5, &h_ok).allowed);
    let mut h_bad = BTreeMap::new();
    h_bad.insert("X-Theme".into(), "light".into());
    assert_eq!(
        v.query("earth.test", "/variant", "mars-region", 1020, 5, &h_bad).status,
        "vary_mismatch"
    );

    // Uncertain clock near max-age expiry (1000 + 300 = 1300)
    let q_unc = super::mars_query(&v, "/reference", 1292, 10);
    assert_eq!(q_unc.status, "uncertain_clock");

    // HTTP max-age expiry during isolation (1305 >= 1300, still inside signed grant 1600)
    let q_exp = super::mars_query(&v, "/reference", 1305, 5);
    assert_eq!(q_exp.status, "expired");

    // Same-ETag 304 within original signed grant refreshes freshness, capped at signed expiry (1600)
    let reval_item = v
        .revalidate(RevalidateRequest {
            origin: "earth.test",
            path: "/reference",
            status_code: 304,
            new_etag: Some("\"v1\"".into()),
            new_expires_at: 2200,
            new_body_utf8: None,
            cache_control: "public, max-age=300",
            vary: "",
            now: 1310,
        })
        .unwrap();
    assert_eq!(reval_item.expires_at, 1600);
    let q_reval = super::mars_query(&v, "/reference", 1320, 5);
    assert!(q_reval.allowed);
    assert_eq!(q_reval.age_s, Some(10));
    assert_eq!(q_reval.expires_at, Some(1600));

    // Revocation before expiry
    let rev = Vault::sign_revocation(
        RevocationPayload {
            revocation_id: "rev-1".into(),
            origin: "earth.test".into(),
            publisher_id: "pub-earth".into(),
            seq: 1,
            issued_at: 1325,
            revoke_bundle_id: Some("b-v1".into()),
            revoke_path: None,
            revoke_before_version: None,
            reason: "errata-recall".into(),
        },
        &priv_a,
    )
    .unwrap();
    v.apply_revocation(rev).unwrap();
    let q_rev = super::mars_query(&v, "/reference", 1330, 5);
    assert_eq!(q_rev.status, "revoked");

    // Ingest v2, then simulate restart & reconnect, then attempt older replay (v1)
    let b2 = super::signed_earth_bundle(
        &priv_a,
        "b-v2",
        2,
        1330,
        2600,
        vec![sample_item("/reference", "public, max-age=900")],
    );
    v.ingest_bundle(b2, 1335, 5).unwrap();

    // Action persistence across restart: Queued -> InFlight -> Uncertain -> Confirmed (deduplicated)
    v.action_create(ActionCreateRequest {
        action_id: "act-1".into(),
        origin: "earth.test".into(),
        path: "/api/actions".into(),
        payload: serde_json::json!({"item":"config-entry","qty":2}),
        expected_revision: Some(1),
        now: 1340,
        note: None,
    })
    .unwrap();
    v.action_transition(
        "act-1",
        ActionTransitionRequest {
            next: ActionStatus::InFlight,
            now: 1341,
            note: "sent".into(),
            commit_seq: None,
            committed_revision: None,
            deduplicated: false,
            conflict_reason: None,
        },
    )
    .unwrap();
    v.action_transition(
        "act-1",
        ActionTransitionRequest {
            next: ActionStatus::Uncertain,
            now: 1342,
            note: "ack dropped".into(),
            commit_seq: None,
            committed_revision: None,
            deduplicated: false,
            conflict_reason: None,
        },
    )
    .unwrap();

    drop(v); // Simulate process restart!
    let mut v2 = Vault::open(&dir).unwrap();

    // Replay of v1 MUST be rejected after restart!
    assert!(v2.ingest_bundle(b1, 1350, 5).unwrap_err().to_string().contains("replay_rejected"));
    // Reconcile uncertain action without duplicate
    let rec = v2
        .action_transition(
            "act-1",
            ActionTransitionRequest {
                next: ActionStatus::Confirmed,
                now: 1355,
                note: "reconciled via idempotency key".into(),
                commit_seq: Some(1),
                committed_revision: Some(2),
                deduplicated: true,
                conflict_reason: None,
            },
        )
        .unwrap();
    assert_eq!(rec.status, ActionStatus::Confirmed);
    assert!(rec.deduplicated);
}
