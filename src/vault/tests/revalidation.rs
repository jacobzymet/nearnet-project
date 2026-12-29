use super::{sample_item, setup_vault};
use crate::vault::query::RevalidateRequest;
use crate::vault::store::Vault;

fn not_modified(now: u64, new_expires_at: u64) -> RevalidateRequest<'static> {
    RevalidateRequest {
        origin: "earth.test",
        path: "/doc",
        status_code: 304,
        new_etag: Some("\"v1\"".into()),
        new_expires_at,
        new_body_utf8: None,
        cache_control: "public, max-age=100",
        vary: "",
        now,
    }
}

#[test]
fn revalidation_304_capped_at_signed_grant_and_200_rejected() {
    let (dir, mut v, priv_a, _) = setup_vault("reval_hardening");

    let b1 = super::signed_earth_bundle(
        &priv_a,
        "b-reval",
        1,
        1000,
        1500,
        vec![sample_item("/doc", "public, max-age=100")],
    );
    v.ingest_bundle(b1.clone(), 1010, 5).unwrap();

    // Status 200 cannot replace signed body without fresh signed grant
    assert!(
        v.revalidate(RevalidateRequest {
            status_code: 200,
            new_etag: Some("\"v2\"".into()),
            new_body_utf8: Some("tampered-body".into()),
            ..not_modified(1110, 1400)
        })
        .unwrap_err()
        .to_string()
        .contains("unsigned_body_replacement_denied")
    );

    // Status 304 with mismatched ETag is rejected
    assert!(
        v.revalidate(RevalidateRequest {
            new_etag: Some("\"wrong\"".into()),
            ..not_modified(1110, 1400)
        })
        .unwrap_err()
        .to_string()
        .contains("etag_mismatch")
    );

    // Status 304 with matching ETag within original grant succeeds, capped at signed expires_at=1500
    let updated = v.revalidate(not_modified(1110, 9999)).unwrap();
    assert_eq!(updated.expires_at, 1500);
    assert_eq!(updated.revalidated_at, Some(1110));

    // Freshness refreshed to 1110 + 100 = 1210 (still <= 1500)
    assert!(super::mars_query(&v, "/doc", 1150, 5).allowed);
    assert_eq!(super::mars_query(&v, "/doc", 1210, 5).status, "expired");

    // Status 304 AFTER original signed expiration (now=1500) is rejected!
    assert!(
        v.revalidate(not_modified(1500, 1900)).unwrap_err().to_string().contains("grant_expired")
    );

    // A changed selector invalidates an otherwise fresh item on disk.
    assert!(
        v.revalidate(RevalidateRequest { vary: "Accept", ..not_modified(1150, 1400) })
            .unwrap_err()
            .to_string()
            .contains("revalidation_policy_changed")
    );
    let mut reopened = Vault::open(&dir).unwrap();
    assert!(!super::mars_query(&reopened, "/doc", 1151, 0).allowed);
    assert!(
        reopened.ingest_bundle(b1, 1151, 0).unwrap_err().to_string().contains("replay_rejected")
    );
}

#[test]
fn repeated_304_revalidation_refreshes_http_expiry_until_signed_grant() {
    let (_dir, mut v, priv_a, _) = setup_vault("reval_repeat");

    let b1 = super::signed_earth_bundle(
        &priv_a,
        "b-reval-repeat",
        1,
        1000,
        1500,
        vec![sample_item("/doc", "public, max-age=100")],
    );
    v.ingest_bundle(b1, 1010, 5).unwrap();

    let revalidate = |v: &mut Vault, now: u64, new_expires_at: u64| {
        v.revalidate(not_modified(now, new_expires_at))
    };

    // First 304 supplies a realistic HTTP expiry (1210) below the signed grant (1500).
    let first = revalidate(&mut v, 1110, 1210).unwrap();
    assert_eq!(first.expires_at, 1210);
    assert_eq!(first.grant_expires_at, Some(1500));
    assert_eq!(first.grant_expiry(), 1500);

    // A later 304 after the previous HTTP expiry, still inside the signed grant, extends freshness.
    let second = revalidate(&mut v, 1205, 1305).unwrap();
    assert_eq!(second.expires_at, 1305);
    assert_eq!(second.grant_expiry(), 1500);
    assert!(super::mars_query(&v, "/doc", 1290, 5).allowed);
    assert_eq!(super::mars_query(&v, "/doc", 1306, 5).status, "expired");

    // A 304 cannot extend HTTP freshness beyond the immutable signed grant.
    let capped = revalidate(&mut v, 1300, 9999).unwrap();
    assert_eq!(capped.expires_at, 1500);
    assert_eq!(capped.grant_expiry(), 1500);
    assert!(revalidate(&mut v, 1500, 1900).unwrap_err().to_string().contains("grant_expired"));
}

#[test]
fn revalidation_304_rejects_empty_etags() {
    let (_dir, mut v, priv_a, _) = setup_vault("reval_empty_etag");

    let mut item = sample_item("/doc", "public, max-age=100");
    item.etag = Some(String::new());
    let b1 = super::signed_earth_bundle(&priv_a, "b-empty-etag", 1, 1000, 1500, vec![item]);
    v.ingest_bundle(b1, 1010, 5).unwrap();

    for candidate in [Some(String::new()), Some("   ".into()), None] {
        let err = v
            .revalidate(RevalidateRequest { new_etag: candidate, ..not_modified(1110, 1400) })
            .unwrap_err();
        assert!(err.to_string().contains("etag_mismatch"), "unexpected error: {err}");
    }
}
