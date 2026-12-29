//! Serializable vault records for publishers, ACLs, bundles, revocations, queries, and actions.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AclOp {
    Reach,
    Store,
    Serve,
    Forward,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AclRule {
    pub origin: String,
    #[serde(default = "default_path_prefix")]
    pub path_prefix: String,
    #[serde(default = "default_audience")]
    pub audience: String,
    pub reach: bool,
    pub store: bool,
    pub serve: bool,
    pub forward: bool,
}

fn default_path_prefix() -> String {
    "/".to_string()
}

fn default_audience() -> String {
    "*".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublisherRecord {
    pub publisher_id: String,
    pub public_key_hex: String,
    pub allowed_origins: BTreeSet<String>,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BundleItem {
    pub path: String,
    pub content_type: String,
    pub body_utf8: Option<String>,
    pub body_b64: Option<String>,
    #[serde(default)]
    pub cache_control: String,
    #[serde(default)]
    pub vary_headers: Vec<String>,
    #[serde(default)]
    pub vary_values: BTreeMap<String, String>,
    pub etag: Option<String>,
    #[serde(default)]
    pub online_only: bool,
    pub private_principal: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub links: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundlePayload {
    pub bundle_id: String,
    pub origin: String,
    pub publisher_id: String,
    pub version: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub audience: String,
    pub items: Vec<BundleItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedBundle {
    pub payload: BundlePayload,
    pub signature_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevocationPayload {
    pub revocation_id: String,
    pub origin: String,
    pub publisher_id: String,
    pub seq: u64,
    pub issued_at: u64,
    pub revoke_bundle_id: Option<String>,
    pub revoke_path: Option<String>,
    pub revoke_before_version: Option<u64>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedRevocation {
    pub payload: RevocationPayload,
    pub signature_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredItem {
    pub bundle_id: String,
    pub origin: String,
    pub publisher_id: String,
    pub publisher_key_fp: String,
    pub version: u64,
    pub issued_at: u64,
    /// Stored HTTP freshness expiry cap (starts at the signed grant expiry and is refreshed by 304).
    pub expires_at: u64,
    /// Immutable signed-grant expiry; `None` only in legacy persisted state, where `expires_at` is
    /// used as the fallback grant cap.
    #[serde(default)]
    pub grant_expires_at: Option<u64>,
    pub audience: String,
    pub item: BundleItem,
    pub revalidated_at: Option<u64>,
}

impl StoredItem {
    /// Signed-grant expiry, falling back to `expires_at` for legacy state.
    pub(crate) fn grant_expiry(&self) -> u64 {
        self.grant_expires_at.unwrap_or(self.expires_at)
    }

    /// Effective stored HTTP freshness cap: never beyond the signed grant.
    pub(crate) fn effective_http_expiry(&self) -> u64 {
        self.expires_at.min(self.grant_expiry())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    Queued,
    InFlight,
    Uncertain,
    Confirmed,
    Conflict,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionTransition {
    pub from: Option<ActionStatus>,
    pub to: ActionStatus,
    pub at: u64,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionRecord {
    pub action_id: String,
    pub origin: String,
    pub path: String,
    pub payload: serde_json::Value,
    pub expected_revision: Option<u64>,
    pub status: ActionStatus,
    pub created_at: u64,
    pub updated_at: u64,
    pub attempts: u32,
    pub commit_seq: Option<u64>,
    pub committed_revision: Option<u64>,
    pub deduplicated: bool,
    pub conflict_reason: Option<String>,
    pub history: Vec<ActionTransition>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaultState {
    pub schema_version: u32,
    pub publishers: BTreeMap<String, PublisherRecord>,
    pub acls: Vec<AclRule>,
    /// Highest observed bundle version per origin, for status reporting.
    pub max_bundle_version: BTreeMap<String, u64>,
    /// Replay floor inherited from the origin-wide watermark in older states.
    #[serde(default)]
    pub legacy_bundle_version_floor: Option<BTreeMap<String, u64>>,
    /// Highest accepted version per normalized origin and path, including evicted items.
    #[serde(default)]
    pub max_path_version: BTreeMap<String, BTreeMap<String, u64>>,
    /// Monotonic revocation sequence watermark per origin.
    pub max_revocation_seq: BTreeMap<String, u64>,
    /// Stored replica items keyed by their canonical origin and path.
    pub items: BTreeMap<String, StoredItem>,
    /// Applied signed revocations.
    pub revocations: Vec<RevocationPayload>,
    /// Persistent action state machine journal keyed by action_id.
    pub actions: BTreeMap<String, ActionRecord>,
    /// Last carriage inbox record committed with its bundle or revocation.
    #[serde(default)]
    pub carriage_receipt: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QueryResult {
    pub status: String,
    pub allowed: bool,
    pub source: String,
    pub reason: Option<String>,
    pub origin: String,
    pub path: String,
    pub bundle_id: Option<String>,
    pub publisher_id: Option<String>,
    pub publisher_key_fp: Option<String>,
    pub version: Option<u64>,
    pub age_s: Option<u64>,
    pub remaining_s: Option<u64>,
    pub issued_at: Option<u64>,
    pub expires_at: Option<u64>,
    pub etag: Option<String>,
    pub content_type: Option<String>,
    pub title: Option<String>,
    pub body_utf8: Option<String>,
    pub body_b64: Option<String>,
    pub links: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub origin: String,
    pub path: String,
    pub title: String,
    pub snippet: String,
    pub version: u64,
    pub age_s: u64,
    pub bundle_id: String,
    pub publisher_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IngestReport {
    pub ok: bool,
    pub bundle_id: String,
    pub origin: String,
    pub version: u64,
    pub stored_paths: Vec<String>,
    pub skipped: Vec<SkippedItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkippedItem {
    pub path: String,
    pub reason: String,
}
