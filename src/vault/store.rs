//! Vault state and atomic updates to archive data, replay ledgers, and local policy.

use crate::vault::error::{VaultError, VaultErrorKind};
use crate::vault::model::*;
use crate::vault::policy::{
    evaluate_acl, normalize_acl_origin, normalize_acl_path_prefix, normalize_audience,
    normalize_origin, normalize_pubkey_hex,
};
use crate::vault::storage::{Kind, Storage, check_growth, delete, ordered_key, put, put_limited};
use rusqlite::Transaction;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const MAX_ORIGINS: usize = 4_096;
const MAX_PATH_VERSIONS: usize = 100_000;
const MAX_LEDGER_KEY_BYTES: usize = 4_096;
const MAX_REVOCATIONS: usize = 16_384;
pub(crate) const MAX_REVOCATION_BYTES: usize = 16 * 1024;
const MAX_POLICY_RECORDS: usize = 4_096;
const MAX_ACTIONS: usize = 16_384;
const MAX_METADATA_RECORD_BYTES: usize = 1024 * 1024;
const MAX_ITEM_BYTES: usize = 16 * 1024 * 1024;

pub struct Vault {
    pub state: VaultState,
    storage: Storage,
}

impl Vault {
    pub fn open(dir: &Path) -> Result<Self, VaultError> {
        let (storage, state) = Storage::open(dir)?;
        Ok(Self { storage, state })
    }

    pub(crate) fn snapshot(dir: &Path) -> Result<Self, VaultError> {
        let (storage, state) = Storage::snapshot(dir)?;
        Ok(Self { storage, state })
    }

    pub fn add_publisher(
        &mut self,
        publisher_id: String,
        public_key_hex: String,
        allowed_origins: Vec<String>,
    ) -> Result<(), VaultError> {
        if publisher_id.trim().is_empty()
            || publisher_id.trim() != publisher_id
            || publisher_id.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err(VaultError::code(VaultErrorKind::Policy, "invalid_publisher_id"));
        }
        let norm_key = normalize_pubkey_hex(&public_key_hex).map_err(|e| {
            VaultError::coded(VaultErrorKind::Policy, e, "expected 64-char Ed25519 public key hex")
        })?;
        if allowed_origins.is_empty() {
            return Err(VaultError::coded(
                VaultErrorKind::Policy,
                "invalid_allowed_origins",
                "at least one origin required",
            ));
        }
        let mut norm_origins = BTreeSet::new();
        for o in allowed_origins {
            let norm = normalize_origin(&o).map_err(|e| {
                VaultError::coded(VaultErrorKind::Policy, e, "invalid publisher origin")
            })?;
            norm_origins.insert(norm);
        }
        let rec = PublisherRecord {
            publisher_id: publisher_id.clone(),
            public_key_hex: norm_key,
            allowed_origins: norm_origins,
            active: true,
        };
        let count = self.state.publishers.len();
        check_growth(
            "publishers",
            count,
            count + usize::from(!self.state.publishers.contains_key(&publisher_id)),
            MAX_POLICY_RECORDS,
        )?;
        self.storage.commit(None, |tx| {
            put_limited(tx, Kind::Publisher, &publisher_id, &rec, MAX_METADATA_RECORD_BYTES)
        })?;
        self.state.publishers.insert(publisher_id, rec);
        Ok(())
    }

    pub fn set_acl(&mut self, rule: AclRule) -> Result<(), VaultError> {
        let norm_origin = normalize_acl_origin(&rule.origin)
            .map_err(|e| VaultError::coded(VaultErrorKind::Policy, e, "invalid ACL origin"))?;
        let norm_prefix = normalize_acl_path_prefix(&rule.path_prefix)
            .map_err(|e| VaultError::coded(VaultErrorKind::Policy, e, "invalid ACL path_prefix"))?;
        let norm_audience = normalize_audience(&rule.audience)
            .map_err(|e| VaultError::coded(VaultErrorKind::Policy, e, "invalid ACL audience"))?;

        let normalized_rule = AclRule {
            origin: norm_origin.clone(),
            path_prefix: norm_prefix.clone(),
            audience: norm_audience.clone(),
            reach: rule.reach,
            store: rule.store,
            serve: rule.serve,
            forward: rule.forward,
        };

        let mut acls = self.state.acls.clone();
        acls.retain(|r| {
            let r_origin = normalize_acl_origin(&r.origin).ok();
            let r_prefix = normalize_acl_path_prefix(&r.path_prefix).ok();
            let r_aud = normalize_audience(&r.audience).ok();
            !(r_origin.as_deref() == Some(norm_origin.as_str())
                && r_prefix.as_deref() == Some(norm_prefix.as_str())
                && r_aud.as_deref() == Some(norm_audience.as_str()))
        });
        acls.push(normalized_rule);
        check_growth("ACL rules", self.state.acls.len(), acls.len(), MAX_POLICY_RECORDS)?;
        self.storage
            .commit(None, |tx| put_limited(tx, Kind::Acls, "", &acls, MAX_METADATA_RECORD_BYTES))?;
        self.state.acls = acls;
        Ok(())
    }

    /// Evaluate distinct reach / store / serve / forward ACLs.
    /// Enforces boundary-aware path prefix matching, Pareto-maximal specificity over
    /// (origin, path_prefix, audience), and conservative intersection (deny wins on
    /// incomparable or tied rules). Default is deny if no rule matches.
    pub fn check_acl(&self, op: AclOp, origin: &str, path: &str, audience: &str) -> bool {
        evaluate_acl(&self.state.acls, op, origin, path, audience)
    }

    pub(crate) fn check_bundle_capacity(
        &self,
        origin: &str,
        path_versions: &[(String, u64)],
        items: &BTreeMap<String, Option<StoredItem>>,
    ) -> Result<(), VaultError> {
        let previous_paths = self.state.max_path_version.get(origin);
        let mut new_paths = 0;
        for (path, _) in path_versions {
            if !previous_paths.is_some_and(|paths| paths.contains_key(path)) {
                if origin.len().saturating_add(path.len()) > MAX_LEDGER_KEY_BYTES {
                    return Err(VaultError::record_too_large(
                        "path watermark key bytes",
                        MAX_LEDGER_KEY_BYTES,
                    ));
                }
                new_paths += 1;
            }
        }
        for (key, item) in items {
            let Some(item) = item else { continue };
            let encoded =
                serde_json::to_vec(item).map_err(|e| VaultError::storage(e.to_string()))?.len();
            let size = key.len().saturating_add(encoded);
            if size > MAX_ITEM_BYTES {
                let previous = self
                    .state
                    .items
                    .get(key)
                    .and_then(|prev| serde_json::to_vec(prev).ok())
                    .map_or(0, |raw| key.len().saturating_add(raw.len()));
                if size > previous {
                    return Err(VaultError::record_too_large("record bytes", MAX_ITEM_BYTES));
                }
            }
        }
        let count: usize = self.state.max_path_version.values().map(BTreeMap::len).sum();
        check_growth("path watermarks", count, count + new_paths, MAX_PATH_VERSIONS)?;
        let aggregate = path_versions.iter().map(|(_, version)| *version).max().map(|version| {
            version.max(self.state.max_bundle_version.get(origin).copied().unwrap_or(0))
        });
        if aggregate.is_some() && !self.state.max_bundle_version.contains_key(origin) {
            let count = self.state.max_bundle_version.len();
            check_growth("bundle origins", count, count + 1, MAX_ORIGINS)?;
        }
        Ok(())
    }

    pub(crate) fn commit_bundle(
        &mut self,
        origin: &str,
        path_versions: Vec<(String, u64)>,
        items: BTreeMap<String, Option<StoredItem>>,
        receipt: Option<String>,
    ) -> Result<(), VaultError> {
        self.check_bundle_capacity(origin, &path_versions, &items)?;
        let aggregate = path_versions.iter().map(|(_, version)| *version).max().map(|version| {
            version.max(self.state.max_bundle_version.get(origin).copied().unwrap_or(0))
        });
        self.storage.commit(receipt.as_deref(), |tx| {
            for (path, version) in &path_versions {
                put(tx, Kind::PathVersion, origin, path, version)?;
            }
            if let Some(aggregate) = aggregate {
                put(tx, Kind::BundleVersion, origin, "", &aggregate)?;
            }
            for (key, item) in &items {
                write_item(tx, key, item.as_ref())?;
            }
            Ok(())
        })?;
        if let Some(aggregate) = aggregate {
            self.state.max_bundle_version.insert(origin.into(), aggregate);
            self.state.max_path_version.entry(origin.into()).or_default().extend(path_versions);
        }
        self.apply_items(items);
        self.apply_receipt(receipt);
        Ok(())
    }

    pub(crate) fn check_revocation_capacity(&self, origin: &str) -> Result<(), VaultError> {
        let count = self.state.revocations.len();
        check_growth("revocations", count, count + 1, MAX_REVOCATIONS)?;
        if !self.state.max_revocation_seq.contains_key(origin) {
            let origins = self.state.max_revocation_seq.len();
            check_growth("revocation origins", origins, origins + 1, MAX_ORIGINS)?;
        }
        Ok(())
    }

    pub(crate) fn commit_revocation(
        &mut self,
        origin: &str,
        max_seq: u64,
        revocation: RevocationPayload,
        items: BTreeMap<String, Option<StoredItem>>,
        receipt: Option<String>,
    ) -> Result<(), VaultError> {
        self.check_revocation_capacity(origin)?;
        let count = self.state.revocations.len();
        self.storage.commit(receipt.as_deref(), |tx| {
            put_limited(
                tx,
                Kind::Revocation,
                &ordered_key(count),
                &revocation,
                MAX_REVOCATION_BYTES,
            )?;
            put(tx, Kind::RevocationSeq, origin, "", &max_seq)?;
            for (key, item) in &items {
                // Always allow redaction of already stored items, including oversized legacy records.
                match item {
                    Some(item) => put(tx, Kind::Item, key, "", item)?,
                    None => delete(tx, Kind::Item, key)?,
                }
            }
            Ok(())
        })?;
        self.state.max_revocation_seq.insert(origin.into(), max_seq);
        self.state.revocations.push(revocation);
        self.apply_items(items);
        self.apply_receipt(receipt);
        Ok(())
    }

    pub(crate) fn commit_action(
        &mut self,
        action: ActionRecord,
    ) -> Result<ActionRecord, VaultError> {
        let id = &action.action_id;
        let count = self.state.actions.len();
        check_growth(
            "actions",
            count,
            count + usize::from(!self.state.actions.contains_key(id)),
            MAX_ACTIONS,
        )?;
        self.storage.commit(None, |tx| {
            put_limited(tx, Kind::Action, id, &action, MAX_METADATA_RECORD_BYTES)
        })?;
        self.state.actions.insert(id.clone(), action.clone());
        Ok(action)
    }

    pub(crate) fn commit_revalidation(
        &mut self,
        key: String,
        item: Option<StoredItem>,
    ) -> Result<(), VaultError> {
        self.storage.commit(None, |tx| write_item(tx, &key, item.as_ref()))?;
        self.apply_items(BTreeMap::from([(key, item)]));
        Ok(())
    }

    fn apply_items(&mut self, items: BTreeMap<String, Option<StoredItem>>) {
        for (key, item) in items {
            match item {
                Some(item) => {
                    self.state.items.insert(key, item);
                }
                None => {
                    self.state.items.remove(&key);
                }
            }
        }
    }

    fn apply_receipt(&mut self, receipt: Option<String>) {
        if receipt.is_some() {
            self.state.carriage_receipt = receipt;
        }
    }
}

fn write_item(
    tx: &Transaction<'_>,
    key: &str,
    item: Option<&StoredItem>,
) -> Result<(), VaultError> {
    match item {
        Some(item) => put_limited(tx, Kind::Item, key, item, MAX_ITEM_BYTES),
        None => delete(tx, Kind::Item, key),
    }
}
