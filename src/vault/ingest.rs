//! Bundle and revocation verification, watermark replay protection, and archive mutation.

use std::collections::{BTreeMap, BTreeSet};

use crate::vault::crypto::{BUNDLE_DOMAIN, REVOCATION_DOMAIN, sign_domain, verify_domain};
use crate::vault::error::{VaultError, VaultErrorKind};
use crate::vault::model::*;
use crate::vault::policy::{
    canonical_item_key, is_duplicate_revocation, legacy_item_key, normalize_audience,
    normalize_origin, normalize_path, normalize_pubkey_hex, publisher_allows_origin,
    publisher_key_fp, redact_stored_item, revocation_matches, validate_item_policy,
    validate_revocation_payload,
};
use crate::vault::store::Vault;

struct BundleChanges {
    report: IngestReport,
    path_versions: Vec<(String, u64)>,
    items: BTreeMap<String, Option<StoredItem>>,
    evicted_any: bool,
}

struct PendingItem<'a> {
    item: &'a BundleItem,
    norm_path: String,
    key: String,
    legacy_key: String,
    canonical: Option<&'a StoredItem>,
    legacy: Option<&'a StoredItem>,
}

fn no_items_stored(skipped: &[SkippedItem]) -> String {
    if skipped.is_empty() {
        return "no_items_stored: bundle has no items".to_string();
    }
    format!(
        "no_items_stored: {}",
        skipped.iter().map(|s| format!("{}:{}", s.path, s.reason)).collect::<Vec<_>>().join(",")
    )
}

fn no_items_stored_error(skipped: &[SkippedItem]) -> VaultError {
    VaultError::new(VaultErrorKind::NoItemsStored, no_items_stored(skipped))
}

impl Vault {
    pub fn sign_bundle(
        payload: BundlePayload,
        pkcs8_hex: &str,
    ) -> Result<SignedBundle, VaultError> {
        let canonical = serde_json::to_vec(&payload).map_err(|e| {
            VaultError::new(VaultErrorKind::Operation, format!("encode bundle: {e}"))
        })?;
        let signature_hex = sign_domain(pkcs8_hex, BUNDLE_DOMAIN, &canonical)?;
        Ok(SignedBundle { payload, signature_hex })
    }

    pub fn sign_revocation(
        payload: RevocationPayload,
        pkcs8_hex: &str,
    ) -> Result<SignedRevocation, VaultError> {
        let canonical = serde_json::to_vec(&payload).map_err(|e| {
            VaultError::new(VaultErrorKind::Operation, format!("encode revocation: {e}"))
        })?;
        let signature_hex = sign_domain(pkcs8_hex, REVOCATION_DOMAIN, &canonical)?;
        Ok(SignedRevocation { payload, signature_hex })
    }

    fn legacy_bundle_floor_for(&self, norm_origin: &str) -> Option<u64> {
        self.state
            .legacy_bundle_version_floor
            .as_ref()
            .unwrap_or(&self.state.max_bundle_version)
            .iter()
            .filter_map(|(k, &v)| {
                let nk = normalize_origin(k).unwrap_or_else(|_| k.to_ascii_lowercase());
                (nk == norm_origin).then_some(v)
            })
            .max()
    }

    pub fn ingest_bundle(
        &mut self,
        bundle: SignedBundle,
        now: u64,
        clock_uncertainty_s: u64,
    ) -> Result<IngestReport, VaultError> {
        self.ingest_bundle_with_receipt(bundle, now, clock_uncertainty_s, None)
    }

    pub(crate) fn ingest_carriage_bundle(
        &mut self,
        bundle: SignedBundle,
        now: u64,
        clock_uncertainty_s: u64,
        receipt: String,
    ) -> Result<IngestReport, VaultError> {
        self.ingest_bundle_with_receipt(bundle, now, clock_uncertainty_s, Some(receipt))
    }

    fn ingest_bundle_with_receipt(
        &mut self,
        bundle: SignedBundle,
        now: u64,
        clock_uncertainty_s: u64,
        receipt: Option<String>,
    ) -> Result<IngestReport, VaultError> {
        let changes = self.stage_bundle(&bundle, now, clock_uncertainty_s, false)?;
        let report = changes.report;
        let rejected = report.stored_paths.is_empty() && !changes.evicted_any;
        if !changes.path_versions.is_empty() {
            // A rejected representation can still establish a replay fence.
            // Only an accepted carriage record receives a forwarding receipt.
            self.commit_bundle(
                &report.origin,
                changes.path_versions,
                changes.items,
                if rejected { None } else { receipt },
            )?;
        }
        if rejected {
            return Err(no_items_stored_error(&report.skipped));
        }
        Ok(report)
    }

    pub fn permits_bundle(&self, bundle: SignedBundle, now: u64, outgoing: bool) -> bool {
        if !outgoing {
            return self.preflight_carriage_bundle(&bundle, now, 0).is_ok();
        }
        self.stage_bundle(&bundle, now, 0, true).is_ok_and(|changes| {
            !changes.report.stored_paths.is_empty() && changes.report.skipped.is_empty()
        })
    }

    pub(crate) fn preflight_carriage_bundle(
        &self,
        bundle: &SignedBundle,
        now: u64,
        clock_uncertainty_s: u64,
    ) -> Result<(), VaultError> {
        let changes = self.stage_bundle(bundle, now, clock_uncertainty_s, false)?;
        let report = &changes.report;
        if report.stored_paths.is_empty()
            || report.skipped.iter().any(|item| item.reason != "replay_rejected")
        {
            return Err(no_items_stored_error(&report.skipped));
        }
        if !report.skipped.is_empty() {
            // Ingress stores the original signed record until vault processing.
            // Replay checks alone do not authorize any bytes in its stale items.
            self.validate_stale_bundle_paths(bundle, report, now, clock_uncertainty_s)?;
        }
        self.check_bundle_capacity(&report.origin, &changes.path_versions, &changes.items)
    }

    fn validate_stale_bundle_paths(
        &self,
        bundle: &SignedBundle,
        report: &IngestReport,
        now: u64,
        clock_uncertainty_s: u64,
    ) -> Result<(), VaultError> {
        let p = &bundle.payload;
        let stale_paths: BTreeSet<_> =
            report.skipped.iter().map(|item| item.path.as_str()).collect();
        for item in p.items.iter().filter(|item| stale_paths.contains(item.path.as_str())) {
            let key = canonical_item_key(&report.origin, &item.path)
                .map_err(|e| VaultError::coded(VaultErrorKind::Policy, "canonical_key_error", e))?;
            if !self.state.items.get(&key).is_some_and(|stored| {
                !stored.item.online_only && stored.item.private_principal.is_none()
            }) {
                return Err(VaultError::coded(
                    VaultErrorKind::ReplayRejected,
                    "replay_rejected",
                    "stale bundle contains a retired path",
                ));
            }
            if !self.check_acl(AclOp::Reach, &report.origin, &item.path, &p.audience) {
                return Err(VaultError::new(
                    VaultErrorKind::Policy,
                    "acl_reach_denied: stale bundle item",
                ));
            }
            if !self.check_acl(AclOp::Store, &report.origin, &item.path, &p.audience) {
                return Err(VaultError::new(
                    VaultErrorKind::Policy,
                    "acl_store_denied: stale bundle item",
                ));
            }
            if self.is_revoked(&report.origin, &p.bundle_id, Some(&item.path), p.version).is_some()
            {
                return Err(VaultError::new(
                    VaultErrorKind::RevokedOnIngest,
                    "revoked_on_ingest: stale bundle item is revoked",
                ));
            }
            validate_item_policy(item, p.issued_at, p.expires_at, now, clock_uncertainty_s)
                .map_err(|reason| {
                    VaultError::new(
                        VaultErrorKind::NoItemsStored,
                        format!("no_items_stored: {}:{reason}", item.path),
                    )
                })?;
        }
        Ok(())
    }

    fn stage_bundle(
        &self,
        bundle: &SignedBundle,
        now: u64,
        clock_uncertainty_s: u64,
        outgoing: bool,
    ) -> Result<BundleChanges, VaultError> {
        let p = &bundle.payload;
        let (norm_origin, norm_audience) = Self::validate_bundle_header(p)?;
        let norm_pubkey = self.authorize_bundle_publisher(p, &norm_origin)?;
        Self::verify_bundle_signature(p, bundle, &norm_pubkey)?;
        self.check_bundle_replay_floor(p, &norm_origin, outgoing)?;
        let (pending, mut skipped) = self.collect_bundle_candidates(p, &norm_origin, outgoing)?;
        self.validate_bundle_window(p, &norm_origin, now, clock_uncertainty_s)?;
        self.build_bundle_changes(
            p,
            &norm_origin,
            &norm_audience,
            &norm_pubkey,
            pending,
            &mut skipped,
            now,
            clock_uncertainty_s,
            outgoing,
        )
    }

    fn validate_bundle_header(p: &BundlePayload) -> Result<(String, String), VaultError> {
        if p.bundle_id.trim().is_empty() || p.bundle_id.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(VaultError::new(
                VaultErrorKind::InvalidGrant,
                "invalid_grant: empty or invalid bundle_id",
            ));
        }
        if p.version == 0 {
            return Err(VaultError::new(
                VaultErrorKind::InvalidGrant,
                "invalid_grant: version must be >= 1",
            ));
        }
        let norm_origin = normalize_origin(&p.origin)
            .map_err(|e| VaultError::coded(VaultErrorKind::Policy, e, "invalid bundle origin"))?;
        let norm_audience = normalize_audience(&p.audience)
            .map_err(|e| VaultError::coded(VaultErrorKind::Policy, e, "invalid bundle audience"))?;
        Ok((norm_origin, norm_audience))
    }

    fn authorize_bundle_publisher(
        &self,
        p: &BundlePayload,
        norm_origin: &str,
    ) -> Result<String, VaultError> {
        // 1. Publisher authority check
        let pub_rec = self.state.publishers.get(&p.publisher_id).ok_or_else(|| {
            VaultError::new(
                VaultErrorKind::UntrustedPublisher,
                format!("untrusted_publisher: unknown publisher {}", p.publisher_id),
            )
        })?;
        if !pub_rec.active {
            return Err(VaultError::new(
                VaultErrorKind::UntrustedPublisher,
                format!("untrusted_publisher: publisher {} inactive", p.publisher_id),
            ));
        }
        if !publisher_allows_origin(pub_rec, norm_origin) {
            return Err(VaultError::new(
                VaultErrorKind::UnauthorizedPublisherOrigin,
                format!(
                    "unauthorized_publisher_origin: publisher {} not authorized for {}",
                    p.publisher_id, norm_origin
                ),
            ));
        }
        normalize_pubkey_hex(&pub_rec.public_key_hex).map_err(|e| {
            VaultError::coded(VaultErrorKind::UntrustedPublisher, "untrusted_publisher", e)
        })
    }

    fn verify_bundle_signature(
        p: &BundlePayload,
        bundle: &SignedBundle,
        norm_pubkey: &str,
    ) -> Result<(), VaultError> {
        // 2. Cryptographic signature verification over exact serialized payload
        let canonical = serde_json::to_vec(p).map_err(|e| {
            VaultError::new(VaultErrorKind::Operation, format!("encode bundle: {e}"))
        })?;
        verify_domain(norm_pubkey, BUNDLE_DOMAIN, &canonical, &bundle.signature_hex).map_err(|e| {
            VaultError::coded(VaultErrorKind::InvalidSignature, "invalid_signature", e)
        })
    }

    fn check_bundle_replay_floor(
        &self,
        p: &BundlePayload,
        norm_origin: &str,
        outgoing: bool,
    ) -> Result<(), VaultError> {
        // The legacy origin watermark also covered paths already evicted.
        // Keep that floor while ordering new grants independently by path.
        if !outgoing
            && let Some(prev) = self.legacy_bundle_floor_for(norm_origin)
            && p.version <= prev
        {
            return Err(VaultError::coded(
                VaultErrorKind::ReplayRejected,
                "replay_rejected",
                format!(
                    "bundle version {} <= legacy watermark {} for {}",
                    p.version, prev, norm_origin
                ),
            ));
        }
        Ok(())
    }

    fn collect_bundle_candidates<'a>(
        &'a self,
        p: &'a BundlePayload,
        norm_origin: &str,
        outgoing: bool,
    ) -> Result<(Vec<PendingItem<'a>>, Vec<SkippedItem>), VaultError> {
        let mut seen_paths = BTreeSet::new();
        let mut pending = Vec::new();
        let mut skipped = Vec::new();
        for item in &p.items {
            let norm_path = match normalize_path(&item.path) {
                Ok(path) => path,
                Err(reason) => {
                    skipped.push(SkippedItem { path: item.path.clone(), reason: reason.into() });
                    continue;
                }
            };
            if !seen_paths.insert(norm_path.clone()) {
                return Err(VaultError::new(
                    VaultErrorKind::DuplicateItemPath,
                    format!("duplicate_item_path: duplicate path {norm_path} in bundle"),
                ));
            }

            let key = canonical_item_key(norm_origin, &norm_path)
                .map_err(|e| VaultError::coded(VaultErrorKind::Policy, "canonical_key_error", e))?;
            let legacy_key = legacy_item_key(norm_origin, &norm_path);
            let matches_path = |stored: &&StoredItem| {
                normalize_origin(&stored.origin).as_deref() == Ok(norm_origin)
                    && normalize_path(&stored.item.path).as_deref() == Ok(norm_path.as_str())
            };
            let canonical = self.state.items.get(&key).filter(matches_path);
            let legacy = self.state.items.get(&legacy_key).filter(matches_path);
            let watermark = self.bundle_item_watermark(norm_origin, &norm_path, canonical, legacy);

            if (!outgoing && p.version <= watermark) || (outgoing && p.version < watermark) {
                skipped.push(SkippedItem {
                    path: item.path.clone(),
                    reason: "replay_rejected".into(),
                });
                continue;
            }

            pending.push(PendingItem { item, norm_path, key, legacy_key, canonical, legacy });
        }

        if pending.is_empty() && skipped.iter().any(|item| item.reason == "replay_rejected") {
            return Err(VaultError::coded(
                VaultErrorKind::ReplayRejected,
                "replay_rejected",
                format!(
                    "bundle version {} did not advance any path for {}",
                    p.version, norm_origin
                ),
            ));
        }
        Ok((pending, skipped))
    }

    fn bundle_item_watermark(
        &self,
        norm_origin: &str,
        norm_path: &str,
        canonical: Option<&StoredItem>,
        legacy: Option<&StoredItem>,
    ) -> u64 {
        self.state
            .max_path_version
            .get(norm_origin)
            .and_then(|versions| versions.get(norm_path).copied())
            .into_iter()
            .chain(canonical.map(|stored| stored.version))
            .chain(legacy.map(|stored| stored.version))
            .max()
            .unwrap_or(0)
    }

    fn validate_bundle_window(
        &self,
        p: &BundlePayload,
        norm_origin: &str,
        now: u64,
        clock_uncertainty_s: u64,
    ) -> Result<(), VaultError> {
        // 4. Clock & expiry sanity check on ingest
        if p.expires_at <= p.issued_at {
            return Err(VaultError::new(
                VaultErrorKind::InvalidGrant,
                "invalid_grant: expires_at <= issued_at",
            ));
        }
        if now.saturating_add(clock_uncertainty_s) >= p.expires_at {
            return Err(VaultError::coded(
                VaultErrorKind::ExpiredOnIngest,
                "expired_on_ingest",
                format!(
                    "now={} uncertainty={} expires_at={}",
                    now, clock_uncertainty_s, p.expires_at
                ),
            ));
        }
        if p.issued_at > now.saturating_add(clock_uncertainty_s) {
            return Err(VaultError::coded(
                VaultErrorKind::Policy,
                "future_grant_rejected",
                format!(
                    "issued_at={} exceeds now={} + uncertainty={}",
                    p.issued_at, now, clock_uncertainty_s
                ),
            ));
        }

        // 5. Check if bundle is already revoked by an existing revocation
        if self.is_revoked(norm_origin, &p.bundle_id, None, p.version).is_some() {
            return Err(VaultError::coded(
                VaultErrorKind::RevokedOnIngest,
                "revoked_on_ingest",
                format!("bundle {} is revoked", p.bundle_id),
            ));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn build_bundle_changes(
        &self,
        p: &BundlePayload,
        norm_origin: &str,
        norm_audience: &str,
        norm_pubkey: &str,
        pending: Vec<PendingItem<'_>>,
        skipped: &mut Vec<SkippedItem>,
        now: u64,
        clock_uncertainty_s: u64,
        outgoing: bool,
    ) -> Result<BundleChanges, VaultError> {
        let mut stored_paths = Vec::new();
        let mut path_versions = Vec::new();
        let mut items = BTreeMap::new();
        let mut evicted_any = false;
        let pub_fp = publisher_key_fp(norm_pubkey);

        for PendingItem { item, norm_path, key, legacy_key, canonical, legacy } in pending {
            let reject_reason = self.bundle_item_rejection(
                p,
                norm_origin,
                norm_audience,
                item,
                &norm_path,
                now,
                clock_uncertainty_s,
            );

            if let Some(reason) = reject_reason {
                // An ACL-denied update can evict a copy for its own audience.
                let same_audience =
                    canonical.or(legacy).is_some_and(|stored| stored.audience == norm_audience);
                let reach = self.check_acl(AclOp::Reach, norm_origin, &norm_path, norm_audience);
                let store = self.check_acl(AclOp::Store, norm_origin, &norm_path, norm_audience);
                let mut evicted = false;
                for (stored_key, stored_item) in [(&key, canonical), (&legacy_key, legacy)] {
                    if stored_item.is_some() && ((reach && store) || same_audience) {
                        items.insert(stored_key.clone(), None);
                        evicted = true;
                    }
                }
                if (reach && store) || evicted {
                    path_versions.push((norm_path, p.version));
                }
                evicted_any |= evicted;
                skipped.push(SkippedItem { path: item.path.clone(), reason: reason.into() });
                continue;
            }

            if outgoing {
                let active = canonical.is_some_and(|stored| {
                    stored.version == p.version
                        && stored.bundle_id == p.bundle_id
                        && stored.publisher_id == p.publisher_id
                        && stored.publisher_key_fp == pub_fp
                        && stored.audience == norm_audience
                        && stored.issued_at == p.issued_at
                        && stored.grant_expiry() == p.expires_at
                        && &stored.item == item
                });
                if !active {
                    skipped.push(SkippedItem {
                        path: item.path.clone(),
                        reason: "inactive_export".into(),
                    });
                    continue;
                }
            } else {
                if legacy.is_some() {
                    items.insert(legacy_key, None);
                }
                let mut stored_item = item.clone();
                stored_item.path.clone_from(&norm_path);
                items.insert(
                    key,
                    Some(StoredItem {
                        bundle_id: p.bundle_id.clone(),
                        origin: norm_origin.to_string(),
                        publisher_id: p.publisher_id.clone(),
                        publisher_key_fp: pub_fp.clone(),
                        version: p.version,
                        issued_at: p.issued_at,
                        expires_at: p.expires_at,
                        grant_expires_at: Some(p.expires_at),
                        audience: norm_audience.to_string(),
                        item: stored_item,
                        revalidated_at: None,
                    }),
                );
                path_versions.push((norm_path.clone(), p.version));
            }
            stored_paths.push(norm_path);
        }

        Ok(BundleChanges {
            report: IngestReport {
                ok: true,
                bundle_id: p.bundle_id.clone(),
                origin: norm_origin.to_string(),
                version: p.version,
                stored_paths,
                skipped: std::mem::take(skipped),
            },
            path_versions,
            items,
            evicted_any,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn bundle_item_rejection(
        &self,
        p: &BundlePayload,
        norm_origin: &str,
        norm_audience: &str,
        item: &BundleItem,
        norm_path: &str,
        now: u64,
        clock_uncertainty_s: u64,
    ) -> Option<&'static str> {
        if item.private_principal.is_some() {
            return Some("private_principal_denied");
        }
        if !self.check_acl(AclOp::Reach, norm_origin, norm_path, norm_audience) {
            return Some("acl_reach_denied");
        }
        if !self.check_acl(AclOp::Store, norm_origin, norm_path, norm_audience) {
            return Some("acl_store_denied");
        }
        if self.is_revoked(norm_origin, &p.bundle_id, Some(norm_path), p.version).is_some() {
            return Some("revoked_on_ingest");
        }
        validate_item_policy(item, p.issued_at, p.expires_at, now, clock_uncertainty_s).err()
    }

    pub fn apply_revocation(
        &mut self,
        rev: SignedRevocation,
    ) -> Result<RevocationPayload, VaultError> {
        self.apply_revocation_with_receipt(rev, None)
    }

    pub(crate) fn apply_carriage_revocation(
        &mut self,
        rev: SignedRevocation,
        receipt: String,
    ) -> Result<RevocationPayload, VaultError> {
        self.apply_revocation_with_receipt(rev, Some(receipt))
    }

    fn apply_revocation_with_receipt(
        &mut self,
        rev: SignedRevocation,
        receipt: Option<String>,
    ) -> Result<RevocationPayload, VaultError> {
        let normalized_rev = self.validate_revocation(&rev, false)?;
        let origin = &normalized_rev.origin;
        let max_seq =
            self.state.max_revocation_seq.get(origin).copied().unwrap_or(0).max(normalized_rev.seq);

        // Redact payloads in the same durable transaction as the revocation.
        let mut items = BTreeMap::new();
        for (key, stored) in &self.state.items {
            let item_origin = normalize_origin(&stored.origin)
                .unwrap_or_else(|_| stored.origin.to_ascii_lowercase());
            let item_path =
                normalize_path(&stored.item.path).unwrap_or_else(|_| stored.item.path.clone());
            if revocation_matches(
                &normalized_rev,
                &item_origin,
                &stored.bundle_id,
                Some(&item_path),
                stored.version,
            ) {
                let mut redacted = stored.clone();
                redact_stored_item(&mut redacted);
                items.insert(key.clone(), Some(redacted));
            }
        }

        self.commit_revocation(origin, max_seq, normalized_rev.clone(), items, receipt)?;
        Ok(normalized_rev)
    }

    pub fn permits_revocation(&self, rev: SignedRevocation, outgoing: bool) -> bool {
        if outgoing {
            self.validate_revocation(&rev, true).is_ok()
        } else {
            self.preflight_carriage_revocation(&rev).is_ok()
        }
    }

    pub(crate) fn preflight_carriage_revocation(
        &self,
        rev: &SignedRevocation,
    ) -> Result<(), VaultError> {
        let normalized = self.validate_revocation(rev, false)?;
        self.check_revocation_capacity(&normalized.origin)
    }

    fn validate_revocation(
        &self,
        rev: &SignedRevocation,
        outgoing: bool,
    ) -> Result<RevocationPayload, VaultError> {
        let p = &rev.payload;
        let norm_origin = validate_revocation_payload(p).map_err(|e| {
            VaultError::coded(VaultErrorKind::InvalidRevocation, "invalid_revocation", e)
        })?;

        let pub_rec = self.state.publishers.get(&p.publisher_id).ok_or_else(|| {
            VaultError::new(
                VaultErrorKind::UntrustedPublisher,
                format!("untrusted_publisher: {}", p.publisher_id),
            )
        })?;
        if !pub_rec.active || !publisher_allows_origin(pub_rec, &norm_origin) {
            return Err(VaultError::new(
                VaultErrorKind::UnauthorizedPublisherOrigin,
                format!("unauthorized_publisher_origin: {} for {}", p.publisher_id, norm_origin),
            ));
        }
        let norm_pubkey = normalize_pubkey_hex(&pub_rec.public_key_hex).map_err(|e| {
            VaultError::coded(VaultErrorKind::UntrustedPublisher, "untrusted_publisher", e)
        })?;

        let canonical = serde_json::to_vec(p)
            .map_err(|e| VaultError::new(VaultErrorKind::Operation, format!("encode rev: {e}")))?;
        verify_domain(&norm_pubkey, REVOCATION_DOMAIN, &canonical, &rev.signature_hex).map_err(
            |e| VaultError::coded(VaultErrorKind::InvalidSignature, "invalid_signature", e),
        )?;

        // Reject exact replays or duplicate (publisher_id, seq) / revocation_id for this origin,
        // while permitting unseen earlier revocations arriving out-of-order after newer ones.
        if !outgoing && is_duplicate_revocation(&self.state.revocations, &norm_origin, p) {
            return Err(VaultError::coded(
                VaultErrorKind::ReplayRejected,
                "replay_rejected",
                format!(
                    "revocation {} (seq {}) already applied for {}",
                    p.revocation_id, p.seq, norm_origin
                ),
            ));
        }

        let mut normalized_rev = p.clone();
        normalized_rev.origin = norm_origin;
        if let Some(ref rp) = normalized_rev.revoke_path
            && let Ok(np) = normalize_path(rp)
        {
            normalized_rev.revoke_path = Some(np);
        }
        Ok(normalized_rev)
    }

    pub(crate) fn is_revoked(
        &self,
        norm_origin: &str,
        bundle_id: &str,
        norm_path: Option<&str>,
        version: u64,
    ) -> Option<String> {
        for rev in &self.state.revocations {
            if revocation_matches(rev, norm_origin, bundle_id, norm_path, version) {
                return Some(rev.reason.clone());
            }
        }
        None
    }
}
