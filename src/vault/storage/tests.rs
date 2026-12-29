use super::{database_path, initialize, legacy_state_path};
use crate::test_util::TestDir;
use crate::vault::model::{BundleItem, RevocationPayload, StoredItem, VaultState};
use crate::vault::policy::redact_stored_item;
use crate::vault::store::Vault;
use rusqlite::Connection;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;

const ORIGIN: &str = "earth.test";
const MARKER: &str = "NEARNET_RECALLED_CONTENT_FOR_STORAGE_TEST";

fn item(path: &str, version: u64, body: String) -> StoredItem {
    StoredItem {
        bundle_id: format!("bundle-{version}"),
        origin: ORIGIN.into(),
        publisher_id: "publisher".into(),
        publisher_key_fp: "key-fingerprint".into(),
        version,
        issued_at: 1,
        expires_at: 2,
        grant_expires_at: None,
        audience: "*".into(),
        item: BundleItem {
            path: path.into(),
            content_type: "text/plain".into(),
            body_utf8: Some(body),
            body_b64: None,
            cache_control: "public, max-age=1".into(),
            vary_headers: Vec::new(),
            vary_values: BTreeMap::new(),
            etag: None,
            online_only: false,
            private_principal: None,
            title: String::new(),
            links: Vec::new(),
        },
        revalidated_at: None,
    }
}

fn revocation(reason: String) -> RevocationPayload {
    RevocationPayload {
        revocation_id: "recall-1".into(),
        origin: ORIGIN.into(),
        publisher_id: "publisher".into(),
        seq: 1,
        issued_at: 1,
        revoke_bundle_id: None,
        revoke_path: Some("/old".into()),
        revoke_before_version: None,
        reason,
    }
}

#[test]
fn interrupted_migration_checks_its_exact_source_and_preserves_replay_history() {
    let dir = TestDir::new("vault-storage");
    let legacy = legacy_state_path(dir.path());
    let db_path = database_path(dir.path());
    assert!(Vault::snapshot(dir.path()).is_err());
    assert!(!db_path.exists());
    let source = json!({
        "schema_version": 1,
        "publishers": {},
        "acls": [],
        "max_bundle_version": {"earth.test": u64::MAX},
        "max_revocation_seq": {"earth.test": 1},
        "items": {"earth.test/old": item("/old", u64::MAX, "import me".into())},
        "revocations": [revocation("keep this tombstone".into())],
        "actions": {}
    })
    .to_string();
    fs::write(&legacy, &source).unwrap();

    // Interrupt the migration after the database commits but before source cleanup.
    let mut db = Connection::open(&db_path).unwrap();
    initialize(&mut db, dir.path()).unwrap();
    assert!(legacy.exists());
    assert!(Vault::snapshot(dir.path()).is_err());
    fs::write(&legacy, "{}").unwrap();
    let error = Vault::open(dir.path()).err().unwrap();
    assert!(error.to_string().contains("unexpected vault_state.json"));
    assert_eq!(fs::read_to_string(&legacy).unwrap(), "{}");

    fs::write(&legacy, &source).unwrap();
    let migrated = Vault::open(dir.path()).unwrap();
    assert!(!legacy.exists());
    assert_eq!(migrated.state.max_bundle_version[ORIGIN], u64::MAX);
    assert_eq!(migrated.state.legacy_bundle_version_floor.as_ref().unwrap()[ORIGIN], u64::MAX);
    assert_eq!(migrated.state.max_revocation_seq[ORIGIN], 1);
    assert_eq!(
        migrated.state.items["10:earth.test/old"].item.body_utf8.as_deref(),
        Some("import me")
    );
    assert_eq!(migrated.state.revocations[0].reason, "keep this tombstone");
    assert!(Vault::snapshot(dir.path()).is_ok());

    fs::write(&legacy, &source).unwrap();
    assert!(
        Vault::open(dir.path()).err().unwrap().to_string().contains("unexpected vault_state.json")
    );
    assert_eq!(fs::read_to_string(&legacy).unwrap(), source);
}

#[test]
fn invalid_legacy_state_survives_a_failed_import_and_can_be_retried() {
    let dir = TestDir::new("vault-storage");
    let legacy = legacy_state_path(dir.path());
    fs::write(&legacy, b"interrupted JSON write").unwrap();
    assert!(Vault::open(dir.path()).is_err());
    assert_eq!(fs::read(&legacy).unwrap(), b"interrupted JSON write");
    assert!(Vault::snapshot(dir.path()).is_err());

    fs::write(&legacy, serde_json::to_vec(&VaultState::default()).unwrap()).unwrap();
    assert!(Vault::open(dir.path()).is_ok());
    assert!(!legacy.exists());
}

#[test]
fn archive_records_ledgers_and_receipt_commit_or_roll_back_together() {
    let dir = TestDir::new("vault-storage");
    let path = database_path(dir.path());
    let mut vault = Vault::open(dir.path()).unwrap();
    let old = item("/old", 1, MARKER.repeat(8_000));
    vault
        .commit_bundle(
            ORIGIN,
            vec![("/old".into(), 1)],
            BTreeMap::from([("old".into(), Some(old.clone()))]),
            Some("receipt-old".into()),
        )
        .unwrap();

    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TRIGGER block_item_insert BEFORE INSERT ON records
         WHEN NEW.kind = 5 AND NEW.id IN ('z-blocked', 'old')
         BEGIN SELECT RAISE(ABORT, 'test item write failure'); END;",
    )
    .unwrap();
    let failed = vault.commit_bundle(
        ORIGIN,
        vec![("/new".into(), 2), ("/blocked".into(), 2)],
        BTreeMap::from([
            ("new".into(), Some(item("/new", 2, "new".into()))),
            ("z-blocked".into(), Some(item("/blocked", 2, "blocked".into()))),
        ]),
        Some("receipt-failed-bundle".into()),
    );
    assert!(failed.unwrap_err().to_string().starts_with("vault_storage:"));

    let mut redacted = old;
    redact_stored_item(&mut redacted);
    let failed = vault.commit_revocation(
        ORIGIN,
        1,
        revocation("recall".into()),
        BTreeMap::from([("old".into(), Some(redacted.clone()))]),
        Some("receipt-failed-revocation".into()),
    );
    assert!(failed.unwrap_err().to_string().starts_with("vault_storage:"));
    let reopened = Vault::open(dir.path()).unwrap();
    for state in [&vault.state, &reopened.state] {
        assert_eq!(state.items.len(), 1);
        assert!(state.items["old"].item.body_utf8.is_some());
        assert_eq!(state.max_bundle_version[ORIGIN], 1);
        assert_eq!(state.max_path_version[ORIGIN], BTreeMap::from([("/old".into(), 1)]));
        assert!(state.max_revocation_seq.is_empty());
        assert!(state.revocations.is_empty());
        assert_eq!(state.carriage_receipt.as_deref(), Some("receipt-old"));
    }

    // The read-only SQLite snapshot did not change the writer's revision.
    assert!(Vault::snapshot(dir.path()).is_ok());
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.windows(MARKER.len()).any(|window| window == MARKER.as_bytes()));
    db.execute_batch("DROP TRIGGER block_item_insert").unwrap();
    vault
        .commit_revocation(
            ORIGIN,
            1,
            revocation("recall".into()),
            BTreeMap::from([("old".into(), Some(redacted))]),
            Some("receipt-revocation".into()),
        )
        .unwrap();
    let reopened = Vault::open(dir.path()).unwrap();
    assert!(reopened.state.items["old"].item.body_utf8.is_none());
    assert_eq!(reopened.state.max_revocation_seq[ORIGIN], 1);
    assert_eq!(reopened.state.revocations.len(), 1);
    assert_eq!(reopened.state.carriage_receipt.as_deref(), Some("receipt-revocation"));
    let bytes = fs::read(&path).unwrap();
    assert!(!bytes.windows(MARKER.len()).any(|window| window == MARKER.as_bytes()));
    assert!(!dir.path().join("vault.sqlite3-journal").exists());
}

#[test]
fn commits_touch_changed_rows_and_stale_snapshots_cannot_overwrite_them() {
    let dir = TestDir::new("vault-storage");
    let mut writer = Vault::open(dir.path()).unwrap();
    let mut stale = Vault::open(dir.path()).unwrap();
    let old = item("/old", 1, "existing archive body".into());
    writer
        .commit_bundle(
            ORIGIN,
            vec![("/old".into(), 1)],
            BTreeMap::from([("old".into(), Some(old))]),
            None,
        )
        .unwrap();
    let db = Connection::open(database_path(dir.path())).unwrap();
    db.execute_batch(
        "CREATE TRIGGER preserve_existing_item BEFORE INSERT ON records
         WHEN NEW.kind = 5 AND NEW.id = 'old'
         BEGIN SELECT RAISE(ABORT, 'untouched item should stay on disk'); END;",
    )
    .unwrap();
    let updates = BTreeMap::from([("new".into(), Some(item("/new", 2, "update".into())))]);
    let error =
        stale.commit_bundle(ORIGIN, vec![("/new".into(), 2)], updates.clone(), None).unwrap_err();
    assert!(error.to_string().starts_with("vault_storage_conflict:"));
    assert!(stale.state.items.is_empty());
    writer.commit_bundle(ORIGIN, vec![("/new".into(), 2)], updates, None).unwrap();
    let reopened = Vault::open(dir.path()).unwrap();
    assert_eq!(reopened.state.items.len(), 2);
}

#[test]
fn capacity_errors_preserve_all_previous_metadata() {
    let dir = TestDir::new("vault-storage");
    let mut vault = Vault::open(dir.path()).unwrap();
    let result = vault.commit_bundle(
        ORIGIN,
        vec![("/new".into(), 5), ("/".repeat(4096), 5)],
        BTreeMap::new(),
        Some("receipt-oversized-bundle".into()),
    );
    assert!(result.unwrap_err().to_string().starts_with("vault_capacity:"));
    let result = vault.commit_revocation(
        ORIGIN,
        9,
        revocation("x".repeat(16 * 1024)),
        BTreeMap::new(),
        Some("receipt-oversized-revocation".into()),
    );
    assert!(result.unwrap_err().to_string().starts_with("vault_capacity:"));
    let reopened = Vault::open(dir.path()).unwrap();
    for state in [&vault.state, &reopened.state] {
        assert!(state.max_bundle_version.is_empty());
        assert!(state.max_path_version.is_empty());
        assert!(state.max_revocation_seq.is_empty());
        assert!(state.revocations.is_empty());
        assert!(state.carriage_receipt.is_none());
    }
}

#[test]
fn legacy_item_keys_migrate_to_canonical_keys_and_answer_queries() {
    use crate::vault::crypto::generate_keypair_hex;
    use crate::vault::model::{AclRule, PublisherRecord};
    use crate::vault::policy::{canonical_item_key, legacy_item_key, publisher_key_fp};
    use std::collections::BTreeSet;

    let dir = TestDir::new("vault-legacy-keys");
    let legacy = legacy_state_path(dir.path());
    let (_priv_hex, pub_hex) = generate_keypair_hex().unwrap();
    let fp = publisher_key_fp(&pub_hex);

    let mut stored = item("/doc", 1, "legacy body".into());
    stored.publisher_id = "pub-earth".into();
    stored.publisher_key_fp = fp;
    stored.issued_at = 1000;
    stored.expires_at = 5000;
    stored.audience = "mars-region".into();
    stored.item.cache_control = "public, max-age=3600".into();

    let state = VaultState {
        schema_version: 1,
        publishers: BTreeMap::from([(
            "pub-earth".into(),
            PublisherRecord {
                publisher_id: "pub-earth".into(),
                public_key_hex: pub_hex,
                allowed_origins: BTreeSet::from([ORIGIN.into()]),
                active: true,
            },
        )]),
        acls: vec![AclRule {
            origin: ORIGIN.into(),
            path_prefix: "/".into(),
            audience: "mars-region".into(),
            reach: true,
            store: true,
            serve: true,
            forward: true,
        }],
        max_bundle_version: BTreeMap::from([(ORIGIN.into(), 1)]),
        items: BTreeMap::from([(legacy_item_key(ORIGIN, "/doc"), stored)]),
        ..VaultState::default()
    };
    fs::write(&legacy, serde_json::to_vec(&state).unwrap()).unwrap();

    // Read-only snapshot refuses to silently migrate legacy state.
    assert!(Vault::snapshot(dir.path()).is_err());

    let migrated = Vault::open(dir.path()).unwrap();
    assert!(!legacy.exists());
    let canon = canonical_item_key(ORIGIN, "/doc").unwrap();
    assert!(migrated.state.items.contains_key(&canon));
    assert!(!migrated.state.items.contains_key(&legacy_item_key(ORIGIN, "/doc")));

    let res = migrated.query(ORIGIN, "/doc", "mars-region", 1100, 5, &BTreeMap::new());
    assert_eq!(res.status, "hit");
    assert!(res.allowed);
    assert_eq!(res.body_utf8.as_deref(), Some("legacy body"));
    assert_eq!(migrated.state.schema_version, 1);

    // Pre-hardening SQLite DB containing a legacy item key migrates on reopen.
    let db = Connection::open(database_path(dir.path())).unwrap();
    db.execute(
        "UPDATE records SET id = ?1 WHERE kind = 5 AND id = ?2",
        rusqlite::params![legacy_item_key(ORIGIN, "/doc"), canon],
    )
    .unwrap();
    db.execute("UPDATE metadata SET state_schema_version = 0 WHERE singleton = 1", []).unwrap();
    drop(db);

    let reopened = Vault::open(dir.path()).unwrap();
    assert_eq!(reopened.state.schema_version, 1);
    assert!(reopened.state.items.contains_key(&canon));
    let res2 = reopened.query(ORIGIN, "/doc", "mars-region", 1100, 5, &BTreeMap::new());
    assert_eq!(res2.status, "hit");
    assert!(res2.allowed);
}

#[test]
fn ambiguous_or_unrecognized_legacy_keys_leave_the_json_intact() {
    for bad_key in ["10:earth.test/doc", "earth.test/other"] {
        let dir = TestDir::new("legacy-key-conflict");
        let legacy = legacy_state_path(dir.path());
        let state = VaultState {
            items: BTreeMap::from([
                ("earth.test/doc".into(), item("/doc", 1, "one".into())),
                (bad_key.into(), item("/doc", 2, "two".into())),
            ]),
            ..VaultState::default()
        };
        let source = serde_json::to_vec(&state).unwrap();
        fs::write(&legacy, &source).unwrap();
        let error = Vault::open(dir.path()).err().unwrap();
        assert!(error.to_string().contains("re-ingest required"));
        assert_eq!(fs::read(&legacy).unwrap(), source);
    }
}

#[test]
fn format_v1_sqlite_with_canonical_keys_normalizes_origins_and_merges_max_watermarks_across_reopens()
 {
    use crate::vault::crypto::generate_keypair_hex;
    use crate::vault::model::{AclRule, PublisherRecord};
    use crate::vault::policy::{canonical_item_key, publisher_key_fp};
    use std::collections::BTreeSet;

    let dir = TestDir::new("vault-v1-normalize");
    let (_priv_hex, pub_hex) = generate_keypair_hex().unwrap();
    let fp = publisher_key_fp(&pub_hex);

    // Initialize a vault, then construct a format_version=1, state_schema_version=1 database
    // matching the legacy importer shape: canonical item key, uppercase StoredItem.origin,
    // and duplicate mixed-case ledger keys.
    let mut vault = Vault::open(dir.path()).unwrap();
    vault.add_publisher("pub-earth".into(), pub_hex.clone(), vec![ORIGIN.into()]).unwrap();
    vault
        .set_acl(AclRule {
            origin: ORIGIN.into(),
            path_prefix: "/".into(),
            audience: "mars-region".into(),
            reach: true,
            store: true,
            serve: true,
            forward: true,
        })
        .unwrap();
    drop(vault);

    let canon = canonical_item_key(ORIGIN, "/doc").unwrap();
    let mut stored = item("/doc", 9, "uppercase origin payload".into());
    stored.origin = "EARTH.TEST".into();
    stored.publisher_id = "pub-earth".into();
    stored.publisher_key_fp = fp;
    stored.issued_at = 1000;
    stored.expires_at = 5000;
    stored.audience = "mars-region".into();
    stored.item.title = "Orbital Bulletin".into();
    stored.item.cache_control = "public, max-age=3600".into();

    let db = Connection::open(database_path(dir.path())).unwrap();
    db.execute(
        "UPDATE metadata SET format_version = 1, state_schema_version = 1 WHERE singleton = 1",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT OR REPLACE INTO records VALUES (5, ?1, '', ?2)",
        rusqlite::params![canon, serde_json::to_vec(&stored).unwrap()],
    )
    .unwrap();
    // Duplicate uppercase + lowercase ledger keys with differing watermarks: migration must keep max.
    for (kind, id, sub_id, val) in [
        (3i64, "EARTH.TEST", "", 9u64),
        (3, "earth.test", "", 4),
        (4, "EARTH.TEST", "", 7),
        (4, "earth.test", "", 2),
        (8, "EARTH.TEST", "/doc", 9),
        (8, "earth.test", "/doc", 3),
        (8, "EARTH.TEST", "/other", 6),
    ] {
        db.execute(
            "INSERT OR REPLACE INTO records VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![kind, id, sub_id, serde_json::to_vec(&val).unwrap()],
        )
        .unwrap();
    }
    let floor: Option<BTreeMap<String, u64>> =
        Some(BTreeMap::from([("EARTH.TEST".into(), 5), ("earth.test".into(), 2)]));
    db.execute(
        "INSERT OR REPLACE INTO records VALUES (9, '', '', ?1)",
        rusqlite::params![serde_json::to_vec(&floor).unwrap()],
    )
    .unwrap();
    drop(db);

    // Read-only snapshot normalizes in memory without writing to disk.
    let snap = Vault::snapshot(dir.path()).unwrap();
    assert_eq!(snap.state.items[&canon].origin, "earth.test");
    assert_eq!(snap.state.max_bundle_version.get("earth.test"), Some(&9));
    assert!(!snap.state.max_bundle_version.contains_key("EARTH.TEST"));
    assert_eq!(snap.state.max_path_version["earth.test"]["/doc"], 9);
    assert_eq!(snap.state.max_revocation_seq["earth.test"], 7);
    assert_eq!(snap.state.legacy_bundle_version_floor.as_ref().unwrap()["earth.test"], 5);
    drop(snap);

    // First write-capable open migrates format_version 1 -> 2 and persists normalized records.
    let first_open = Vault::open(dir.path()).unwrap();
    assert_eq!(first_open.state.schema_version, 1);
    assert_eq!(first_open.state.items[&canon].origin, "earth.test");
    assert_eq!(first_open.state.max_bundle_version, BTreeMap::from([("earth.test".into(), 9)]));
    assert_eq!(first_open.state.max_revocation_seq, BTreeMap::from([("earth.test".into(), 7)]));
    assert_eq!(
        first_open.state.max_path_version,
        BTreeMap::from([(
            "earth.test".into(),
            BTreeMap::from([("/doc".into(), 9), ("/other".into(), 6)])
        )])
    );
    assert_eq!(
        first_open.state.legacy_bundle_version_floor,
        Some(BTreeMap::from([("earth.test".into(), 5)]))
    );
    let hits = first_open.search("Bulletin", "mars-region", 1100, 5);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].origin, "earth.test");
    drop(first_open);

    // Verify format_version advanced to 2 and revision was not disturbed on a second reopen.
    let db = Connection::open(database_path(dir.path())).unwrap();
    let (fmt_after_first, rev_after_first): (i64, i64) = db
        .query_row("SELECT format_version, revision FROM metadata WHERE singleton = 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(fmt_after_first, 2);
    drop(db);

    // Second open (reopening twice) is a clean no-op and serves identical normalized data.
    let second_open = Vault::open(dir.path()).unwrap();
    assert_eq!(second_open.state.items[&canon].origin, "earth.test");
    assert_eq!(second_open.state.max_bundle_version["earth.test"], 9);
    assert_eq!(second_open.state.max_path_version["earth.test"]["/doc"], 9);
    let res = second_open.query("earth.test", "/doc", "mars-region", 1100, 5, &BTreeMap::new());
    assert_eq!(res.status, "hit");
    assert!(res.allowed);
    let _ = BTreeSet::<String>::new();
    let _ = PublisherRecord {
        publisher_id: String::new(),
        public_key_hex: pub_hex,
        allowed_origins: BTreeSet::new(),
        active: true,
    };
    drop(second_open);

    let db = Connection::open(database_path(dir.path())).unwrap();
    let (fmt_after_second, rev_after_second): (i64, i64) = db
        .query_row("SELECT format_version, revision FROM metadata WHERE singleton = 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(fmt_after_second, 2);
    assert_eq!(rev_after_second, rev_after_first);
}
