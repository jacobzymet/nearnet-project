use super::{sample_item, setup_vault};
use crate::vault::policy::canonical_item_key;
use crate::vault::storage::database_path;
use std::fs;

#[test]
fn private_principal_never_retained_and_clock_uncertainty_before_issued_at() {
    let (dir, mut v, priv_a, _) = setup_vault("priv_and_clock");

    // Item marked public, max-age=300 BUT carrying private_principal MUST be rejected!
    let mut leaky = sample_item("/leaky", "public, max-age=300");
    leaky.private_principal = Some("private-user-principal".into());
    leaky.body_utf8 = Some("SECRET_PRINCIPAL_BODY".into());

    let b1 = super::signed_earth_bundle(
        &priv_a,
        "b-pc",
        1,
        1000,
        2000,
        vec![leaky, sample_item("/ok", "public, max-age=600")],
    );
    let rep = v.ingest_bundle(b1, 1000, 5).unwrap();
    assert_eq!(rep.stored_paths, vec!["/ok"]);
    assert_eq!(rep.skipped.len(), 1);
    assert_eq!(rep.skipped[0].reason, "private_principal_denied");

    let disk = fs::read(database_path(&dir)).unwrap();
    let disk = String::from_utf8_lossy(&disk);
    assert!(!disk.contains("private-user-principal"));
    assert!(!disk.contains("SECRET_PRINCIPAL_BODY"));

    // Clock uncertainty before issued_at (issued_at = 1000, uncertainty = 10):
    // True time could be before 1000 whenever now < 1010 -> MUST fail closed!
    assert_eq!(super::mars_query(&v, "/ok", 995, 10).status, "uncertain_clock");
    assert_eq!(super::mars_query(&v, "/ok", 1000, 10).status, "uncertain_clock");
    assert_eq!(super::mars_query(&v, "/ok", 1009, 10).status, "uncertain_clock");
    assert!(super::mars_query(&v, "/ok", 1010, 10).allowed);

    // Underflow guard: issued_at = 0, now = 3, uncertainty = 5 -> still uncertain_clock!
    let key = canonical_item_key("earth.test", "/ok").unwrap();
    v.state.items.get_mut(&key).unwrap().issued_at = 0;
    assert_eq!(super::mars_query(&v, "/ok", 3, 5).status, "uncertain_clock");
}
