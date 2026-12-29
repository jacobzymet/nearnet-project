//! Origin, path, ACL, Cache-Control, Vary, and item policy normalization and evaluation.

use crate::vault::crypto::{hex_decode, sha256_hex};
use crate::vault::model::{
    AclOp, AclRule, BundleItem, PublisherRecord, RevocationPayload, StoredItem,
};
use std::collections::{BTreeMap, BTreeSet};

/// Explicit fail-closed allowlist of non-sensitive representation-negotiation headers
/// permitted in `Vary` for shared authorized archives.
pub const SAFE_VARY_HEADERS: &[&str] =
    &["accept", "accept-charset", "accept-encoding", "accept-language", "save-data", "x-theme"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachePolicy {
    pub max_age_s: Option<u64>,
    pub s_maxage_s: Option<u64>,
    pub effective_max_age_s: u64,
    pub must_revalidate: bool,
    pub is_public: bool,
}

fn is_http_token_byte(b: u8) -> bool {
    matches!(
        b,
        b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.'
            | b'^' | b'_' | b'`' | b'|' | b'~'
            | b'0'..=b'9'
            | b'A'..=b'Z'
            | b'a'..=b'z'
    )
}

fn is_valid_http_token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(is_http_token_byte)
}

fn has_control_chars(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// Validate and canonicalize a concrete origin (lowercase ASCII authority without path/query/userinfo).
pub fn normalize_origin(origin: &str) -> Result<String, &'static str> {
    if origin.is_empty() || has_control_chars(origin) {
        return Err("invalid_origin");
    }
    if origin.bytes().any(|b| {
        b.is_ascii_whitespace() || matches!(b, b'/' | b'\\' | b'?' | b'#' | b'@' | b'*' | b'|')
    }) {
        return Err("invalid_origin");
    }
    if !origin.is_ascii() {
        return Err("invalid_origin");
    }
    let lower = origin.to_ascii_lowercase();
    if lower.starts_with('.') || lower.ends_with('.') || lower.contains("..") {
        return Err("invalid_origin");
    }
    // Optional :port suffix must be digits if present (single colon outside IPv6).
    if let Some((host, port)) = lower.rsplit_once(':')
        && (host.is_empty()
            || host.contains(':')
            || port.is_empty()
            || !port.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("invalid_origin");
    }
    Ok(lower)
}

/// Validate and canonicalize an ACL rule origin ("*" or concrete normalized origin).
pub fn normalize_acl_origin(origin: &str) -> Result<String, &'static str> {
    if origin == "*" {
        return Ok("*".to_string());
    }
    normalize_origin(origin)
}

/// Validate and normalize a concrete request/item path.
/// Rejects relative paths, dot-segments, empty segments (`//`), control chars, query/fragment,
/// backslashes, and percent-encoded path separators or dot-segments.
pub fn normalize_path(path: &str) -> Result<String, &'static str> {
    if !path.starts_with('/') || has_control_chars(path) {
        return Err("invalid_path");
    }
    if path.bytes().any(|b| b.is_ascii_whitespace() || matches!(b, b'\\' | b'?' | b'#')) {
        return Err("invalid_path");
    }
    let lower = path.to_ascii_lowercase();
    if lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains("%2e")
        || lower.contains("%00")
    {
        return Err("invalid_path");
    }
    if path == "/" {
        return Ok("/".to_string());
    }
    // Disallow empty segments (// or trailing /) and dot segments (., ..).
    for seg in path[1..].split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err("invalid_path");
        }
    }
    Ok(path.to_string())
}

/// Validate and normalize an ACL `path_prefix`. Accepts a single trailing `/` on non-root
/// prefixes by canonicalizing `/staged/` -> `/staged` while preserving `/` as root and
/// rejecting empty segments such as `//` or `/staged//`.
pub fn normalize_acl_path_prefix(prefix: &str) -> Result<String, &'static str> {
    if prefix == "/" {
        return Ok("/".to_string());
    }
    if prefix.contains("//") {
        return Err("invalid_path");
    }
    let trimmed = prefix.strip_suffix('/').unwrap_or(prefix);
    normalize_path(trimmed)
}

pub fn normalize_audience(audience: &str) -> Result<String, &'static str> {
    let trimmed = audience.trim();
    if trimmed.is_empty() || trimmed != audience || has_control_chars(trimmed) {
        return Err("invalid_audience");
    }
    Ok(trimmed.to_string())
}

/// Bijective, collision-free storage key for `(origin, path)`.
/// Format: `<origin_byte_len>:<normalized_origin><normalized_path>`.
pub fn canonical_item_key(origin: &str, path: &str) -> Result<String, &'static str> {
    let norm_origin = normalize_origin(origin)?;
    let norm_path = normalize_path(path)?;
    Ok(format!("{}:{}{}", norm_origin.len(), norm_origin, norm_path))
}

/// Legacy key format used only for cleaning up or detecting pre-hardening entries.
pub fn legacy_item_key(origin: &str, path: &str) -> String {
    format!("{origin}{path}")
}

/// Boundary-aware path prefix match on normalized paths.
/// `/staged` matches `/staged` and `/staged/doc`, but NEVER `/staged2` or `/staged-public`.
pub fn path_matches_prefix(norm_path: &str, norm_prefix: &str) -> bool {
    if norm_prefix == "/" {
        return norm_path.starts_with('/');
    }
    if norm_path == norm_prefix {
        return true;
    }
    norm_path.len() > norm_prefix.len()
        && norm_path.starts_with(norm_prefix)
        && norm_path.as_bytes()[norm_prefix.len()] == b'/'
}

fn prefix_depth(norm_prefix: &str) -> usize {
    if norm_prefix == "/" { 0 } else { norm_prefix[1..].split('/').count() }
}

/// Evaluate distinct Reach / Store / Serve / Forward ACL rules with:
/// - strict origin/path/audience validation (fail-closed)
/// - segment boundary-aware prefix matching
/// - Pareto-maximal specificity over `(origin_exact, path_depth, audience_exact)`
/// - conservative intersection (logical AND) across all non-dominated matching rules
/// - default deny when no rule matches.
pub fn evaluate_acl(acls: &[AclRule], op: AclOp, origin: &str, path: &str, audience: &str) -> bool {
    let Ok(norm_origin) = normalize_origin(origin) else {
        return false;
    };
    let Ok(norm_path) = normalize_path(path) else {
        return false;
    };
    let Ok(norm_audience) = normalize_audience(audience) else {
        return false;
    };

    // Collect valid matching rules with their 3D specificity vector.
    let mut matches: Vec<((u8, usize, u8), bool)> = Vec::new();
    for rule in acls {
        let Ok(rule_origin) = normalize_acl_origin(&rule.origin) else {
            continue;
        };
        if rule_origin != norm_origin && rule_origin != "*" {
            continue;
        }
        let Ok(rule_prefix) = normalize_acl_path_prefix(&rule.path_prefix) else {
            continue;
        };
        if !path_matches_prefix(&norm_path, &rule_prefix) {
            continue;
        }
        let Ok(rule_aud) = normalize_audience(&rule.audience) else {
            continue;
        };
        if rule_aud != norm_audience && rule_aud != "*" {
            continue;
        }

        let origin_exact = if rule_origin == norm_origin { 1u8 } else { 0u8 };
        let depth = prefix_depth(&rule_prefix);
        let aud_exact = if rule_aud == norm_audience { 1u8 } else { 0u8 };
        let allowed = match op {
            AclOp::Reach => rule.reach,
            AclOp::Store => rule.store,
            AclOp::Serve => rule.serve,
            AclOp::Forward => rule.forward,
        };
        matches.push(((origin_exact, depth, aud_exact), allowed));
    }

    if matches.is_empty() {
        return false;
    }

    // Filter to Pareto-maximal rules: a rule `a` strictly dominates `b` iff
    // `a` is >= `b` on all three specificity axes and > `b` on at least one.
    let mut maximal_allows = Vec::new();
    for (i, &(spec_i, allow_i)) in matches.iter().enumerate() {
        let dominated = matches.iter().enumerate().any(|(j, &(spec_j, _))| {
            i != j
                && spec_j.0 >= spec_i.0
                && spec_j.1 >= spec_i.1
                && spec_j.2 >= spec_i.2
                && spec_j != spec_i
        });
        if !dominated {
            maximal_allows.push(allow_i);
        }
    }

    // Conservative intersection across all non-dominated matching rules.
    !maximal_allows.is_empty() && maximal_allows.into_iter().all(|a| a)
}

/// Validate a 32-byte Ed25519 public key in hex and normalize to lowercase.
pub fn normalize_pubkey_hex(public_key_hex: &str) -> Result<String, &'static str> {
    let trimmed = public_key_hex.trim();
    if trimmed != public_key_hex || trimmed.len() != 64 {
        return Err("invalid_public_key");
    }
    let bytes = hex_decode(trimmed).map_err(|_| "invalid_public_key")?;
    if bytes.len() != 32 {
        return Err("invalid_public_key");
    }
    Ok(trimmed.to_ascii_lowercase())
}

pub fn publisher_key_fp(public_key_hex: &str) -> String {
    let normalized = public_key_hex.trim().to_ascii_lowercase();
    sha256_hex(normalized.as_bytes())[..16].to_string()
}

pub fn publisher_allows_origin(pub_rec: &PublisherRecord, norm_origin: &str) -> bool {
    pub_rec
        .allowed_origins
        .iter()
        .filter_map(|o| normalize_origin(o).ok())
        .any(|o| o == norm_origin)
}

pub fn verify_active_publisher_for_item(
    publishers: &BTreeMap<String, PublisherRecord>,
    publisher_id: &str,
    norm_origin: &str,
    expected_key_fp: &str,
) -> Result<(), &'static str> {
    let pub_rec = publishers.get(publisher_id).ok_or("publisher_denied")?;
    if !pub_rec.active {
        return Err("publisher_denied");
    }
    if !publisher_allows_origin(pub_rec, norm_origin) {
        return Err("publisher_denied");
    }
    if normalize_pubkey_hex(&pub_rec.public_key_hex).is_err() {
        return Err("publisher_denied");
    }
    if publisher_key_fp(&pub_rec.public_key_hex) != expected_key_fp {
        return Err("publisher_denied");
    }
    Ok(())
}

/// Split HTTP header list on commas outside double-quoted strings.
fn split_cc_directives(input: &str) -> Result<Vec<String>, &'static str> {
    if has_control_chars(input) {
        return Err("cache_control_invalid");
    }
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in input.chars() {
        if in_quotes {
            if escaped {
                cur.push(ch);
                escaped = false;
            } else if ch == '\\' {
                cur.push(ch);
                escaped = true;
            } else if ch == '"' {
                cur.push(ch);
                in_quotes = false;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' {
            cur.push(ch);
            in_quotes = true;
        } else if ch == ',' {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    if in_quotes || escaped {
        return Err("cache_control_invalid");
    }
    parts.push(cur);
    Ok(parts)
}

fn unquote_cc_value(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("cache_control_invalid");
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let Some(inner) = rest.strip_suffix('"') else {
            return Err("cache_control_invalid");
        };
        let mut out = String::with_capacity(inner.len());
        let mut escaped = false;
        for ch in inner.chars() {
            if escaped {
                out.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                return Err("cache_control_invalid");
            } else {
                out.push(ch);
            }
        }
        if escaped {
            return Err("cache_control_invalid");
        }
        Ok(out)
    } else {
        if !is_valid_http_token(trimmed) {
            return Err("cache_control_invalid");
        }
        Ok(trimmed.to_string())
    }
}

fn parse_delta_seconds(val: &str) -> Result<u64, &'static str> {
    if val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
        return Err("cache_control_invalid");
    }
    val.parse::<u64>().map_err(|_| "cache_control_invalid")
}

/// Extract normalized directive names from a `Cache-Control` header using the
/// quote-aware directive splitter shared with strict cache-policy parsing.
pub(crate) fn parse_cc_directive_names(cc: &str) -> Result<BTreeSet<String>, &'static str> {
    let parts = split_cc_directives(cc)?;
    let mut names = BTreeSet::new();
    for raw_part in parts {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        let name_raw = part.split_once('=').map_or(part, |(k, _)| k).trim();
        if !is_valid_http_token(name_raw) {
            return Err("cache_control_invalid");
        }
        names.insert(name_raw.to_ascii_lowercase());
    }
    Ok(names)
}

/// Strictly parse and validate `Cache-Control` for shared offline archive storage/serving.
/// Fail-closed on:
/// - `no-store`, `private` (bare or parameterized), `no-cache` (bare or parameterized)
/// - malformed directives or invalid delta-seconds
/// - missing explicit `s-maxage` / `max-age`
/// - zero effective freshness lifetime (`s-maxage=0` or `max-age=0` when `s-maxage` is absent).
///
/// Per RFC 9111 Section 5.2.2.10, `s-maxage` overrides `max-age` for shared caches;
/// duplicate `max-age` or `s-maxage` directives conservatively take the minimum.
pub fn parse_shared_cache_policy(cc: &str) -> Result<CachePolicy, &'static str> {
    let parts = split_cc_directives(cc)?;
    let mut saw_no_store = false;
    let mut saw_private = false;
    let mut saw_no_cache = false;
    let mut must_revalidate = false;
    let mut is_public = false;
    let mut max_age_s: Option<u64> = None;
    let mut s_maxage_s: Option<u64> = None;
    let mut saw_any = false;

    for raw_part in parts {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        saw_any = true;
        let (name_raw, val_opt) = match part.split_once('=') {
            Some((k, v)) => (k.trim(), Some(unquote_cc_value(v)?)),
            None => (part, None),
        };
        if !is_valid_http_token(name_raw) {
            return Err("cache_control_invalid");
        }
        let name = name_raw.to_ascii_lowercase();
        match name.as_str() {
            "no-store" => saw_no_store = true,
            "private" => saw_private = true,
            "no-cache" => saw_no_cache = true,
            "must-revalidate" | "proxy-revalidate" => must_revalidate = true,
            "public" => is_public = true,
            "max-age" => {
                let v = val_opt.as_deref().ok_or("cache_control_invalid")?;
                let secs = parse_delta_seconds(v)?;
                max_age_s = Some(match max_age_s {
                    Some(prev) => prev.min(secs),
                    None => secs,
                });
            }
            "s-maxage" => {
                let v = val_opt.as_deref().ok_or("cache_control_invalid")?;
                let secs = parse_delta_seconds(v)?;
                s_maxage_s = Some(match s_maxage_s {
                    Some(prev) => prev.min(secs),
                    None => secs,
                });
            }
            _ => {}
        }
    }

    if !saw_any {
        return Err("cache_control_missing_max_age");
    }
    if saw_no_store {
        return Err("cache_control_no_store");
    }
    if saw_private {
        return Err("cache_control_private");
    }
    if saw_no_cache {
        return Err("cache_control_no_cache");
    }

    let effective_max_age_s = match (s_maxage_s, max_age_s) {
        (Some(s), _) => s,
        (None, Some(m)) => m,
        (None, None) => return Err("cache_control_missing_max_age"),
    };

    if effective_max_age_s == 0 {
        return Err("cache_control_expired_max_age");
    }

    Ok(CachePolicy { max_age_s, s_maxage_s, effective_max_age_s, must_revalidate, is_public })
}

/// Compute effective expiration as `min(grant_expires_at, freshness_base + effective_max_age_s)`.
pub fn effective_expires_at(
    grant_expires_at: u64,
    freshness_base: u64,
    effective_max_age_s: u64,
) -> u64 {
    grant_expires_at.min(freshness_base.saturating_add(effective_max_age_s))
}

/// Validate `vary_headers` and `vary_values` against the fail-closed safe allowlist.
/// Returns normalized `(header_name_lower -> trimmed_value)` map.
/// Never includes sensitive header names or values in error codes.
pub fn validate_vary_policy(
    vary_headers: &[String],
    vary_values: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, &'static str> {
    let mut declared = BTreeSet::new();
    for raw in vary_headers {
        if has_control_chars(raw) {
            return Err("vary_invalid");
        }
        for tok in raw.split(',') {
            let name = tok.trim();
            if name.is_empty() {
                return Err("vary_invalid");
            }
            if name == "*" {
                return Err("vary_wildcard_denied");
            }
            if !is_valid_http_token(name) {
                return Err("vary_invalid");
            }
            let lower = name.to_ascii_lowercase();
            if !SAFE_VARY_HEADERS.contains(&lower.as_str()) {
                return Err("vary_header_denied");
            }
            declared.insert(lower);
        }
    }

    let mut normalized_values = BTreeMap::new();
    for (k, v) in vary_values {
        if has_control_chars(k) || has_control_chars(v) || !is_valid_http_token(k.trim()) {
            return Err("vary_invalid");
        }
        let lower = k.trim().to_ascii_lowercase();
        if lower == "*" {
            return Err("vary_wildcard_denied");
        }
        if !SAFE_VARY_HEADERS.contains(&lower.as_str()) {
            return Err("vary_header_denied");
        }
        if !declared.contains(&lower) {
            return Err("vary_undeclared_value");
        }
        if normalized_values.insert(lower, v.trim().to_string()).is_some() {
            return Err("vary_ambiguous_values");
        }
    }

    for req_h in &declared {
        if !normalized_values.contains_key(req_h) {
            return Err("vary_missing_value");
        }
    }

    Ok(normalized_values)
}

/// Match request headers against validated Vary requirements without exposing header values.
pub fn match_vary_headers(
    validated_vary: &BTreeMap<String, String>,
    req_headers: &BTreeMap<String, String>,
) -> bool {
    if validated_vary.is_empty() {
        return true;
    }
    for (vkey, stored_val) in validated_vary {
        let mut matched: Option<&str> = None;
        for (rk, rv) in req_headers {
            if rk.trim().to_ascii_lowercase() == *vkey {
                if has_control_chars(rv) {
                    return false;
                }
                if matched.is_some() {
                    // Ambiguous duplicate case-variant header in request -> fail closed.
                    return false;
                }
                matched = Some(rv.trim());
            }
        }
        match matched {
            Some(req_val) if req_val == stored_val.as_str() => {}
            _ => return false,
        }
    }
    true
}

/// Validate a revocation payload before applying.
pub fn validate_revocation_payload(p: &RevocationPayload) -> Result<String, &'static str> {
    if p.revocation_id.trim().is_empty() || has_control_chars(&p.revocation_id) {
        return Err("invalid_revocation_id");
    }
    let norm_origin = normalize_origin(&p.origin)?;
    let target_count = usize::from(p.revoke_bundle_id.is_some())
        + usize::from(p.revoke_path.is_some())
        + usize::from(p.revoke_before_version.is_some());
    if target_count == 0 {
        return Err("empty_revocation_target");
    }
    // `revoke_bundle_id` and `revoke_path` combine as a union of selectors, but a version bound
    // must stand alone: mixed predicates would otherwise revoke unrelated bundles or paths.
    if p.revoke_before_version.is_some_and(|version| version == 0 || target_count > 1) {
        return Err("invalid_revocation_target");
    }
    if let Some(ref rb) = p.revoke_bundle_id
        && (rb.trim().is_empty() || has_control_chars(rb))
    {
        return Err("invalid_revocation_target");
    }
    if let Some(ref rp) = p.revoke_path {
        normalize_path(rp)?;
    }
    if has_control_chars(&p.reason) {
        return Err("invalid_revocation_reason");
    }
    let encoded_len = serde_json::to_vec(p).map_err(|_| "invalid_revocation")?.len();
    if crate::vault::storage::revocation_record_len(encoded_len)
        > crate::vault::store::MAX_REVOCATION_BYTES
    {
        return Err("revocation_too_large");
    }
    Ok(norm_origin)
}

/// Detect exact replay or duplicate `(publisher_id, seq)` / `revocation_id` for the same origin,
/// while allowing earlier unseen revocations (`seq < max_seq`) to arrive out-of-order.
pub fn is_duplicate_revocation(
    existing: &[RevocationPayload],
    norm_origin: &str,
    incoming: &RevocationPayload,
) -> bool {
    existing.iter().any(|rev| {
        let rev_origin =
            normalize_origin(&rev.origin).unwrap_or_else(|_| rev.origin.to_ascii_lowercase());
        rev_origin == norm_origin
            && (rev.revocation_id == incoming.revocation_id
                || (rev.publisher_id == incoming.publisher_id && rev.seq == incoming.seq))
    })
}

/// Check whether a single revocation matches a given origin/bundle/path/version.
pub fn revocation_matches(
    rev: &RevocationPayload,
    norm_origin: &str,
    bundle_id: &str,
    norm_path: Option<&str>,
    version: u64,
) -> bool {
    let rev_origin =
        normalize_origin(&rev.origin).unwrap_or_else(|_| rev.origin.to_ascii_lowercase());
    if rev_origin != norm_origin {
        return false;
    }
    if let Some(ref rb) = rev.revoke_bundle_id
        && rb == bundle_id
    {
        return true;
    }
    if let (Some(rp), Some(p)) = (rev.revoke_path.as_deref(), norm_path) {
        let norm_rp = normalize_path(rp).unwrap_or_else(|_| rp.to_string());
        if norm_rp == p {
            return true;
        }
    }
    if let Some(vb) = rev.revoke_before_version
        && version < vb
    {
        return true;
    }
    false
}

/// Check whether any path-level revocation applies to `(norm_origin, norm_path)`.
pub fn find_path_revocation(
    revocations: &[RevocationPayload],
    norm_origin: &str,
    norm_path: &str,
) -> Option<String> {
    for rev in revocations {
        let rev_origin =
            normalize_origin(&rev.origin).unwrap_or_else(|_| rev.origin.to_ascii_lowercase());
        if rev_origin != norm_origin {
            continue;
        }
        if let Some(rp) = rev.revoke_path.as_deref() {
            let norm_rp = normalize_path(rp).unwrap_or_else(|_| rp.to_string());
            if norm_rp == norm_path {
                return Some(rev.reason.clone());
            }
        }
    }
    None
}

/// Redact all content and representation fields from a revoked `StoredItem` in place,
/// leaving only the minimal tombstone metadata required to report `revoked` rather than `miss`.
pub fn redact_stored_item(stored: &mut StoredItem) {
    stored.item.body_utf8 = None;
    stored.item.body_b64 = None;
    stored.item.title.clear();
    stored.item.links.clear();
    stored.item.etag = None;
    stored.item.vary_headers.clear();
    stored.item.vary_values.clear();
    stored.item.private_principal = None;
    stored.item.content_type = "application/x-nearnet-redacted".to_string();
    stored.item.cache_control = "no-store".to_string();
    stored.item.online_only = true;
    stored.revalidated_at = None;
}

/// Validate a concrete item's non-ACL storage policy (private_principal, online_only,
/// Cache-Control, effective freshness, and Vary).
pub fn validate_item_policy(
    item: &BundleItem,
    issued_at: u64,
    grant_expires_at: u64,
    now: u64,
    clock_uncertainty_s: u64,
) -> Result<(CachePolicy, BTreeMap<String, String>), &'static str> {
    if item.private_principal.is_some() {
        return Err("private_principal_denied");
    }
    if item.online_only {
        return Err("online_only_not_storable");
    }
    if has_control_chars(&item.content_type)
        || has_control_chars(&item.title)
        || item.etag.as_deref().is_some_and(has_control_chars)
        || item.links.iter().any(|link| has_control_chars(link))
    {
        return Err("invalid_item_metadata");
    }
    let cc = parse_shared_cache_policy(&item.cache_control)?;
    let eff_exp = effective_expires_at(grant_expires_at, issued_at, cc.effective_max_age_s);
    if now.saturating_add(clock_uncertainty_s) >= eff_exp {
        return Err("cache_control_expired_max_age");
    }
    let vary = validate_vary_policy(&item.vary_headers, &item.vary_values)?;
    Ok((cc, vary))
}
