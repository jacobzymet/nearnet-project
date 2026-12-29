use super::setup_vault;
use crate::vault::model::*;
use crate::vault::policy::canonical_item_key;

#[test]
fn key_isolation_and_boundary_aware_conservative_acls() {
    let (_dir, mut v, _, _) = setup_vault("acl_and_keys");

    // Bijective keys prevent ambiguity and reject invalid origins/paths
    assert!(canonical_item_key("earth.test/a", "/b").is_err());
    assert!(canonical_item_key("earth.test", "relative").is_err());
    assert!(canonical_item_key("earth.test", "/docs/../staged").is_err());
    assert!(canonical_item_key("earth.test", "/docs//staged").is_err());
    assert!(canonical_item_key("earth.test", "/docs/%2e%2e/staged").is_err());
    assert_ne!(
        canonical_item_key("earth.test", "/a").unwrap(),
        canonical_item_key("earth.testa", "/").unwrap()
    );

    // Boundary-aware prefix: deny /staged must NOT deny /staged-public or /staged2
    v.set_acl(AclRule {
        origin: "earth.test".into(),
        path_prefix: "/staged".into(),
        audience: "mars-region".into(),
        reach: true,
        store: true,
        serve: false,
        forward: true,
    })
    .unwrap();
    assert!(!v.check_acl(AclOp::Serve, "earth.test", "/staged", "mars-region"));
    assert!(!v.check_acl(AclOp::Serve, "earth.test", "/staged/doc", "mars-region"));
    assert!(v.check_acl(AclOp::Serve, "earth.test", "/staged-public", "mars-region"));
    assert!(v.check_acl(AclOp::Serve, "earth.test", "/staged2", "mars-region"));

    // Conservative intersection on incomparable rules:
    // (earth.test, /, mars-region) allows serve, while (earth.test, /restricted, *) denies serve.
    // Neither dominates the other -> conservative intersection MUST deny!
    v.set_acl(AclRule {
        origin: "earth.test".into(),
        path_prefix: "/restricted".into(),
        audience: "*".into(),
        reach: true,
        store: true,
        serve: false,
        forward: true,
    })
    .unwrap();
    assert!(!v.check_acl(AclOp::Serve, "earth.test", "/restricted", "mars-region"));
    assert!(!v.check_acl(AclOp::Serve, "earth.test", "/restricted/file", "mars-region"));
    // Separate reach vs serve preserved
    assert!(v.check_acl(AclOp::Reach, "earth.test", "/restricted/file", "mars-region"));
}

#[test]
fn acl_path_prefix_rejects_empty_segments_and_preserves_existing_rules() {
    use crate::vault::policy::normalize_acl_path_prefix;

    assert_eq!(normalize_acl_path_prefix("/"), Ok("/".into()));
    assert_eq!(normalize_acl_path_prefix("/staged/"), Ok("/staged".into()));
    assert_eq!(normalize_acl_path_prefix("/staged/docs/"), Ok("/staged/docs".into()));
    for bad in ["//", "///", "/staged//", "/a//b", "/a//b/", ""] {
        assert_eq!(
            normalize_acl_path_prefix(bad),
            Err("invalid_path"),
            "expected reject for {bad}"
        );
    }

    let (_dir, mut v, _, _) = setup_vault("acl_ambiguous_prefix");
    assert!(v.check_acl(AclOp::Serve, "earth.test", "/doc", "mars-region"));
    let before = v.state.acls.clone();

    let err = v
        .set_acl(AclRule {
            origin: "earth.test".into(),
            path_prefix: "//".into(),
            audience: "mars-region".into(),
            reach: false,
            store: false,
            serve: false,
            forward: false,
        })
        .unwrap_err();
    assert!(err.to_string().contains("invalid_path"));
    assert_eq!(v.state.acls, before);
    assert!(v.check_acl(AclOp::Serve, "earth.test", "/doc", "mars-region"));
}
