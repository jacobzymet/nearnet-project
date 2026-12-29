# When the vault can serve a copy

A valid signature tells the vault who signed a bundle. Serving a page also depends on the publisher's permissions, the request headers and whether the copy is still fresh.

The [policy code](../src/vault/policy.rs) and [store](../src/vault/store.rs) implement the rules in [section 5 of the specification](spec.md).

## 1. Publisher Authority and Cryptographic Verification

- **Domain-separated Ed25519 signatures**:
  - Bundles are verified over `nearnet-bundle-v1\0 || canonical_json(BundlePayload)`.
  - Revocations are verified over `nearnet-revocation-v1\0 || canonical_json(RevocationPayload)`.
  - Public keys must be valid 32-byte (64-character hex) Ed25519 keys.
- **Origin scoping**: Every publisher record binds a `publisher_id` and public key to an explicit set of normalized concrete origins (wildcards are rejected).
- **Continuous verification on read and revalidation**:
  - Every `query` hit and `revalidate` call re-verifies that the item's `publisher_id` still exists, `active == true`, the normalized origin remains in `allowed_origins`, and the current public key's 16-hex-char SHA-256 fingerprint matches `stored.publisher_key_fp`.
  - Deactivating a publisher, narrowing its origin scope, or rotating its key immediately invalidates serving and revalidating previously ingested items from that key/scope (`publisher_denied`).

## 2. Canonical Identifiers and Collision-Free Storage Keys

- **Origin normalization**: Concrete origins are validated as non-empty ASCII host (or `host:port`) strings without whitespace, control characters, wildcards (`*`), userinfo (`@`), path separators (`/`, `\`), query (`?`), fragment (`#`), pipe (`|`), leading/trailing dots, or `..`, and are lowercased.
- **Path normalization**: Concrete item and query paths must start with `/`, contain no whitespace, control characters, backslashes, `?`, `#`, empty segments (`//` or trailing `/` on non-root paths), dot-segments (`.` or `..`), or percent-encoded separators/dots/NULs (`%2f`, `%5c`, `%2e`, `%00`).
- **Bijective storage keys**: Stored items are keyed by `<origin_byte_len>:<normalized_origin><normalized_path>`. Lookups also verify that the stored record's normalized origin and path match the requested tuple.
- **Within-bundle ambiguity**: Bundles containing duplicate normalized item paths are rejected (`duplicate_item_path`).

## 3. Access Control Lists (ACL)

- **Separate operations**: `reach`, `store`, `serve`, and `forward` are evaluated independently on `AclRule`.
  - Example: an origin may permit `reach` and `forward` while denying `store` and `serve` (no-mirror), or permit `reach` and `store` while denying `serve` (staged content).
- **Boundary-aware prefix matching**: Path prefixes match on `/` segment boundaries (`/staged` matches `/staged` and `/staged/doc`, but never `/staged2` or `/staged-public`). Root `/` matches all valid paths.
- **Specificity and conservative intersection**:
  - Matching rules are compared along three specificity axes: `(origin_exact, path_depth, audience_exact)`.
  - A rule strictly dominates another only when it is at least as specific on all three axes and strictly more specific on at least one.
  - All non-dominated (Pareto-maximal) matching rules are combined by logical AND (deny wins on any incomparable or tied conflict).
  - If no rule matches, or if origin, path, or audience is invalid, access is denied by default.
- **Hit-time and revalidation rechecks**:
  - `ingest_bundle` requires both `reach` and `store` for the bundle's audience.
  - `query` rechecks `serve`, `store`, and `reach` on every request; revoking `store` or `reach` denies serving previously stored copies.
  - `revalidate` rechecks `reach` and `store` before refreshing freshness.

## 4. Cache Directives, Freshness, and Private Data Isolation

- **Fail-closed `Cache-Control` parsing**:
  - Directives are parsed with quoted-string awareness; malformed directives, control characters, unclosed quotes, or non-integer delta-seconds are rejected (`cache_control_invalid`).
  - `no-store`, `private` (bare or parameterized), and `no-cache` (bare or parameterized) are unconditionally rejected on ingest and on serve.
  - Explicit positive freshness lifetime is required (`s-maxage` or `max-age`). Missing freshness directives fail closed (`cache_control_missing_max_age`); zero lifetime fails closed (`cache_control_expired_max_age`).
  - Per RFC 9111 Section 5.2.2.10, `s-maxage` overrides `max-age` for the shared archive. Duplicate `max-age` or `s-maxage` directives conservatively take the minimum value.
- **Private principal and online-only isolation**:
  - Items with `private_principal.is_some()` are never ingested, persisted, revalidated, or served, even if `Cache-Control` says `public, max-age=...`.
  - Items with `online_only == true` are never ingested, revalidated, or served.
- **Restrictive updates and empty bundles**:
  - A newer signed item permitted by the reach and store ACLs advances its path watermark even if its representation fails cache policy, freshness, or the private or online-only checks. The vault evicts any older copy and persists only the version for the rejected representation. If the bundle neither stores nor evicts any items (including an empty `items: []` bundle), ingest reports `no_items_stored` even when it has recorded such a version.
  - An ACL-denied update can evict and advance the watermark only for an existing copy bound to the update's audience. This preserves other audiences' copies against updates outside their ACL scope.

## 5. `Vary` Handling and Sensitive Header Protection

- **Fail-closed `Vary` allowlist**:
  - `Vary: *` is rejected (`vary_wildcard_denied`).
  - Only explicit non-credential representation headers are permitted: `accept`, `accept-charset`, `accept-encoding`, `accept-language`, `save-data`, and `x-theme`.
  - All other headers (including `cookie`, `authorization`, `proxy-authorization`, `origin`, `user-agent`, custom auth/session headers) are rejected (`vary_header_denied`).
  - Every declared `vary_headers` entry must have exactly one corresponding `vary_values` entry, and `vary_values` may not contain undeclared or duplicate case-variant keys.
- **Request matching and non-leakage**:
  - Matching is case-insensitive on header name and exact (OWS-trimmed) on value. Duplicate case-variant headers in a request fail closed (`vary_mismatch`).
  - Error messages and denial reasons never print header values or denied sensitive header names.
- **Headerless archive search**:
  - `search` never synthesizes stored `vary_values` into request headers; items with `Vary` requirements are excluded from headerless search results.

## 6. Clock Uncertainty, Expiry, and Revalidation

- **Effective expiration**: For a stored item, `freshness_base = revalidated_at.unwrap_or(issued_at)`, the signed grant expiry is stored immutably as `grant_expires_at`, and `effective_expires_at = min(grant_expires_at, stored_http_expires_at, freshness_base + effective_max_age_s)`.
- **Fail-closed clock uncertainty**:
  - On `ingest_bundle`: rejects `expires_at <= issued_at`, `now + uncertainty >= expires_at`, `issued_at > now + uncertainty`, and items already expired under `effective_expires_at`.
  - On `query`:
    - Denies with `uncertain_clock` if `now < issued_at + uncertainty` or (when revalidated) `now < revalidated_at + uncertainty`.
    - Denies with `expired` if `now >= effective_expires_at`.
    - Denies with `uncertain_clock` if `now + uncertainty >= effective_expires_at`.
- **Revalidation rules**:
  - Status `304` is permitted only while `now < signed_grant.expires_at` (within the original signed grant), `now >= issued_at` (and any prior `revalidated_at`), `new_expires_at > now`, no replacement body is supplied, and the provided `ETag` exactly matches the stored non-empty `ETag`.
  - The HTTPS adapter must pass the actual response policy. A matching 304 with changed or missing `Cache-Control`, any returned `Vary` selector, or a stored variant evicts the item. Reinstatement requires a newer signed export. This conservative subset can reject equivalent header spellings.
  - An accepted `304` refreshes `revalidated_at = Some(now)` (resetting the HTTP `max-age`/`s-maxage` freshness clock) and sets the stored HTTP freshness expiry to `min(new_expires_at, grant_expires_at)`. `grant_expires_at` is never modified, so repeated 304s can refresh HTTP freshness up to, but never beyond, the original signed grant expiration.
  - Status `200` is rejected (`unsigned_body_replacement_denied`): replacing a signed item body requires ingesting a fresh signed bundle.

## 7. Signed Authority Ordering, Replay Protection, and Revocation Redaction

- **Bundles (monotonic version per path)**:
  - A replica tracks the highest accepted version per normalized origin and path, including after eviction. A delayed bundle can still supply a path whose version it advances. Items at or below their path watermark are skipped with `replay_rejected`. A bundle whose valid paths are all stale is rejected.
  - Carriage forwards an unmodified signed bundle only while every item matches a live locally accepted grant. A partially applied bundle with any superseded or disallowed item cannot be forwarded.
  - On upgrade, the former origin-wide watermark becomes a fixed replay floor for that origin. This preserves the replay protection for evicted paths that the old state did not record individually. The origin-wide maximum remains available for status reporting, while later versions advance only the watermarks of the paths they update.
- **Revocations (out-of-order safe, replay-resistant)**:
  - Revocations are monotonically restrictive; an earlier unseen signed revocation (`seq < max_revocation_seq`) arriving out-of-order after a newer unrelated revocation is accepted and applied rather than discarded.
  - Exact replays or duplicate `revocation_id` or `(publisher_id, seq)` for the same origin are rejected (`replay_rejected`).
  - Revocations must specify at least one target (`revoke_bundle_id`, `revoke_path`, or `revoke_before_version`). `revoke_bundle_id` and `revoke_path` may be combined and act as a union of selectors; `revoke_before_version` must be the sole target and must be `>= 1`. The serialized revocation payload plus its 20-byte persisted `ordered_key` must fit within 16 KiB (`revocation_too_large`).
- **Immediate content redaction on revocation**:
  - Applying a revocation clears `body_utf8`, `body_b64`, `title`, `links`, `etag`, `vary_headers`, `vary_values`, and `private_principal` on every matching item. It sets `cache_control = "no-store"` and `online_only = true` before committing the redacted items and the revocation in one transaction.
  - Minimal tombstone metadata (`bundle_id`, `version`, `origin`, `path`) is retained so subsequent queries report `revoked` rather than `miss` while no revoked payload remains on disk.

## 8. Limitations

- **Single variant per canonical `(origin, path)`**: The store holds at most one representation per `(origin, path)` key; multiple simultaneous `Vary` variants for the same path are not co-stored.
- **No heuristic caching or `Expires` header parsing**: Items without an explicit positive `s-maxage` or `max-age` directive are rejected even if an HTTP `Expires` date would otherwise have been present at the origin.
- **Local state integrity**: State persistence relies on local filesystem integrity. Ingestion verifies signatures. Reads recheck publisher status and key fingerprint, ACLs, cache policy, `Vary`, and revocations.
- **Tombstone retention**: The vault retains revocations and path watermarks across restarts. A newer unrevoked item can replace redacted item metadata, while applied revocations remain in the ledger.
- **Clock source trust**: Clock-uncertainty checks depend on the caller-supplied `now` and `clock_uncertainty_s` bounds accurately bounding local clock error relative to the publisher's clock.
- **No signed revalidation receipts**: `revalidate` accepts a local `304` signal bounded by the existing signed grant rather than verifying a fresh origin-signed `304` receipt; stronger freshness attestation requires issuing a new signed bundle.
