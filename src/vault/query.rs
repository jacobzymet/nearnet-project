//! Authorized archive reads, search, and 304 revalidation over stored vault items.

use crate::vault::error::{VaultError, VaultErrorKind};
use crate::vault::model::*;
use crate::vault::policy::{
    canonical_item_key, effective_expires_at, find_path_revocation, match_vary_headers,
    normalize_audience, normalize_origin, normalize_path, parse_shared_cache_policy,
    validate_vary_policy, verify_active_publisher_for_item,
};
use crate::vault::store::Vault;
use std::collections::{BTreeMap, HashMap};

struct OriginRevocations {
    by_bundle: HashMap<String, String>,
    by_path: HashMap<String, String>,
    before_version: Option<(u64, String)>,
}

struct RevocationIndex {
    by_origin: HashMap<String, OriginRevocations>,
}

impl RevocationIndex {
    fn build(revocations: &[RevocationPayload]) -> Self {
        let mut by_origin: HashMap<String, OriginRevocations> = HashMap::new();
        for rev in revocations {
            let norm_origin =
                normalize_origin(&rev.origin).unwrap_or_else(|_| rev.origin.to_ascii_lowercase());
            let entry = by_origin.entry(norm_origin).or_insert_with(|| OriginRevocations {
                by_bundle: HashMap::new(),
                by_path: HashMap::new(),
                before_version: None,
            });
            if let Some(ref rb) = rev.revoke_bundle_id {
                entry.by_bundle.entry(rb.clone()).or_insert_with(|| rev.reason.clone());
            }
            if let Some(ref rp) = rev.revoke_path {
                let norm_rp = normalize_path(rp).unwrap_or_else(|_| rp.clone());
                entry.by_path.entry(norm_rp).or_insert_with(|| rev.reason.clone());
            }
            // Search only returns allowed hits. The largest threshold covers the
            // union of all version denials for this origin.
            if let Some(vb) = rev.revoke_before_version
                && entry.before_version.as_ref().is_none_or(|(old, _)| vb > *old)
            {
                entry.before_version = Some((vb, rev.reason.clone()));
            }
        }
        Self { by_origin }
    }

    fn match_reason(
        &self,
        norm_origin: &str,
        bundle_id: &str,
        norm_path: Option<&str>,
        version: u64,
    ) -> Option<String> {
        let entry = self.by_origin.get(norm_origin)?;
        if let Some(reason) = entry.by_bundle.get(bundle_id) {
            return Some(reason.clone());
        }
        if let Some(path) = norm_path
            && let Some(reason) = entry.by_path.get(path)
        {
            return Some(reason.clone());
        }
        if let Some((vb, reason)) = &entry.before_version
            && version < *vb
        {
            return Some(reason.clone());
        }
        None
    }
}

/// Caller-supplied fields for one 304/200 revalidation request.
pub struct RevalidateRequest<'a> {
    pub origin: &'a str,
    pub path: &'a str,
    pub status_code: u16,
    pub new_etag: Option<String>,
    pub new_expires_at: u64,
    pub new_body_utf8: Option<String>,
    pub cache_control: &'a str,
    pub vary: &'a str,
    pub now: u64,
}

/// Keep the requested spelling for denials. Only canonical values may be used
/// to authorize access or look up an archive entry.
struct QueryTarget<'a> {
    requested_origin: &'a str,
    requested_path: &'a str,
    origin: String,
    path: String,
    audience: String,
}

impl<'a> QueryTarget<'a> {
    fn new(origin: &'a str, path: &'a str, audience: &str) -> Result<Self, Box<QueryResult>> {
        let invalid =
            |reason: &str| QueryResult::denied(origin, path, "invalid_request_denied", reason);
        Ok(Self {
            requested_origin: origin,
            requested_path: path,
            origin: normalize_origin(origin).map_err(|_| invalid("invalid origin"))?,
            path: normalize_path(path).map_err(|_| invalid("invalid path"))?,
            audience: normalize_audience(audience).map_err(|_| invalid("invalid audience"))?,
        })
    }

    fn deny(&self, status: &str, reason: impl Into<String>) -> Box<QueryResult> {
        QueryResult::denied(self.requested_origin, self.requested_path, status, reason)
    }
}

impl QueryResult {
    fn denied(origin: &str, path: &str, status: &str, reason: impl Into<String>) -> Box<Self> {
        Box::new(Self {
            status: status.into(),
            source: "archive".into(),
            reason: Some(reason.into()),
            origin: origin.into(),
            path: path.into(),
            ..Self::default()
        })
    }
}

impl Vault {
    fn authorize_query_acl(&self, target: &QueryTarget<'_>) -> Result<(), Box<QueryResult>> {
        // 1. Distinct Serve ACL check, plus rechecking Store and Reach on hits.
        for (op, status, label) in [
            (AclOp::Serve, "acl_serve_denied", "serve"),
            (AclOp::Store, "acl_store_denied", "store"),
            (AclOp::Reach, "acl_reach_denied", "reach"),
        ] {
            if !self.check_acl(op, &target.origin, &target.path, &target.audience) {
                return Err(target.deny(
                    status,
                    format!(
                        "{label} ACL denies {}{} for audience {}",
                        target.origin, target.path, target.audience
                    ),
                ));
            }
        }
        Ok(())
    }

    fn lookup_query_item<'a>(
        &'a self,
        target: &QueryTarget<'_>,
    ) -> Result<&'a StoredItem, Box<QueryResult>> {
        // 2. Lookup stored item using collision-free canonical key
        let Ok(key) = canonical_item_key(&target.origin, &target.path) else {
            return Err(target.deny("invalid_request_denied", "invalid key"));
        };
        let Some(stored) = self.state.items.get(&key) else {
            if let Some(reason) =
                find_path_revocation(&self.state.revocations, &target.origin, &target.path)
            {
                return Err(target.deny("revoked", format!("revoked: {reason}")));
            }
            return Err(target.deny("miss", "not present in authorized archive"));
        };

        // Defense-in-depth: confirm stored origin/path match the canonical lookup key.
        if normalize_origin(&stored.origin).ok().as_deref() != Some(target.origin.as_str())
            || normalize_path(&stored.item.path).ok().as_deref() != Some(target.path.as_str())
        {
            return Err(target.deny("miss", "stored key mismatch"));
        }
        Ok(stored)
    }

    fn validate_query_item(
        &self,
        stored: &StoredItem,
        target: &QueryTarget<'_>,
        now: u64,
        clock_uncertainty_s: u64,
        rev_index: Option<&RevocationIndex>,
    ) -> Result<(u64, u64), Box<QueryResult>> {
        // 3. Revocation check before cache/online checks so redacted tombstones report `revoked`
        let revoked_reason = match rev_index {
            Some(index) => index.match_reason(
                &target.origin,
                &stored.bundle_id,
                Some(&target.path),
                stored.version,
            ),
            None => self.is_revoked(
                &target.origin,
                &stored.bundle_id,
                Some(&target.path),
                stored.version,
            ),
        };
        if let Some(reason) = revoked_reason {
            let mut r = target.deny("revoked", format!("revoked: {reason}"));
            r.bundle_id = Some(stored.bundle_id.clone());
            r.version = Some(stored.version);
            r.expires_at = Some(stored.effective_http_expiry());
            return Err(r);
        }

        // 4. Recheck active publisher, origin scope, and key fingerprint on every hit
        if verify_active_publisher_for_item(
            &self.state.publishers,
            &stored.publisher_id,
            &target.origin,
            &stored.publisher_key_fp,
        )
        .is_err()
        {
            let mut r = target.deny(
                "publisher_denied",
                "publisher inactive, out of origin scope, or key rotated",
            );
            r.bundle_id = Some(stored.bundle_id.clone());
            r.version = Some(stored.version);
            return Err(r);
        }

        // 5. Audience binding on publisher grant
        if stored.audience != "*" && stored.audience != target.audience {
            return Err(target.deny(
                "audience_denied",
                format!("bundle audience {} does not grant {}", stored.audience, target.audience),
            ));
        }

        // 6. Private principal, online-only, and strict Cache-Control enforcement
        if stored.item.private_principal.is_some() {
            return Err(target.deny(
                "private_denied",
                "private principal items are not servable from shared archive",
            ));
        }
        if stored.item.online_only {
            return Err(target.deny("online_only", "item requires live origin"));
        }
        let cc = parse_shared_cache_policy(&stored.item.cache_control).map_err(|code| {
            target.deny("cache_policy_denied", format!("non-shareable cache policy: {code}"))
        })?;

        // Check issuance first, even when both timestamps overlap the uncertainty window.
        for (label, timestamp) in
            [("issued_at", Some(stored.issued_at)), ("revalidated_at", stored.revalidated_at)]
        {
            if let Some(time) = timestamp
                && now < time.saturating_add(clock_uncertainty_s)
            {
                let mut r = target.deny(
                    "uncertain_clock",
                    format!(
                        "clock {now} within uncertainty {clock_uncertainty_s}s of {label} {time}"
                    ),
                );
                r.bundle_id = Some(stored.bundle_id.clone());
                r.issued_at = Some(stored.issued_at);
                return Err(r);
            }
        }

        let freshness_base = stored.revalidated_at.unwrap_or(stored.issued_at);
        let eff_expires_at = effective_expires_at(
            stored.effective_http_expiry(),
            freshness_base,
            cc.effective_max_age_s,
        );

        if now >= eff_expires_at {
            let mut r = target.deny(
                "expired",
                format!("grant/freshness expired at {} (now={})", eff_expires_at, now),
            );
            r.bundle_id = Some(stored.bundle_id.clone());
            r.version = Some(stored.version);
            r.issued_at = Some(stored.issued_at);
            r.expires_at = Some(eff_expires_at);
            r.age_s = Some(now.saturating_sub(freshness_base));
            r.remaining_s = Some(0);
            return Err(r);
        }
        if now.saturating_add(clock_uncertainty_s) >= eff_expires_at {
            let mut r = target.deny(
                "uncertain_clock",
                format!(
                    "clock uncertainty {}s overlaps expiry {} at now={}",
                    clock_uncertainty_s, eff_expires_at, now
                ),
            );
            r.bundle_id = Some(stored.bundle_id.clone());
            r.version = Some(stored.version);
            r.issued_at = Some(stored.issued_at);
            r.expires_at = Some(eff_expires_at);
            return Err(r);
        }
        Ok((freshness_base, eff_expires_at))
    }

    fn validate_query_vary(
        target: &QueryTarget<'_>,
        stored: &StoredItem,
        req_headers: &BTreeMap<String, String>,
    ) -> Result<(), Box<QueryResult>> {
        // 8. Safe Vary validation & matching (never prints header values or sensitive header names)
        let validated_vary =
            match validate_vary_policy(&stored.item.vary_headers, &stored.item.vary_values) {
                Ok(v) => v,
                Err(_) => {
                    let mut r =
                        target.deny("vary_policy_denied", "unsafe or disallowed Vary policy");
                    r.bundle_id = Some(stored.bundle_id.clone());
                    return Err(r);
                }
            };
        if !match_vary_headers(&validated_vary, req_headers) {
            let mut r = target
                .deny("vary_mismatch", "request headers do not match stored Vary representation");
            r.bundle_id = Some(stored.bundle_id.clone());
            r.etag = stored.item.etag.clone();
            return Err(r);
        }
        Ok(())
    }

    fn query_hit(
        stored: &StoredItem,
        target: &QueryTarget<'_>,
        now: u64,
        freshness_base: u64,
        eff_expires_at: u64,
    ) -> QueryResult {
        QueryResult {
            status: "hit".to_string(),
            allowed: true,
            source: "authorized_archive".to_string(),
            reason: None,
            origin: target.origin.clone(),
            path: target.path.clone(),
            bundle_id: Some(stored.bundle_id.clone()),
            publisher_id: Some(stored.publisher_id.clone()),
            publisher_key_fp: Some(stored.publisher_key_fp.clone()),
            version: Some(stored.version),
            age_s: Some(now.saturating_sub(freshness_base)),
            remaining_s: Some(eff_expires_at.saturating_sub(now)),
            issued_at: Some(stored.issued_at),
            expires_at: Some(eff_expires_at),
            etag: stored.item.etag.clone(),
            content_type: Some(stored.item.content_type.clone()),
            title: Some(stored.item.title.clone()),
            body_utf8: stored.item.body_utf8.clone(),
            body_b64: stored.item.body_b64.clone(),
            links: stored.item.links.clone(),
        }
    }

    pub fn query(
        &self,
        origin: &str,
        path: &str,
        audience: &str,
        now: u64,
        clock_uncertainty_s: u64,
        req_headers: &BTreeMap<String, String>,
    ) -> QueryResult {
        self.query_with_index(origin, path, audience, now, clock_uncertainty_s, req_headers, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn query_with_index(
        &self,
        origin: &str,
        path: &str,
        audience: &str,
        now: u64,
        clock_uncertainty_s: u64,
        req_headers: &BTreeMap<String, String>,
        rev_index: Option<&RevocationIndex>,
    ) -> QueryResult {
        let lookup = || -> Result<QueryResult, Box<QueryResult>> {
            let target = QueryTarget::new(origin, path, audience)?;
            self.authorize_query_acl(&target)?;
            let stored = self.lookup_query_item(&target)?;
            let (base, expiry) =
                self.validate_query_item(stored, &target, now, clock_uncertainty_s, rev_index)?;
            Self::validate_query_vary(&target, stored, req_headers)?;
            Ok(Self::query_hit(stored, &target, now, base, expiry))
        };
        lookup().unwrap_or_else(|denied| *denied)
    }

    pub fn revalidate(&mut self, request: RevalidateRequest<'_>) -> Result<StoredItem, VaultError> {
        let RevalidateRequest {
            origin,
            path,
            status_code,
            new_etag,
            new_expires_at,
            new_body_utf8,
            cache_control,
            vary,
            now,
        } = request;
        let norm_origin = normalize_origin(origin)
            .map_err(|e| VaultError::coded(VaultErrorKind::Revalidation, e, "invalid origin"))?;
        let norm_path = normalize_path(path)
            .map_err(|e| VaultError::coded(VaultErrorKind::Revalidation, e, "invalid path"))?;
        let key = canonical_item_key(&norm_origin, &norm_path)
            .map_err(|e| VaultError::coded(VaultErrorKind::Revalidation, "invalid_key", e))?;

        let stored = self.state.items.get(&key).ok_or_else(|| {
            VaultError::new(
                VaultErrorKind::Revalidation,
                format!("miss: cannot revalidate {norm_origin}{norm_path}"),
            )
        })?;
        let grant_expires_at = stored.grant_expiry();
        if self
            .is_revoked(&norm_origin, &stored.bundle_id, Some(&norm_path), stored.version)
            .is_some()
        {
            return Err(VaultError::new(
                VaultErrorKind::Query,
                "revoked: cannot revalidate revoked item",
            ));
        }

        verify_active_publisher_for_item(
            &self.state.publishers,
            &stored.publisher_id,
            &norm_origin,
            &stored.publisher_key_fp,
        )
        .map_err(|e| {
            VaultError::coded(
                VaultErrorKind::Revalidation,
                e,
                "publisher inactive, out of scope, or key rotated",
            )
        })?;

        if !self.check_acl(AclOp::Reach, &norm_origin, &norm_path, &stored.audience) {
            return Err(VaultError::new(
                VaultErrorKind::Revalidation,
                "acl_reach_denied: cannot revalidate unreachable item",
            ));
        }
        if !self.check_acl(AclOp::Store, &norm_origin, &norm_path, &stored.audience) {
            return Err(VaultError::new(
                VaultErrorKind::Revalidation,
                "acl_store_denied: cannot revalidate non-storable item",
            ));
        }

        if stored.item.private_principal.is_some() {
            return Err(VaultError::new(
                VaultErrorKind::Revalidation,
                "private_denied: cannot revalidate private item",
            ));
        }
        if stored.item.online_only {
            return Err(VaultError::new(
                VaultErrorKind::Revalidation,
                "online_only: cannot revalidate online-only item",
            ));
        }
        parse_shared_cache_policy(&stored.item.cache_control).map_err(|e| {
            VaultError::coded(VaultErrorKind::Revalidation, "cache_policy_denied", e)
        })?;
        validate_vary_policy(&stored.item.vary_headers, &stored.item.vary_values).map_err(|e| {
            VaultError::coded(VaultErrorKind::Revalidation, "vary_policy_denied", e)
        })?;

        if now < stored.issued_at || stored.revalidated_at.is_some_and(|r| now < r) {
            return Err(VaultError::new(
                VaultErrorKind::Revalidation,
                "invalid_revalidation_time: now precedes issued_at or previous revalidation",
            ));
        }

        match status_code {
            304 => {
                // A 304 never extends signed permission: must occur within the original signed grant.
                if now >= grant_expires_at {
                    return Err(VaultError::new(
                        VaultErrorKind::Revalidation,
                        "grant_expired: 304 cannot extend expired signed grant",
                    ));
                }
                if new_expires_at <= now {
                    return Err(VaultError::new(
                        VaultErrorKind::Revalidation,
                        "invalid_revalidation_expiry: new_expires_at <= now",
                    ));
                }
                if new_body_utf8.is_some() {
                    return Err(VaultError::new(
                        VaultErrorKind::Revalidation,
                        "invalid_304: 304 response must not supply replacement body",
                    ));
                }
                match (stored.item.etag.as_deref(), new_etag.as_deref()) {
                    (Some(existing), Some(provided))
                        if !existing.trim().is_empty() && existing == provided => {}
                    _ => {
                        return Err(VaultError::new(
                            VaultErrorKind::Revalidation,
                            "etag_mismatch: 304 requires matching non-empty ETag",
                        ));
                    }
                }
                // Only a fresh signed export may change policy or select a variant.
                // Preserve version watermarks so replay cannot restore this entry.
                if cache_control.trim() != stored.item.cache_control.trim()
                    || !vary.trim().is_empty()
                    || !stored.item.vary_headers.is_empty()
                {
                    self.commit_revalidation(key, None)?;
                    return Err(VaultError::new(
                        VaultErrorKind::Revalidation,
                        "revalidation_policy_changed: signed replacement required",
                    ));
                }
                let mut stored = stored.clone();
                stored.revalidated_at = Some(now);
                // Pin the signed grant (for legacy items) and refresh only the HTTP expiry cap.
                stored.grant_expires_at = Some(grant_expires_at);
                stored.expires_at = new_expires_at.min(grant_expires_at);
                self.commit_revalidation(key, Some(stored.clone()))?;
                Ok(stored)
            }
            200 => Err(VaultError::new(
                VaultErrorKind::Revalidation,
                "unsigned_body_replacement_denied: status 200 cannot replace signed body without fresh signed grant",
            )),
            code => Err(VaultError::new(
                VaultErrorKind::Revalidation,
                format!("unsupported revalidation status: {code}"),
            )),
        }
    }

    pub fn search(
        &self,
        query_text: &str,
        audience: &str,
        now: u64,
        clock_uncertainty_s: u64,
    ) -> Vec<SearchHit> {
        let needle = query_text.trim().to_ascii_lowercase();
        let empty_headers = BTreeMap::new();
        let rev_index = RevocationIndex::build(&self.state.revocations);
        let mut hits = Vec::new();
        for stored in self.state.items.values() {
            // Never synthesize Vary request values during headerless archive search.
            if !stored.item.vary_headers.is_empty() || !stored.item.vary_values.is_empty() {
                continue;
            }
            let q = self.query_with_index(
                &stored.origin,
                &stored.item.path,
                audience,
                now,
                clock_uncertainty_s,
                &empty_headers,
                Some(&rev_index),
            );
            if !q.allowed {
                continue;
            }
            let title = &stored.item.title;
            let body = stored.item.body_utf8.as_deref().unwrap_or("");
            if needle.is_empty()
                || title.to_ascii_lowercase().contains(&needle)
                || body.to_ascii_lowercase().contains(&needle)
                || stored.item.path.to_ascii_lowercase().contains(&needle)
            {
                let snippet = body.chars().take(180).collect::<String>();
                hits.push(SearchHit {
                    origin: stored.origin.clone(),
                    path: stored.item.path.clone(),
                    title: title.clone(),
                    snippet,
                    version: stored.version,
                    age_s: q.age_s.unwrap_or(0),
                    bundle_id: stored.bundle_id.clone(),
                    publisher_id: stored.publisher_id.clone(),
                });
            }
        }
        hits
    }
}
