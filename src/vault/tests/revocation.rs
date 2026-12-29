use super::{sample_item, setup_vault};
use crate::vault::model::*;
use crate::vault::storage::database_path;
use crate::vault::store::Vault;
use std::fs;

#[test]
fn out_of_order_earlier_revocation_accepted_and_revoked_content_redacted() {
    let (dir, mut v, priv_a, _) = setup_vault("ooo_revocation");

    let mut secret_doc = sample_item("/recalled", "public, max-age=600");
    secret_doc.body_utf8 = Some("SENSITIVE_RECALLED_BODY_XYZ".into());
    secret_doc.title = "Recalled Title XYZ".into();

    let b1 = super::signed_earth_bundle(
        &priv_a,
        "b-v1",
        1,
        1000,
        2000,
        vec![secret_doc, sample_item("/keep", "public, max-age=600")],
    );
    v.ingest_bundle(b1, 1010, 5).unwrap();

    // Newer unrelated revocation (seq=2) arrives FIRST
    let rev2 = Vault::sign_revocation(
        RevocationPayload {
            revocation_id: "rev-2".into(),
            origin: "earth.test".into(),
            publisher_id: "pub-earth".into(),
            seq: 2,
            issued_at: 1030,
            revoke_bundle_id: Some("unrelated-bundle".into()),
            revoke_path: None,
            revoke_before_version: None,
            reason: "unrelated".into(),
        },
        &priv_a,
    )
    .unwrap();
    v.apply_revocation(rev2.clone()).unwrap();

    // Earlier revocation (seq=1) for /recalled arrives LATER -> MUST BE ACCEPTED!
    let rev1 = Vault::sign_revocation(
        RevocationPayload {
            revocation_id: "rev-1".into(),
            origin: "earth.test".into(),
            publisher_id: "pub-earth".into(),
            seq: 1,
            issued_at: 1020,
            revoke_bundle_id: None,
            revoke_path: Some("/recalled".into()),
            revoke_before_version: None,
            reason: "delayed-recall".into(),
        },
        &priv_a,
    )
    .unwrap();
    v.apply_revocation(rev1.clone()).unwrap();

    // /recalled is revoked, and its payload is REDACTED on disk!
    let q_rev = super::mars_query(&v, "/recalled", 1040, 5);
    assert_eq!(q_rev.status, "revoked");
    assert!(q_rev.body_utf8.is_none());
    let disk = fs::read(database_path(&dir)).unwrap();
    let disk = String::from_utf8_lossy(&disk);
    assert!(!disk.contains("SENSITIVE_RECALLED_BODY_XYZ"));
    assert!(!disk.contains("Recalled Title XYZ"));

    // Exact replays of both rev-1 and rev-2 are rejected
    assert!(v.apply_revocation(rev1).unwrap_err().to_string().contains("replay_rejected"));
    assert!(v.apply_revocation(rev2).unwrap_err().to_string().contains("replay_rejected"));

    // Unrelated item /keep is still servable
    assert!(super::mars_query(&v, "/keep", 1040, 5).allowed);
}

#[test]
fn version_revocation_must_be_the_sole_target() {
    let (_dir, mut v, priv_a, _) = setup_vault("rev_target_validation");
    let payload =
        |bundle: Option<&str>, path: Option<&str>, before: Option<u64>| RevocationPayload {
            revocation_id: format!("rev-{bundle:?}-{path:?}-{before:?}"),
            origin: "earth.test".into(),
            publisher_id: "pub-earth".into(),
            seq: 1,
            issued_at: 1000,
            revoke_bundle_id: bundle.map(str::to_string),
            revoke_path: path.map(str::to_string),
            revoke_before_version: before,
            reason: "scope-test".into(),
        };

    // Bundle and path selectors may be combined as a union.
    let union = Vault::sign_revocation(payload(Some("b-1"), Some("/doc"), None), &priv_a).unwrap();
    v.apply_revocation(union).unwrap();

    // A version bound cannot be combined with another target or be zero.
    for bad in [
        payload(None, Some("/doc"), Some(5)),
        payload(Some("b-2"), None, Some(5)),
        payload(None, None, Some(0)),
        payload(None, None, None),
    ] {
        let signed = Vault::sign_revocation(bad, &priv_a).unwrap();
        let message = v.apply_revocation(signed).unwrap_err().to_string();
        assert!(
            message.contains("invalid_revocation_target")
                || message.contains("empty_revocation_target"),
            "{message}"
        );
    }

    // A standalone version bound is accepted and revokes earlier bundle versions on ingest.
    let mut before_payload = payload(None, None, Some(5));
    before_payload.seq = 2;
    let before = Vault::sign_revocation(before_payload, &priv_a).unwrap();
    v.apply_revocation(before).unwrap();
}

#[test]
fn revocation_size_limit_matches_20_byte_ordered_key_at_exact_boundary() {
    use crate::vault::error::VaultErrorKind;
    use crate::vault::storage::ORDERED_KEY_LEN;
    use crate::vault::store::MAX_REVOCATION_BYTES;

    let (_dir, mut v, priv_a, _) = setup_vault("rev_size_boundary");
    let make_exact = |target_json_len: usize, seq: u64| {
        let mut p = RevocationPayload {
            revocation_id: format!("rev-size-{seq}"),
            origin: "earth.test".into(),
            publisher_id: "pub-earth".into(),
            seq,
            issued_at: 1000,
            revoke_bundle_id: Some("b-1".into()),
            revoke_path: None,
            revoke_before_version: None,
            reason: String::new(),
        };
        let base_len = serde_json::to_vec(&p).unwrap().len();
        assert!(target_json_len >= base_len);
        p.reason = "a".repeat(target_json_len - base_len);
        assert_eq!(serde_json::to_vec(&p).unwrap().len(), target_json_len);
        Vault::sign_revocation(p, &priv_a).unwrap()
    };

    let max_payload_len = MAX_REVOCATION_BYTES - ORDERED_KEY_LEN;
    assert_eq!(max_payload_len, 16_364);

    // Exact maximum (16,364B JSON + 20B ordered_key == 16,384B) must pass validation and commit.
    let exact = make_exact(max_payload_len, 1);
    v.apply_revocation(exact).unwrap();

    // 16,365..=16,368 previously passed the +16 check and failed commit with vault_capacity;
    // they must now fail validation with InvalidRevocation (revocation_too_large).
    for (offset, seq) in [(1usize, 2u64), (4, 3), (5, 4)] {
        let oversized = make_exact(max_payload_len + offset, seq);
        let err = v.apply_revocation(oversized).unwrap_err();
        assert_eq!(err.kind(), VaultErrorKind::InvalidRevocation, "unexpected error: {err}");
        assert!(err.to_string().contains("revocation_too_large"), "{err}");
    }
}
