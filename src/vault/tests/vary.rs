use super::{sample_item, setup_vault};
use std::collections::BTreeMap;

#[test]
fn vary_wildcard_sensitive_and_no_header_leak_and_search_no_synthesis() {
    let (_dir, mut v, priv_a, _) = setup_vault("vary_hardening");

    let mut v_star = sample_item("/vary-star", "public, max-age=300");
    v_star.vary_headers = vec!["*".into()];

    let mut v_cookie = sample_item("/vary-cookie", "public, max-age=300");
    v_cookie.vary_headers = vec!["Cookie".into()];
    v_cookie.vary_values.insert("Cookie".into(), "session=supersecret".into());

    let mut v_auth = sample_item("/vary-auth", "public, max-age=300");
    v_auth.vary_headers = vec!["X-Theme, Authorization".into()];
    v_auth.vary_values.insert("X-Theme".into(), "dark".into());
    v_auth.vary_values.insert("Authorization".into(), "Bearer tok-secret".into());

    let mut v_undeclared = sample_item("/vary-undeclared", "public, max-age=300");
    v_undeclared.vary_headers = vec!["X-Theme".into()];
    v_undeclared.vary_values.insert("X-Theme".into(), "dark".into());
    v_undeclared.vary_values.insert("Accept-Language".into(), "en".into());

    let mut v_theme = sample_item("/vary-theme", "public, max-age=300");
    v_theme.vary_headers = vec!["X-Theme".into()];
    v_theme.vary_values.insert("X-Theme".into(), "dark".into());

    let plain = sample_item("/plain", "public, max-age=300");

    let b1 = super::signed_earth_bundle(
        &priv_a,
        "b-vary",
        1,
        1000,
        2000,
        vec![v_star, v_cookie, v_auth, v_undeclared, v_theme, plain],
    );

    let rep = v.ingest_bundle(b1, 1010, 5).unwrap();
    assert_eq!(rep.stored_paths, vec!["/vary-theme", "/plain"]);
    assert_eq!(rep.skipped.len(), 4);
    // Ensure no sensitive header names or values leaked into skipped reasons
    let rep_json = serde_json::to_string(&rep).unwrap();
    assert!(!rep_json.contains("supersecret"));
    assert!(!rep_json.contains("tok-secret"));
    assert!(!rep_json.contains("Cookie"));
    assert!(!rep_json.contains("Authorization"));

    // Mismatch must not print header values (including sensitive request headers)
    let mut req = BTreeMap::new();
    req.insert("X-Theme".into(), "light-secret-val".into());
    req.insert("Authorization".into(), "Bearer do-not-print".into());
    let q_bad = v.query("earth.test", "/vary-theme", "mars-region", 1020, 5, &req);
    assert_eq!(q_bad.status, "vary_mismatch");
    let reason = q_bad.reason.unwrap_or_default();
    assert!(!reason.contains("light-secret-val"));
    assert!(!reason.contains("dark"));
    assert!(!reason.contains("do-not-print"));

    // Duplicate case-variant request headers fail closed
    let mut dup_req = BTreeMap::new();
    dup_req.insert("X-Theme".into(), "dark".into());
    dup_req.insert("x-theme".into(), "dark".into());
    assert_eq!(
        v.query("earth.test", "/vary-theme", "mars-region", 1020, 5, &dup_req).status,
        "vary_mismatch"
    );

    // Exact X-Theme match succeeds
    let mut ok_req = BTreeMap::new();
    ok_req.insert("x-theme".into(), "dark".into());
    assert!(v.query("earth.test", "/vary-theme", "mars-region", 1020, 5, &ok_req).allowed);

    // Search must NOT synthesize Vary values: returns /plain, never /vary-theme
    let hits = v.search("Synthetic", "mars-region", 1020, 5);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "/plain");
}
