use super::*;

fn s(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| (*v).to_string()).collect()
}

#[test]
fn help_flags_are_recognized() {
    assert!(help_at(&s(&["vault", "--help"]), &[1, 2]));
    assert!(help_at(&s(&["vault", "-h"]), &[1, 2]));
    assert!(help_at(&s(&["vault", "query", "--help"]), &[1, 2]));
    assert!(!help_at(&s(&["vault", "search", "--q", "--help"]), &[1, 2]));
}

#[test]
fn usage_errors_return_without_panicking() {
    assert!(matches!(run(&s(&["vault"])), Err(CliError::Usage(_))));
    assert!(matches!(
        opt_flag(&s(&["vault", "query", "--origin"]), "--origin"),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        req_flag(&s(&["vault", "query", "--origin", "earth.test"]), "--path"),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        u64_flag(&s(&["vault", "query", "--now", "abc"]), "--now", 0),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        optional_u64_flag(&s(&["vault", "action-transition", "--commit-seq", "x"]), "--commit-seq"),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(run(&s(&["vault", "unknown"])), Err(CliError::Usage(_))));
}

#[test]
fn unknown_duplicate_and_missing_flag_values_are_rejected() {
    assert!(matches!(
        validate_command_args(
            "query",
            &s(&[
                "vault",
                "query",
                "--origin",
                "earth.test",
                "--path",
                "/doc",
                "--uncertanty",
                "60"
            ])
        ),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        validate_command_args("query", &s(&["vault", "query", "--origin", "--path", "/doc"])),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        validate_command_args(
            "query",
            &s(&["vault", "query", "--origin", "earth.test", "--state"])
        ),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        validate_command_args(
            "query",
            &s(&["vault", "query", "--origin", "earth.test", "--origin", "other.test"])
        ),
        Err(CliError::Usage(_))
    ));
    assert!(
        validate_command_args(
            "query",
            &s(&["vault", "query", "--state", "dir", "--origin", "earth.test", "--path", "/doc"])
        )
        .is_ok()
    );
    assert!(validate_command_args("status", &s(&["vault", "status", "--state", "dir"])).is_ok());
}

#[test]
fn free_text_can_start_with_dashes_but_flags_still_require_values() {
    let dir = crate::test_util::TestDir::new("vault-text");
    let state = dir.to_str().unwrap();
    run(&s(&["vault", "init", "--state", state])).unwrap();
    let search = run(&s(&["vault", "search", "--state", state, "--q", "--mars"])).unwrap();
    assert_eq!(search["query"], "--mars");
    let create = run(&s(&[
        "vault",
        "action-create",
        "--state",
        state,
        "--id",
        "memo",
        "--origin",
        "earth.test",
        "--note",
        "-- memo",
    ]))
    .unwrap();
    assert_eq!(create["history"][0]["note"], "-- memo");
    assert!(matches!(
        run(&s(&["vault", "search", "--q", "--audience", "mars-region"])),
        Err(CliError::Usage(msg)) if msg == "missing value for --q"
    ));

    // Unambiguous literal --flag=value syntax accepts values matching recognized flags.
    let q_state = run(&s(&["vault", "search", "--state", state, "--q=--state"])).unwrap();
    assert_eq!(q_state["query"], "--state");

    let q_aud = run(&s(&[
        "vault",
        "search",
        "--q=--audience",
        "--audience",
        "mars-region",
        "--state",
        state,
    ]))
    .unwrap();
    assert_eq!(q_aud["query"], "--audience");

    let q_help = run(&s(&["vault", "search", &format!("--state={state}"), "--q=--help"])).unwrap();
    assert_eq!(q_help["query"], "--help");

    let literal_note = run(&s(&[
        "vault",
        "action-create",
        "--state",
        state,
        "--id",
        "memo-flag",
        "--origin",
        "earth.test",
        "--note=--state",
    ]))
    .unwrap();
    assert_eq!(literal_note["history"][0]["note"], "--state");

    // Duplicate detection still fires across mixed --flag=value and --flag value forms.
    assert!(matches!(
        run(&s(&["vault", "search", "--state", state, "--q=--state", "--q", "other"])),
        Err(CliError::Usage(msg)) if msg == "duplicate argument: --q"
    ));
}

#[test]
fn inspection_commands_do_not_initialize_or_migrate_missing_vault() {
    let dir = crate::test_util::TestDir::new("vault-readonly-inspect");
    let missing = dir.path().join("uninitialized");
    let state = missing.to_str().unwrap();

    for cmd in [
        s(&["vault", "status", "--state", state]),
        s(&["vault", "acl-check", "--state", state, "--op", "serve", "--origin", "earth.test"]),
        s(&["vault", "query", "--state", state, "--origin", "earth.test", "--path", "/doc"]),
        s(&["vault", "search", "--state", state, "--q", "doc"]),
        s(&["vault", "action-list", "--state", state]),
    ] {
        assert!(matches!(run(&cmd), Err(CliError::Operation(_))), "expected error for {cmd:?}");
    }
    assert!(!missing.exists());
}

#[test]
fn acl_set_cli_echoes_normalized_prefix_and_rejects_double_slash() {
    let dir = crate::test_util::TestDir::new("vault-acl-cli");
    let state = dir.to_str().unwrap();
    run(&s(&["vault", "init", "--state", state])).unwrap();

    let set = run(&s(&[
        "vault",
        "acl-set",
        "--state",
        state,
        "--origin",
        "EARTH.TEST",
        "--path-prefix",
        "/staged/",
        "--audience",
        "mars-region",
        "--reach",
        "true",
        "--store",
        "true",
        "--serve",
        "true",
    ]))
    .unwrap();
    assert_eq!(set["rule"]["origin"], "earth.test");
    assert_eq!(set["rule"]["path_prefix"], "/staged");

    assert!(matches!(
        run(&s(&[
            "vault",
            "acl-set",
            "--state",
            state,
            "--origin",
            "earth.test",
            "--path-prefix",
            "//",
            "--audience",
            "mars-region",
        ])),
        Err(CliError::Operation(msg)) if msg.contains("invalid_path")
    ));
}

#[test]
fn revalidate_without_expires_respects_max_age_and_signed_grant() {
    use crate::vault::tests::{sample_item, setup_vault};
    let cc = "public, max-age=1800";
    for grant in [2500, 5000] {
        let (dir, mut vault, key, _) = setup_vault("cli-304");
        let signed = Vault::sign_bundle(
            BundlePayload {
                bundle_id: "bundle-1".into(),
                origin: "earth.test".into(),
                publisher_id: "pub-earth".into(),
                version: 1,
                issued_at: 1000,
                expires_at: grant,
                audience: "mars-region".into(),
                items: vec![sample_item("/doc", cc)],
            },
            &key,
        )
        .unwrap();
        vault.ingest_bundle(signed, 1010, 0).unwrap();
        run(&s(&[
            "vault",
            "revalidate",
            "--state",
            dir.to_str().unwrap(),
            "--origin",
            "earth.test",
            "--path",
            "/doc",
            "--code",
            "304",
            "--etag",
            "\"v1\"",
            "--cache-control",
            cc,
            "--now",
            "1200",
        ]))
        .unwrap();
        let vault = Vault::open(&dir).unwrap();
        let query =
            |now| vault.query("earth.test", "/doc", "mars-region", now, 0, &BTreeMap::new());
        let expiry = grant.min(1200 + 1800);
        assert_eq!(query(1501).expires_at, Some(expiry));
        assert!(query(expiry - 1).allowed);
        assert!(!query(expiry).allowed);
    }
}
