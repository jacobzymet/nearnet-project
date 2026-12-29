use super::*;

fn s(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

#[test]
fn cli_argument_validation_and_help_do_not_panic() {
    assert!(parse_args(&s(&["peer"])).is_err());
    assert!(parse_args(&s(&["peer", "--help"])).unwrap().is_none());
    assert!(parse_args(&s(&["peer", "run"])).is_err());
    assert!(parse_args(&s(&["peer", "run", "a", "b"])).is_err());
    assert!(parse_args(&s(&["peer", "ctl", "addr"])).is_err());
    assert!(parse_args(&s(&["peer", "bogus", "arg"])).is_err());
    assert!(matches!(
        parse_args(&s(&["peer", "run", "node-dir"])).unwrap(),
        Some(PeerCommand::Run(_))
    ));
    assert!(matches!(
        parse_args(&s(&["peer", "ctl", "127.0.0.1:1", "{}"])).unwrap(),
        Some(PeerCommand::Ctl { .. })
    ));
}
