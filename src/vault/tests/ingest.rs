use super::{sample_item, setup_vault, sign_test_bundle};
use crate::test_util::TestDir;
use crate::vault::store::Vault;
use std::fs;

#[test]
fn restrictive_update_evicts_older_copy_and_prevents_old_policy_restoration() {
    let (_dir, mut v, priv_a, _) = setup_vault("restrictive_update");

    let b1 = super::signed_earth_bundle(
        &priv_a,
        "b-v1",
        1,
        1000,
        2000,
        vec![
            sample_item("/doc-a", "public, max-age=600"),
            sample_item("/doc-b", "public, max-age=600"),
        ],
    );
    v.ingest_bundle(b1.clone(), 1010, 5).unwrap();
    assert!(super::mars_query(&v, "/doc-a", 1020, 5).allowed);
    assert!(super::mars_query(&v, "/doc-b", 1020, 5).allowed);

    // Restrictive-only update v2 marks /doc-a as no-store -> MUST evict old /doc-a and advance watermark!
    let b2 = super::signed_earth_bundle(
        &priv_a,
        "b-v2",
        2,
        1020,
        2000,
        vec![sample_item("/doc-a", "no-store")],
    );
    let rep2 = v.ingest_bundle(b2, 1025, 5).unwrap();
    assert!(rep2.stored_paths.is_empty());
    assert_eq!(rep2.skipped.len(), 1);
    assert_eq!(super::mars_query(&v, "/doc-a", 1030, 5).status, "miss");
    // /doc-b remains unaffected
    assert!(super::mars_query(&v, "/doc-b", 1030, 5).allowed);

    // Older bundle v1 MUST NOT restore /doc-a!
    assert!(v.ingest_bundle(b1, 1035, 5).unwrap_err().to_string().contains("replay_rejected"));
    assert_eq!(super::mars_query(&v, "/doc-a", 1040, 5).status, "miss");
}

#[test]
fn delayed_bundles_advance_independent_paths_and_only_complete_exports_forward() {
    let (dir, mut vault, key, _) = setup_vault("independent_bundle_order");
    let cache = "public, max-age=600";
    let current = sign_test_bundle(
        &key,
        "earth.test",
        "mars-region",
        5,
        vec![sample_item("/advanced", cache)],
    );
    vault.ingest_bundle(current.clone(), 1010, 0).unwrap();
    assert!(vault.permits_bundle(current.clone(), 1011, true));
    let mut alternate = current.payload;
    alternate.items[0].body_utf8 = Some("different signed body".into());
    assert!(!vault.permits_bundle(Vault::sign_bundle(alternate, &key).unwrap(), 1011, true));

    let delayed = sign_test_bundle(
        &key,
        "EARTH.TEST",
        "mars-region",
        3,
        vec![sample_item("/advanced", cache), sample_item("/delayed", cache)],
    );
    assert!(vault.permits_bundle(delayed.clone(), 1011, false));
    let mut unsafe_delay = delayed.payload.clone();
    unsafe_delay.items[0].vary_headers = vec!["Cookie".into()];
    unsafe_delay.items[0].vary_values.insert("Cookie".into(), "sensitive-value".into());
    assert!(!vault.permits_bundle(Vault::sign_bundle(unsafe_delay, &key).unwrap(), 1011, false));
    let report = vault.ingest_bundle(delayed.clone(), 1011, 0).unwrap();
    assert_eq!(report.stored_paths, ["/delayed"]);
    assert_eq!(report.skipped[0].path, "/advanced");
    assert_eq!(report.skipped[0].reason, "replay_rejected");
    assert!(!vault.permits_bundle(delayed.clone(), 1011, true));

    let stale_restriction = sign_test_bundle(
        &key,
        "earth.test",
        "mars-region",
        4,
        vec![sample_item("/advanced", "no-store")],
    );
    assert!(
        vault
            .ingest_bundle(stale_restriction, 1011, 0)
            .unwrap_err()
            .to_string()
            .contains("replay_rejected")
    );
    drop(vault);

    let mut vault = Vault::open(&dir).unwrap();
    assert_eq!(vault.state.max_bundle_version["earth.test"], 5);
    assert_eq!(vault.state.max_path_version["earth.test"]["/advanced"], 5);
    assert_eq!(vault.state.max_path_version["earth.test"]["/delayed"], 3);
    assert!(
        vault.ingest_bundle(delayed, 1012, 0).unwrap_err().to_string().contains("replay_rejected")
    );
    let independent = sign_test_bundle(
        &key,
        "earth.test",
        "mars-region",
        2,
        vec![sample_item("/independent", cache)],
    );
    vault.ingest_bundle(independent.clone(), 1012, 0).unwrap();
    assert!(vault.permits_bundle(independent, 1012, true));
}

#[test]
fn restrictive_first_observation_fences_only_its_path_across_restart() {
    let (dir, mut vault, key, _) = setup_vault("first_restriction");
    let sign = |version, items| sign_test_bundle(&key, "earth.test", "mars-region", version, items);
    let mut restricted = sample_item("/withdrawn", "no-store");
    restricted.body_utf8 = Some("UNSTORABLE_REPRESENTATION".into());
    assert!(
        vault
            .ingest_bundle(sign(2, vec![restricted]), 1010, 0)
            .unwrap_err()
            .to_string()
            .contains("no_items_stored")
    );
    drop(vault);

    let mut vault = Vault::open(&dir).unwrap();
    assert!(vault.state.items.is_empty());
    assert_eq!(vault.state.max_path_version["earth.test"]["/withdrawn"], 2);
    let restore = sign(1, vec![sample_item("/withdrawn", "public, max-age=600")]);
    assert!(
        vault.ingest_bundle(restore, 1010, 0).unwrap_err().to_string().contains("replay_rejected")
    );
    let old_independent = sign(1, vec![sample_item("/independent", "public, max-age=600")]);
    vault.ingest_bundle(old_independent, 1010, 0).unwrap();
    let replacement = sign(3, vec![sample_item("/withdrawn", "public, max-age=600")]);
    vault.ingest_bundle(replacement, 1010, 0).unwrap();
}

#[test]
fn upgraded_origin_watermark_fences_legacy_paths_without_advancing_with_new_bundles() {
    let (_policy_dir, vault, key, _) = setup_vault("legacy_origin_policy");
    let mut legacy_state = serde_json::to_value(&vault.state).unwrap();
    drop(vault);

    legacy_state.as_object_mut().unwrap().remove("max_path_version");
    legacy_state.as_object_mut().unwrap().remove("legacy_bundle_version_floor");
    legacy_state["max_bundle_version"] = serde_json::json!({"EARTH.TEST": 7});
    let dir = TestDir::new("legacy_origin_floor");
    fs::write(dir.join("vault_state.json"), serde_json::to_vec(&legacy_state).unwrap()).unwrap();

    let sign = |version, path| {
        sign_test_bundle(
            &key,
            "earth.test",
            "mars-region",
            version,
            vec![sample_item(path, "public, max-age=600")],
        )
    };
    let mut vault = Vault::open(&dir).unwrap();
    vault.ingest_bundle(sign(9, "/new"), 1010, 0).unwrap();
    drop(vault);

    let mut vault = Vault::open(&dir).unwrap();
    assert!(
        vault
            .ingest_bundle(sign(7, "/legacy-eviction"), 1011, 0)
            .unwrap_err()
            .to_string()
            .contains("replay_rejected")
    );
    vault.ingest_bundle(sign(8, "/independent"), 1011, 0).unwrap();
    assert_eq!(vault.state.max_bundle_version["earth.test"], 9);
}

#[test]
fn acl_denied_audience_cannot_advance_another_audiences_path() {
    let (_dir, mut vault, key, _) = setup_vault("denied_bundle_audience");
    let cache = "public, max-age=600";
    let current = sign_test_bundle(
        &key,
        "earth.test",
        "mars-region",
        1,
        vec![sample_item("/visible", cache)],
    );
    vault.ingest_bundle(current, 1010, 0).unwrap();

    let denied = sign_test_bundle(
        &key,
        "earth.test",
        "venus-region",
        8,
        vec![sample_item("/visible", "no-store"), sample_item("/unseen", cache)],
    );
    assert!(
        vault.ingest_bundle(denied, 1010, 0).unwrap_err().to_string().contains("acl_reach_denied")
    );
    assert!(super::mars_query(&vault, "/visible", 1010, 0).allowed);

    let legitimate = sign_test_bundle(
        &key,
        "earth.test",
        "mars-region",
        2,
        vec![sample_item("/visible", cache), sample_item("/unseen", cache)],
    );
    assert_eq!(vault.ingest_bundle(legitimate, 1010, 0).unwrap().stored_paths.len(), 2);
}

#[test]
fn empty_bundle_is_rejected_with_no_items_stored() {
    use crate::vault::error::VaultErrorKind;

    let (_dir, mut vault, key, _) = setup_vault("empty_bundle_rejected");
    let empty = sign_test_bundle(&key, "earth.test", "mars-region", 1, vec![]);
    let err = vault.ingest_bundle(empty, 1010, 0).unwrap_err();
    assert_eq!(err.kind(), VaultErrorKind::NoItemsStored);
    assert!(err.to_string().contains("no_items_stored"), "{err}");
    assert!(vault.state.items.is_empty());
    assert!(vault.state.max_bundle_version.is_empty());
    assert!(vault.state.max_path_version.is_empty());
}
