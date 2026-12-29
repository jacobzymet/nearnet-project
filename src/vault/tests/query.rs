use super::{sample_item, setup_vault};
use crate::vault::crypto::generate_keypair_hex;
use crate::vault::model::*;

#[test]
fn recheck_publisher_scope_key_and_store_reach_on_hits() {
    let (_dir, mut v, priv_a, pub_a) = setup_vault("recheck_hits");

    let b1 = super::signed_earth_bundle(
        &priv_a,
        "b-1",
        1,
        1000,
        2000,
        vec![sample_item("/reference", "public, max-age=600")],
    );
    v.ingest_bundle(b1, 1010, 5).unwrap();
    assert!(super::mars_query(&v, "/reference", 1020, 5).allowed);

    // 1. Deactivating publisher immediately denies hits
    v.state.publishers.get_mut("pub-earth").unwrap().active = false;
    assert_eq!(super::mars_query(&v, "/reference", 1020, 5).status, "publisher_denied");
    v.state.publishers.get_mut("pub-earth").unwrap().active = true;

    // 2. Removing origin from publisher scope denies hits
    v.state.publishers.get_mut("pub-earth").unwrap().allowed_origins.clear();
    assert_eq!(super::mars_query(&v, "/reference", 1020, 5).status, "publisher_denied");
    v.state.publishers.get_mut("pub-earth").unwrap().allowed_origins.insert("earth.test".into());

    // 3. Rotating publisher key invalidates items signed under old key fingerprint
    let (_, pub_new) = generate_keypair_hex().unwrap();
    v.add_publisher("pub-earth".into(), pub_new, vec!["earth.test".into()]).unwrap();
    assert_eq!(super::mars_query(&v, "/reference", 1020, 5).status, "publisher_denied");
    // Restore original key -> hit resumes
    v.add_publisher("pub-earth".into(), pub_a, vec!["earth.test".into()]).unwrap();
    assert!(super::mars_query(&v, "/reference", 1020, 5).allowed);

    // 4. Revoking Store ACL (even with Serve=true) denies hits
    v.set_acl(AclRule {
        origin: "earth.test".into(),
        path_prefix: "/".into(),
        audience: "mars-region".into(),
        reach: true,
        store: false,
        serve: true,
        forward: true,
    })
    .unwrap();
    assert_eq!(super::mars_query(&v, "/reference", 1020, 5).status, "acl_store_denied");

    // 5. Revoking Reach ACL (even with Store=true, Serve=true) denies hits
    v.set_acl(AclRule {
        origin: "earth.test".into(),
        path_prefix: "/".into(),
        audience: "mars-region".into(),
        reach: false,
        store: true,
        serve: true,
        forward: true,
    })
    .unwrap();
    assert_eq!(super::mars_query(&v, "/reference", 1020, 5).status, "acl_reach_denied");
}

#[test]
fn query_denials_keep_original_address_and_hide_cached_content() {
    let (_dir, mut vault, key, _) = setup_vault("query_address");
    let bundle = super::signed_earth_bundle(
        &key,
        "b",
        1,
        1000,
        2000,
        vec![sample_item("/doc", "public, max-age=60")],
    );
    vault.ingest_bundle(bundle, 1010, 0).unwrap();
    let query = |now| vault.query("EARTH.test", "/doc", "mars-region", now, 0, &Default::default());
    let hit = query(1059);
    assert!(hit.allowed);
    assert_eq!(hit.origin, "earth.test");
    let expired = query(1060);
    assert_eq!(expired.status, "expired");
    assert_eq!(expired.origin, "EARTH.test");
    assert!(!expired.allowed);
    assert!(expired.body_utf8.is_none() && expired.body_b64.is_none());
}
