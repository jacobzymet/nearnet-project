//! Transactional SQLite records and one-time import of the JSON vault.

use crate::vault::error::VaultError;
use crate::vault::model::{StoredItem, VaultState};
use crate::vault::policy::{canonical_item_key, legacy_item_key, normalize_origin, normalize_path};
use ring::digest::{SHA256, digest};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const LEGACY_FORMAT_VERSION: i64 = 1;
const FORMAT_VERSION: i64 = 2;
pub(crate) const ORDERED_KEY_LEN: usize = 20;

pub(crate) fn revocation_record_len(encoded_payload_len: usize) -> usize {
    encoded_payload_len.saturating_add(ORDERED_KEY_LEN)
}

pub(crate) fn database_path(dir: &Path) -> PathBuf {
    dir.join("vault.sqlite3")
}

pub(super) fn legacy_state_path(dir: &Path) -> PathBuf {
    dir.join("vault_state.json")
}

pub(super) fn storage_error(error: impl std::fmt::Display) -> VaultError {
    VaultError::storage(error.to_string())
}

pub(super) fn check_growth(
    name: &str,
    previous: usize,
    new: usize,
    limit: usize,
) -> Result<(), VaultError> {
    if new > limit && new > previous {
        return Err(VaultError::capacity(name, limit));
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Publisher = 1,
    Acls = 2,
    BundleVersion = 3,
    RevocationSeq = 4,
    Item = 5,
    Revocation = 6,
    Action = 7,
    PathVersion = 8,
    LegacyBundleFloor = 9,
}

impl From<Kind> for i64 {
    fn from(kind: Kind) -> Self {
        kind as Self
    }
}

pub(super) struct Storage {
    db: Connection,
    revision: i64,
}

impl Storage {
    pub(super) fn open(dir: &Path) -> Result<(Self, VaultState), VaultError> {
        fs::create_dir_all(dir).map_err(storage_error)?;
        let mut db = Connection::open(database_path(dir)).map_err(storage_error)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(storage_error)?;
        db.pragma_update(None, "journal_mode", "DELETE").map_err(storage_error)?;
        db.pragma_update(None, "synchronous", "EXTRA").map_err(storage_error)?;
        // Retired archive content is cleared from reused or freed SQLite pages.
        db.pragma_update(None, "secure_delete", true).map_err(storage_error)?;
        initialize(&mut db, dir)?;
        retire_legacy_source(&db, dir)?;
        migrate_existing_db(&mut db)?;
        let (storage, state) = Self::read(db)?;
        Ok((storage, state))
    }

    pub(super) fn snapshot(dir: &Path) -> Result<(Self, VaultState), VaultError> {
        if legacy_state_path(dir).try_exists().map_err(storage_error)? {
            return Err(storage_error(
                "legacy state requires explicit vault init or open before inspection",
            ));
        }
        let db_path = database_path(dir);
        if !db_path.try_exists().map_err(storage_error)? {
            return Err(storage_error("vault not initialized (run vault init first)"));
        }
        let db = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(storage_error)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(storage_error)?;
        let format = validate_format(&db)?;
        let (storage, state) = Self::read(db)?;
        let state = if format < FORMAT_VERSION
            || state.schema_version == 0
            || state.items.keys().any(|k| is_legacy_item_key(k))
        {
            migrate_legacy_items(state)?
        } else {
            state
        };
        Ok((storage, state))
    }

    fn read(mut db: Connection) -> Result<(Self, VaultState), VaultError> {
        let tx = db.transaction().map_err(storage_error)?;
        let (revision, state) = load(&tx)?;
        tx.commit().map_err(storage_error)?;
        Ok((Self { db, revision }, state))
    }

    pub(super) fn commit(
        &mut self,
        receipt: Option<&str>,
        change: impl FnOnce(&Transaction<'_>) -> Result<(), VaultError>,
    ) -> Result<(), VaultError> {
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| VaultError::storage("storage revision exhausted"))?;
        if let Some(receipt) = receipt {
            check_growth("carriage receipt bytes", 0, receipt.len(), 256)?;
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_error)?;
        let updated = tx.execute(
            "UPDATE metadata SET revision = ?1, carriage_receipt = coalesce(?2, carriage_receipt)
             WHERE singleton = 1 AND revision = ?3",
            params![next_revision, receipt, self.revision],
        ).map_err(storage_error)?;
        if updated == 0 {
            return Err(VaultError::storage_conflict());
        }
        change(&tx)?;
        tx.commit().map_err(storage_error)?;
        self.revision = next_revision;
        Ok(())
    }
}

fn initialized(db: &Connection) -> Result<bool, VaultError> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'metadata')",
        [],
        |row| row.get(0),
    )
    .map_err(storage_error)
}

fn initialize(db: &mut Connection, dir: &Path) -> Result<(), VaultError> {
    if !initialized(db)? {
        let tx =
            db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(storage_error)?;
        // Another opener may have completed the import while we waited for its lock.
        if !initialized(&tx)? {
            let (mut old, source_fingerprint) = match fs::read(legacy_state_path(dir)) {
                Ok(raw) => (
                    migrate_legacy_items(
                        serde_json::from_slice::<VaultState>(&raw).map_err(storage_error)?,
                    )?,
                    Some(digest(&SHA256, &raw)),
                ),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    (VaultState { schema_version: 1, ..VaultState::default() }, None)
                }
                Err(error) => return Err(storage_error(error)),
            };
            // Freeze the old per-origin replay barrier when there is no path ledger.
            old.legacy_bundle_version_floor.get_or_insert_with(|| old.max_bundle_version.clone());
            tx.execute_batch(
                "CREATE TABLE metadata (
                    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                    format_version INTEGER NOT NULL,
                    state_schema_version INTEGER NOT NULL,
                    revision INTEGER NOT NULL,
                    carriage_receipt TEXT,
                    migration_source BLOB
                 );
                 CREATE TABLE records (
                    kind INTEGER NOT NULL,
                    id TEXT NOT NULL,
                    sub_id TEXT NOT NULL,
                    value BLOB NOT NULL,
                    PRIMARY KEY(kind, id, sub_id)
                 ) WITHOUT ROWID;",
            )
            .map_err(storage_error)?;
            tx.execute(
                "INSERT INTO metadata VALUES (1, ?1, ?2, 0, ?3, ?4)",
                params![
                    FORMAT_VERSION,
                    old.schema_version,
                    old.carriage_receipt,
                    source_fingerprint.as_ref().map(AsRef::as_ref)
                ],
            )
            .map_err(storage_error)?;
            import(&tx, &old)?;
        }
        tx.commit().map_err(storage_error)?;
        fs::File::open(dir).and_then(|parent| parent.sync_all()).map_err(storage_error)?;
    }
    validate_format(db)?;
    Ok(())
}

fn is_canonical_item_key(key: &str) -> bool {
    key.split_once(':')
        .is_some_and(|(len, _)| !len.is_empty() && len.bytes().all(|b| b.is_ascii_digit()))
}

fn is_legacy_item_key(key: &str) -> bool {
    !is_canonical_item_key(key) && key.contains('/')
}

fn normalize_u64_origin_map(
    map: BTreeMap<String, u64>,
) -> Result<BTreeMap<String, u64>, VaultError> {
    let mut out: BTreeMap<String, u64> = BTreeMap::new();
    for (raw_origin, val) in map {
        let origin = normalize_origin(&raw_origin).map_err(storage_error)?;
        out.entry(origin).and_modify(|cur| *cur = (*cur).max(val)).or_insert(val);
    }
    Ok(out)
}

fn migrate_legacy_items(mut state: VaultState) -> Result<VaultState, VaultError> {
    if state.schema_version > 1 {
        return Err(storage_error(format!(
            "unsupported legacy vault schema_version {}",
            state.schema_version
        )));
    }
    let mut migrated: BTreeMap<String, StoredItem> = BTreeMap::new();
    for (raw_key, mut stored) in state.items {
        let origin = normalize_origin(&stored.origin).map_err(storage_error)?;
        let path = normalize_path(&stored.item.path).map_err(storage_error)?;
        let canonical = canonical_item_key(&origin, &path).map_err(storage_error)?;
        if raw_key != canonical
            && raw_key != legacy_item_key(&stored.origin, &stored.item.path)
            && raw_key != legacy_item_key(&origin, &path)
        {
            return Err(storage_error("unrecognized legacy item key, re-ingest required"));
        }
        stored.origin = origin;
        stored.item.path = path;
        if migrated.insert(canonical, stored).is_some() {
            return Err(storage_error("ambiguous legacy item keys, re-ingest required"));
        }
    }
    state.items = migrated;
    state.max_bundle_version = normalize_u64_origin_map(state.max_bundle_version)?;
    state.max_revocation_seq = normalize_u64_origin_map(state.max_revocation_seq)?;
    if let Some(floor) = state.legacy_bundle_version_floor {
        state.legacy_bundle_version_floor = Some(normalize_u64_origin_map(floor)?);
    }
    let mut norm_paths: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    for (raw_origin, paths) in state.max_path_version {
        let origin = normalize_origin(&raw_origin).map_err(storage_error)?;
        let entry = norm_paths.entry(origin).or_default();
        for (raw_path, ver) in paths {
            let path = normalize_path(&raw_path).map_err(storage_error)?;
            entry.entry(path).and_modify(|cur| *cur = (*cur).max(ver)).or_insert(ver);
        }
    }
    for rev in &mut state.revocations {
        if let Ok(origin) = normalize_origin(&rev.origin) {
            rev.origin = origin;
        }
        if let Some(ref rp) = rev.revoke_path
            && let Ok(np) = normalize_path(rp)
        {
            rev.revoke_path = Some(np);
        }
    }
    state.max_path_version = norm_paths;
    state.schema_version = 1;
    Ok(state)
}

fn needs_sqlite_migration(db: &Connection) -> Result<bool, VaultError> {
    let (format_ver, schema_ver): (i64, u32) = db
        .query_row(
            "SELECT format_version, state_schema_version FROM metadata WHERE singleton = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(storage_error)?;
    if format_ver < FORMAT_VERSION || schema_ver == 0 {
        return Ok(true);
    }
    let mut stmt = db.prepare("SELECT id FROM records WHERE kind = ?1").map_err(storage_error)?;
    let mut rows = stmt.query(params![Kind::Item as i64]).map_err(storage_error)?;
    while let Some(row) = rows.next().map_err(storage_error)? {
        let id: String = row.get(0).map_err(storage_error)?;
        if is_legacy_item_key(&id) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn migrate_existing_db(db: &mut Connection) -> Result<(), VaultError> {
    if !needs_sqlite_migration(db)? {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(storage_error)?;
    if !needs_sqlite_migration(&tx)? {
        return Ok(());
    }
    let (_, current) = load(&tx)?;
    let migrated = migrate_legacy_items(current)?;
    for kind in [
        Kind::Item,
        Kind::BundleVersion,
        Kind::RevocationSeq,
        Kind::LegacyBundleFloor,
        Kind::PathVersion,
        Kind::Revocation,
    ] {
        tx.execute("DELETE FROM records WHERE kind = ?1", params![kind as i64])
            .map_err(storage_error)?;
    }
    for (key, item) in &migrated.items {
        put(&tx, Kind::Item, key, "", item)?;
    }
    for (origin, ver) in &migrated.max_bundle_version {
        put(&tx, Kind::BundleVersion, origin, "", ver)?;
    }
    for (origin, seq) in &migrated.max_revocation_seq {
        put(&tx, Kind::RevocationSeq, origin, "", seq)?;
    }
    put(&tx, Kind::LegacyBundleFloor, "", "", &migrated.legacy_bundle_version_floor)?;
    for (origin, paths) in &migrated.max_path_version {
        for (path, ver) in paths {
            put(&tx, Kind::PathVersion, origin, path, ver)?;
        }
    }
    for (index, revocation) in migrated.revocations.iter().enumerate() {
        put(&tx, Kind::Revocation, &ordered_key(index), "", revocation)?;
    }
    tx.execute(
        "UPDATE metadata SET format_version = ?1, state_schema_version = 1 WHERE singleton = 1",
        params![FORMAT_VERSION],
    )
    .map_err(storage_error)?;
    tx.commit().map_err(storage_error)
}

fn validate_format(db: &Connection) -> Result<i64, VaultError> {
    let format = db
        .query_row("SELECT format_version FROM metadata WHERE singleton = 1", [], |row| {
            row.get::<_, i64>(0)
        })
        .map_err(storage_error)?;
    if format != LEGACY_FORMAT_VERSION && format != FORMAT_VERSION {
        return Err(storage_error(format!("unsupported vault database format {format}")));
    }
    Ok(format)
}

fn retire_legacy_source(db: &Connection, dir: &Path) -> Result<(), VaultError> {
    let source: Option<Vec<u8>> = db
        .query_row("SELECT migration_source FROM metadata WHERE singleton = 1", [], |row| {
            row.get(0)
        })
        .map_err(storage_error)?;
    let legacy = legacy_state_path(dir);
    let raw = match fs::read(&legacy) {
        Ok(raw) => Some(raw),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(storage_error(error)),
    };
    if let Some(raw) = raw {
        if source.as_deref() != Some(digest(&SHA256, &raw).as_ref()) {
            return Err(storage_error("unexpected vault_state.json alongside vault.sqlite3"));
        }
        // Make the committed database durable before removing its migration source.
        let parent = fs::File::open(dir).map_err(storage_error)?;
        parent.sync_all().map_err(storage_error)?;
        match fs::remove_file(&legacy) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(storage_error(error)),
        }
    }
    if source.is_some() {
        // Cover an interrupted cleanup after unlink, then close the migration window.
        fs::File::open(dir).and_then(|parent| parent.sync_all()).map_err(storage_error)?;
        db.execute("UPDATE metadata SET migration_source = NULL WHERE singleton = 1", [])
            .map_err(storage_error)?;
    }
    Ok(())
}

fn import(tx: &Transaction<'_>, state: &VaultState) -> Result<(), VaultError> {
    fn put_map<T: Serialize>(
        tx: &Transaction<'_>,
        kind: Kind,
        entries: &BTreeMap<String, T>,
    ) -> Result<(), VaultError> {
        for (id, value) in entries {
            put(tx, kind, id, "", value)?;
        }
        Ok(())
    }

    put_map(tx, Kind::Publisher, &state.publishers)?;
    put(tx, Kind::Acls, "", "", &state.acls)?;
    put_map(tx, Kind::BundleVersion, &state.max_bundle_version)?;
    put_map(tx, Kind::RevocationSeq, &state.max_revocation_seq)?;
    put_map(tx, Kind::Item, &state.items)?;
    for (index, revocation) in state.revocations.iter().enumerate() {
        put(tx, Kind::Revocation, &ordered_key(index), "", revocation)?;
    }
    put_map(tx, Kind::Action, &state.actions)?;
    for (origin, paths) in &state.max_path_version {
        for (path, version) in paths {
            put(tx, Kind::PathVersion, origin, path, version)?;
        }
    }
    put(tx, Kind::LegacyBundleFloor, "", "", &state.legacy_bundle_version_floor)
}

fn load(tx: &Transaction<'_>) -> Result<(i64, VaultState), VaultError> {
    let (revision, schema_version, carriage_receipt) = tx.query_row(
        "SELECT revision, state_schema_version, carriage_receipt FROM metadata WHERE singleton = 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).map_err(storage_error)?;
    let mut state = VaultState {
        schema_version,
        carriage_receipt,
        legacy_bundle_version_floor: Some(BTreeMap::new()),
        ..VaultState::default()
    };
    let mut stmt = tx
        .prepare("SELECT kind, id, sub_id, value FROM records ORDER BY kind, id, sub_id")
        .map_err(storage_error)?;
    let mut rows = stmt.query([]).map_err(storage_error)?;
    while let Some(row) = rows.next().map_err(storage_error)? {
        let kind: i64 = row.get(0).map_err(storage_error)?;
        let id: String = row.get(1).map_err(storage_error)?;
        let sub_id: String = row.get(2).map_err(storage_error)?;
        let value = row.get_ref(3).map_err(storage_error)?.as_blob().map_err(storage_error)?;
        fn decode<T: DeserializeOwned>(value: &[u8]) -> Result<T, VaultError> {
            serde_json::from_slice(value).map_err(storage_error)
        }
        match kind {
            n if n == i64::from(Kind::Publisher) => {
                state.publishers.insert(id, decode(value)?);
            }
            n if n == i64::from(Kind::Acls) => state.acls = decode(value)?,
            n if n == i64::from(Kind::BundleVersion) => {
                state.max_bundle_version.insert(id, decode(value)?);
            }
            n if n == i64::from(Kind::RevocationSeq) => {
                state.max_revocation_seq.insert(id, decode(value)?);
            }
            n if n == i64::from(Kind::Item) => {
                state.items.insert(id, decode(value)?);
            }
            n if n == i64::from(Kind::Revocation) => {
                if id != ordered_key(state.revocations.len()) {
                    return Err(storage_error("invalid persisted revocation order"));
                }
                state.revocations.push(decode(value)?);
            }
            n if n == i64::from(Kind::Action) => {
                state.actions.insert(id, decode(value)?);
            }
            n if n == i64::from(Kind::PathVersion) => {
                state.max_path_version.entry(id).or_default().insert(sub_id, decode(value)?);
            }
            n if n == i64::from(Kind::LegacyBundleFloor) => {
                state.legacy_bundle_version_floor = decode(value)?
            }
            _ => return Err(storage_error(format!("unknown vault record kind {kind}"))),
        }
    }
    Ok((revision, state))
}

pub(super) fn ordered_key(index: usize) -> String {
    format!("{index:0width$}", width = ORDERED_KEY_LEN)
}

fn put_bytes(
    tx: &Transaction<'_>,
    kind: Kind,
    id: &str,
    sub_id: &str,
    value: &[u8],
) -> Result<(), VaultError> {
    tx.prepare_cached(
        "INSERT INTO records VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (kind, id, sub_id) DO UPDATE SET value = excluded.value",
    )
    .and_then(|mut stmt| stmt.execute(params![i64::from(kind), id, sub_id, value]))
    .map_err(storage_error)?;
    Ok(())
}

pub(super) fn put(
    tx: &Transaction<'_>,
    kind: Kind,
    id: &str,
    sub_id: &str,
    value: &impl Serialize,
) -> Result<(), VaultError> {
    let raw = serde_json::to_vec(value).map_err(storage_error)?;
    put_bytes(tx, kind, id, sub_id, &raw)
}

pub(super) fn put_limited(
    tx: &Transaction<'_>,
    kind: Kind,
    id: &str,
    value: &impl Serialize,
    limit: usize,
) -> Result<(), VaultError> {
    let raw = serde_json::to_vec(value).map_err(storage_error)?;
    let size = id.len() + raw.len();
    if size > limit {
        use rusqlite::OptionalExtension;
        let previous = tx
            .query_row(
                "SELECT length(value) FROM records WHERE kind = ?1 AND id = ?2 AND sub_id = ''",
                params![i64::from(kind), id],
                |row| row.get::<_, usize>(0),
            )
            .optional()
            .map_err(storage_error)?
            .map_or(0, |size| id.len() + size);
        if size > limit && size > previous {
            return Err(VaultError::record_too_large("record bytes", limit));
        }
    }
    put_bytes(tx, kind, id, "", &raw)
}

pub(super) fn delete(tx: &Transaction<'_>, kind: Kind, id: &str) -> Result<(), VaultError> {
    tx.prepare_cached("DELETE FROM records WHERE kind = ?1 AND id = ?2 AND sub_id = ''")
        .and_then(|mut stmt| stmt.execute(params![i64::from(kind), id]))
        .map_err(storage_error)?;
    Ok(())
}

#[cfg(test)]
mod tests;
