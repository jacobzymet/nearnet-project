use super::{sample_item, setup_vault};
use crate::vault::policy::{parse_cc_directive_names, parse_shared_cache_policy};
use std::collections::BTreeSet;

#[test]
fn cache_control_no_cache_max_age_and_s_maxage_hardening() {
    let (_dir, mut v, priv_a, _) = setup_vault("cc_hardening");

    let b1 = super::signed_earth_bundle(
        &priv_a,
        "b-cc",
        1,
        1000,
        2000,
        vec![
            sample_item("/nocache", "public, no-cache, max-age=300"),
            sample_item("/nocache-field", "public, no-cache=\"Set-Cookie\", max-age=300"),
            sample_item("/zero-ma", "public, max-age=0"),
            sample_item("/zero-sma", "public, max-age=300, s-maxage=0"),
            sample_item("/missing-ma", "public"),
            sample_item("/bad-ma", "public, max-age=abc"),
            sample_item("/expired-on-ingest", "public, max-age=5"),
            sample_item("/short-sma", "public, max-age=600, s-maxage=120"),
            sample_item("/cdn-sma", "public, max-age=0, s-maxage=200"),
            sample_item("/dup-ma", "public, max-age=500, max-age=100"),
        ],
    );

    let rep = v.ingest_bundle(b1, 1010, 5).unwrap();
    assert_eq!(rep.stored_paths, vec!["/short-sma", "/cdn-sma", "/dup-ma"]);
    assert_eq!(rep.skipped.len(), 7);

    // /short-sma expires at 1000 + 120 = 1120 (s-maxage overrides max-age=600)
    assert!(super::mars_query(&v, "/short-sma", 1100, 5).allowed);
    assert_eq!(super::mars_query(&v, "/short-sma", 1116, 5).status, "uncertain_clock");
    assert_eq!(super::mars_query(&v, "/short-sma", 1120, 5).status, "expired");

    // /cdn-sma uses s-maxage=200 (overrides max-age=0 for shared cache)
    assert!(super::mars_query(&v, "/cdn-sma", 1150, 5).allowed);
    assert_eq!(super::mars_query(&v, "/cdn-sma", 1200, 5).status, "expired");

    // /dup-ma conservatively took min(500, 100) = 100 -> expires at 1100
    assert!(super::mars_query(&v, "/dup-ma", 1090, 5).allowed);
    assert_eq!(super::mars_query(&v, "/dup-ma", 1100, 5).status, "expired");
}

#[test]
fn quoted_commas_in_cache_control_are_not_treated_as_directive_boundaries() {
    let names =
        parse_cc_directive_names("public, no-cache=\"Set-Cookie, X-Note\", max-age=60").unwrap();
    assert_eq!(
        names,
        BTreeSet::from(["max-age".to_string(), "no-cache".to_string(), "public".to_string()])
    );
    assert_eq!(
        parse_shared_cache_policy("public, no-cache=\"Set-Cookie, X-Note\", max-age=60")
            .unwrap_err(),
        "cache_control_no_cache"
    );

    // Words inside a quoted parameter value are not directives.
    let names =
        parse_cc_directive_names("public, max-age=60, ext=\"a, private, no-store\"").unwrap();
    assert!(names.contains("public"));
    assert!(names.contains("max-age"));
    assert!(names.contains("ext"));
    assert!(!names.contains("private"));
    assert!(!names.contains("no-store"));

    // Unclosed quoting still fails closed.
    assert!(parse_cc_directive_names("public, max-age=\"60").is_err());
}
