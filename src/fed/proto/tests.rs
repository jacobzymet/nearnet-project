use super::*;

#[test]
fn route_matching_enforces_boundaries() {
    assert!(route_matches_pattern("mars.public/bulletin-01", "mars.public/*"));
    assert!(route_matches_pattern("mars.public/a/b", "mars.public/*"));
    assert!(!route_matches_pattern("mars.public2/bulletin-01", "mars.public/*"));
    assert!(!route_matches_pattern("mars.public", "mars.public/*"));
    assert!(route_matches_pattern("mars.public/bulletin-01", "mars.public/bulletin-01"));
    assert!(!route_matches_pattern("../etc/passwd", "*"));
    assert!(!route_matches_pattern("mars//weather", "*"));
}

#[test]
fn frame_roundtrip_and_oversize_rejection() {
    let f = Frame::Hello { version: PROTOCOL_VERSION, node_id: "mars-a".into() };
    let mut buf = Vec::new();
    write_frame(&mut buf, &f).unwrap();
    let mut cursor = io::Cursor::new(buf);
    assert_eq!(read_frame(&mut cursor).unwrap(), f);

    let huge = ((MAX_FRAME_BYTES as u32) + 1).to_be_bytes();
    let mut bad = io::Cursor::new(huge.to_vec());
    assert!(matches!(read_frame(&mut bad), Err(FrameError::TooLarge(_))));
}

#[test]
fn publish_validation_checks_public_grant_path_and_ttl() {
    let base = PublishItem {
        version: PROTOCOL_VERSION,
        id: "item-1".into(),
        route: "mars.weather/sol1".into(),
        origin: "mars-a".into(),
        seq: 1,
        classification: PUBLIC_EXPORT_CLASS.into(),
        export_grant: true,
        created_at: 1000,
        expires_at: 1300,
        hop_limit: 4,
        path: vec!["mars-a".into()],
        payload: "ok".into(),
    };
    assert!(validate_inbound_publish(&base, "mars-a", "mars-b", 1050, 1024, 600).is_ok());

    // Non-public blocked
    let mut priv_item = base.clone();
    priv_item.classification = "private".into();
    assert_eq!(
        validate_inbound_publish(&priv_item, "mars-a", "mars-b", 1050, 1024, 600).unwrap_err().code,
        "non_public_export"
    );

    // Path identity mismatch
    assert_eq!(
        validate_inbound_publish(&base, "mars-c", "mars-b", 1050, 1024, 600).unwrap_err().code,
        "identity_mismatch"
    );

    // Loop detection
    let mut loop_item = base.clone();
    loop_item.path = vec!["mars-a".into(), "mars-b".into(), "mars-c".into()];
    assert_eq!(
        validate_inbound_publish(&loop_item, "mars-c", "mars-b", 1050, 1024, 600).unwrap_err().code,
        "loop_detected"
    );

    // Policy TTL cap
    assert_eq!(
        validate_inbound_publish(&base, "mars-a", "mars-b", 1050, 1024, 100).unwrap_err().code,
        "policy_rejected"
    );

    // Expired
    assert_eq!(
        validate_inbound_publish(&base, "mars-a", "mars-b", 1300, 1024, 600).unwrap_err().code,
        "expired"
    );
}
