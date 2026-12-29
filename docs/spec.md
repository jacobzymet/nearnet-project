# Nearnet Protocol Specification

- **Document Identifier:** `NEARNET-SPEC-0.1`
- **Specification Version:** `0.1` (Experimental)
- **Sub-Protocol Versions:**
  - Core Arrival Timing Primitive: `v1`
  - Gate HTTP `CONNECT` Tunnel Profile: `v1`
  - Peer Federation Wire Protocol: `v1` (`PROTOCOL_VERSION = 1`)
  - Authorized Replica Vault & Action Journal Schema: `v1` (`schema_version = 1`)
  - Carriage Signed-Archive Transport Profile: `v1`
- **Normative Interoperability Vectors:** `data/vectors.json` (verified by `lab/vectors.py`)

Use this specification for wire formats, limits and validation order. It takes precedence over the [federation](federation.md), [authority](authority.md) and [carriage](carriage.md) guides.

## Contents

- [1. Conventions and Terminology](#1-conventions-and-terminology), [2. Core Transmission Timing Primitive](#2-core-transmission-timing-primitive-arrival_us-v1), [3. Gate HTTP CONNECT Tunnel Profile](#3-gate-http-connect-tunnel-profile-v1)
- [4. Peer Federation Wire Protocol](#4-peer-federation-wire-protocol-v1), [5. Authorized Replica Vault and Action Journal](#5-authorized-replica-vault--action-journal-v1), [6. Carriage Signed-Archive Transport Profile](#6-carriage-signed-archive-transport-profile-v1)
- [7. Verified Interoperability Wire Examples](#7-verified-interoperability-wire-examples-datavectorsjson), [8. Scope Boundaries and Known Limitations](#8-scope-boundaries-and-known-limitations), [9. Standards Choices and Citations](#9-standards-choices-and-citations)

---

## 1. Conventions and Terminology

The key words **MUST**, **MUST NOT**, **REQUIRED**, **SHALL**, **SHALL NOT**, **SHOULD**, **SHOULD NOT**, **RECOMMENDED**, **NOT RECOMMENDED**, **MAY**, and **OPTIONAL** in this document are to be interpreted as described in BCP 14 [RFC 2119] [RFC 8174] when, and only when, they appear in all capitals.

Grammar productions use ABNF [RFC 5234]. Multi-byte binary integers are unsigned big-endian (network byte order). Wire timestamps are unsigned 64-bit integer seconds since the Unix epoch (`1970-01-01T00:00:00Z`), except transmission timing primitives which use unsigned 64-bit integer microseconds (`us`).

### 1.1 Roles

1. **Unchanged HTTPS Origin:** Authoritative HTTP/1.1 or HTTP/2 over TLS 1.3 service [RFC 8446] [RFC 9110]. Issues HTTP cache directives [RFC 9111] and confirms writes; holds no implicit mirroring grant.
2. **Ordinary Client / Browser:** Unmodified HTTP/HTTPS user agent configured with an HTTP `CONNECT` proxy and its own private HTTP cache. Never shares private history or credentials with intermediaries.
3. **Gate Forwarder (`gate`):** Fixed-allowlist HTTP `CONNECT` TCP tunnel relay enforcing explicit destination authority allowlists, link pacing, and link-down blocking over opaque TLS bytes.
4. **Federation Peer (`peer`):** Store-and-forward regional node exchanging explicitly granted `public_export` envelopes and withdrawals over mutually authenticated TLS 1.3 (mTLS) with pinned leaf certificates, loop prevention, bounded durable queues, and bounded monotone withdrawal watermarks.
5. **Authorized Replica Vault (`vault`):** Publisher-authorized offline archive and persistent action journal enforcing Ed25519 [RFC 8032] signatures, four-dimensional ACLs (`reach`, `store`, `serve`, `forward`) with Pareto-maximal intersection, strict shared HTTP cacheability and `Vary` allowlisting, clock-uncertainty bounds, monotonic bundle replay protection, immediate redaction on revocation, and an idempotent write action state machine.
6. **Carriage Node (`carriage`):** Composition of `peer` and `vault` carrying strictly typed `CarriageRecord` signed bundles and signed revocations inside federation payloads while disabling blind transport transit (`allow_transit = false`) and rejecting unprotected payloads.

---

## 2. Core Transmission Timing Primitive (`arrival_us` v1)

Defined in `src/lib.rs`:

```text
arrival_us(now: u64, bytes: u64, bps: u64, light_us: u64, up: bool) -> Option<u64>
```

1. If `up == false` or `bps == 0`, return `None`.
2. Compute `tx_us = ceil((bytes * 8_000_000) / bps)` using checked `u64` multiplication (`bytes.checked_mul(8_000_000)?.div_ceil(bps)`). Return `None` on overflow.
3. Return `now.checked_add(tx_us)?.checked_add(light_us)`.

Cold tunnel prediction (`gate predict <light_us> <rate_bps> <bytes> [legs]`):

```text
predict_us = arrival_us(0, bytes, rate_bps, legs * light_us, true)
```

where `legs` defaults to `6` (3 RTTs: TCP/CONNECT setup, TLS handshake, HTTP request/response).

---

## 3. Gate HTTP `CONNECT` Tunnel Profile (v1)

Implemented by `src/gate/{mod,proxy,routes}.rs`; `src/bin/gate.rs` is a thin CLI entrypoint. See [RFC 9110] Section 9.3.6.

### 3.1 Configuration and State Files

- **`<dir>/routes`** (UTF-8 JSON, REQUIRED):
  ```json
  {
    "<authority>": ["<target_ip:port>", <chain_bool>, <one_way_light_us>, <rate_bps>],
    "<chained_authority>": ["<target_ip:port>", true, <one_way_light_us>, <rate_bps>, <path_one_way_us>]
  }
  ```
  Each route MUST specify `rate_bps > 0`. An optional 5th integer `<path_one_way_us>` sets the total one-way light-time budget across this hop and all downstream hops (`>= one_way_light_us`; defaults to `one_way_light_us` when omitted) so asymmetric or multi-hop chains budget enough time for downstream `CONNECT` handshakes and tunnel round trips.
- **`<dir>/down`** (marker file, OPTIONAL): When present, all new and in-progress paced transmissions abort.
- **`<dir>/bytes`** and **`<dir>/chunks`**: ASCII decimal cumulative byte and chunk counters written on each completed paced transmission when `chain_bool == true`.

A chained route MAY instead supply an ordered list of two to four distinct numeric relay addresses in its first field.

```json
{"earth.test:443":[["127.0.0.1:4101","127.0.0.1:4102"],true,12000,100000000]}
```

Listing alternatives asserts that each is independently authorized, subject to the same destination restrictions, and preserves the approved origin-facing egress. Operators MUST omit alternatives where this equivalence cannot be established. Direct destinations MUST have a single address. Malformed lists fail closed. The original single-target encoding remains valid.

### 3.2 Wire Format and State Machine

1. Read client request headers until `0x0D 0x0A 0x0D 0x0A` (`\r\n\r\n`), bounded to `4_096` octets and valid UTF-8.
2. Split request-line by ASCII whitespace. Token 0 MUST equal `"CONNECT"`; any other method closes the connection without a `200` response. Token 1 is `<authority>`.
3. Look up `<authority>` in `<dir>/routes`. If absent, write the 26-byte response `HTTP/1.1 403 Forbidden\r\n\r\n` (`485454502f312e312034303320466f7262696464656e0d0a0d0a`) and close.
4. Paced transmission (`transmit(len)`): verify `routes[authority] == matched_route && !exists("<dir>/down")`, compute `remaining = arrival_us(0, len, rate_bps, one_way_light_us, allowed)`, and sleep in `min(remaining, 100_000)` microsecond quanta while re-checking the predicate after every quantum.
5. Pace `CONNECT <authority> HTTP/1.1\r\nHost: <authority>\r\n\r\n`, dial `<target_ip:port>` (`10 s` connect timeout), forward chained `CONNECT` and require `"HTTP/1.1 200 "` if `chain_bool == true`, pace 39 bytes, and write `HTTP/1.1 200 Connection Established\r\n\r\n` (`485454502f312e312032303020436f6e6e656374696f6e2045737461626c69736865640d0a0d0a`).
6. Relay bytes bidirectionally in `32_768`-byte buffers, pacing each read chunk via `transmit(n)` and shutting down both sockets (`Shutdown::Both`) on EOF or error.

For multiple relays, step 5 starts with the first address on every new tunnel. The gateway MUST pace and meter one `CONNECT` attempt per candidate, including refused dials, and divide the TCP connect timeout equally among candidates. Only connection refusal, connect timeout, host unreachable, or network unreachable before a connected socket exists permits advancing to the next candidate. The forwarder MUST recheck the entire local route and outage marker before sending a `CONNECT`. Exhaustion, local withdrawal, downstream denial, unexpected reply, or disconnection after a successful dial terminates the attempt. An established TLS stream MUST NOT move to another socket; application recovery belongs to the endpoint.

**Verification Test (`lab/failover.py`, non-normative):** To validate these failover rules against live processes, `lab/failover.py` terminates an active relay between origin acceptance and the HTTP response. It checks that a single interrupted write commits once with zero backup traffic, a subsequent read opens a new tunnel over the backup relay, a live `403` refusal halts without fallback, restarting the primary restores primary preference, and losing both relays blocks traffic cleanly. The Mars ingress and Earth egress remain common dependencies in this topology.

### 3.3 Timers and Limits

| Parameter | Value | Enforcement |
|---|---|---|
| Max request/upstream header | `4_096` bytes | Reject + close |
| Header read deadline | `90 s` total before route match; matched path timeout for upstream chained `CONNECT` | Overall wall-clock deadline (`header_with_deadline`) |
| Client / upstream read timeout | `90 s` before route match; `max(90 s, 3 * path_one_way_us + 30 s)` after match | `SO_RCVTIMEO` |
| Client / upstream write timeout | `30 s` before route match; `max(30 s, io_timeout)` after match | `SO_SNDTIMEO` |
| Max concurrent connections | `256` default (`NEARNET_GATE_MAX_CONNECTIONS`) | Non-blocking `503 Service Unavailable` + close at cap |
| Upstream TCP connect timeout | `10 s` | `TcpStream::connect_timeout` |
| Pipe chunk buffer | `32_768` bytes | Per direction |
| Outage / route re-check quantum | `100_000 us` (`100 ms`) | During every `transmit(n)` loop |

The gateway remains an unauthenticated local research forwarder; keep isolated-host and loopback deployment boundaries even with bounded connections, overall header deadlines, and write timeouts.

---

## 4. Peer Federation Wire Protocol (v1)

Implemented by `src/fed/{mod,proto,store,tls}.rs`, `src/fed/node/{mod,session,sync,control}.rs`, and the thin CLI entrypoint `src/bin/peer.rs`. See [federation.md](federation.md) for the standalone federation security reference.

### 4.1 Transport Security (mTLS 1.3 Only)

- **Transport:** TCP with **TLS 1.3 exclusively** [RFC 8446] (`rustls::version::TLS13` on `ring`).
- **Pinned Leaf Trust (`TlsTrustState`):** Both endpoints present X.509 leaf certificates and prove key possession via TLS 1.3 `CertificateVerify`.
  - Inbound (`PinnedClientVerifier`): matches client leaf DER bytes exactly against `peer_certs`; rejects unknown or multi-peer ambiguous certificates with `UnknownIssuer`.
  - Outbound (`PinnedServerVerifier`): matches server leaf DER bytes exactly against `peer_certs[expected_peer_id]`.
  - SNI is fixed to nominal `"nearnet.peer"`; neither SNI nor X.509 CN/SAN is used for authorization.
  - X.509 `notBefore`/`notAfter` timestamps are not evaluated by the pin verifier; revocation is explicit via config update and `reload`.
- **Live Credential Revocation (In-Session):**
  - Inbound sessions retain the client leaf DER and re-verify `tls_state.identify_peer(&client_leaf_der) == Some(auth_peer_id)` before and after reading every frame. If revoked via `reload`, the receiver emits `error(code="credential_withdrawn")`, increments `tls_rejected`, and closes the connection immediately.
  - Outbound sessions retain the server leaf DER and re-verify `tls_state.peer_allows_cert(peer_id, &remote_leaf_der)` plus peer enablement and unchanged `addr` before every frame, closing immediately if trust or configuration changed.

### 4.2 Binary Length-Prefixed Framing

```text
+-----------------------+----------------------------------------+
| Length L (u32 BE, 4B) | UTF-8 JSON Frame Body (L octets)       |
+-----------------------+----------------------------------------+
```

- `1 <= L <= MAX_FRAME_BYTES` (`131_072` bytes). `L == 0` or `L > 131_072` MUST be rejected before body allocation with `error(code="malformed_frame")` and immediate close.
- Body MUST be valid UTF-8 JSON [RFC 8259] matching a `Frame` variant with `deny_unknown_fields`. No trailing newline delimiter is sent on the mTLS wire.

### 4.3 Constants, Limits, and Timers

| Parameter | Value / Default | Scope |
|---|---|---|
| `PROTOCOL_VERSION` | `1` (`u32`) | `hello`, `hello_ack`, `publish`, `withdraw` |
| `MAX_FRAME_BYTES` | `131_072` bytes (128 KiB) | Federation wire body `L` and `MAX_CTL_LINE_BYTES` |
| `MAX_PAYLOAD_BYTES` | `65_536` bytes (64 KiB) | `PublishItem.payload` UTF-8 byte length |
| `MAX_ID_LEN` / `MAX_ROUTE_LEN` | `128` bytes | `id` and `route` fields |
| `MAX_NODE_ID_LEN` | `64` bytes | `node_id`, `origin`, each `path[i]` |
| `MAX_REASON_LEN` | `256` bytes | `WithdrawItem.reason` |
| `MAX_HOPS` | `16` (`u8`) | Max `hop_limit` and max `path.len()` |
| `MAX_FRAMES_PER_CONN` | `256` | Max post-hello frames per mTLS session |
| `IO_TIMEOUT_MS` | `5_000` ms (`5 s`) | Read/write timeout on mTLS and `ctl` sockets |
| Outbound TCP connect timeout | `1_500` ms | `deliver_to_peer` dial timeout |
| `PUBLIC_EXPORT_CLASS` | `"public_export"` | Required `classification` for federation |
| `sync_interval_ms` (default) | `60` ms (floor `20` ms) | Delivery worker wake interval |
| `max_store_items` / `max_store_bytes` | `1_024` / `4_194_304` B | Local active item count / sum of `payload.len()` |
| `max_seen_entries` (default) | `4_096` | Cap on unexpired `seen_items`, active `withdrawals`, and distinct `(origin, route)` watermark slots |
| `max_ttl_s` / `max_item_bytes` | `86_400` s / `65_536` B | Per-peer inbound TTL and payload caps |
| `max_queue_items` / `max_queue_bytes` | `64` / `262_144` B | Per-peer bounded outbound queue (`encoded_len = json.len() + 4`) |

### 4.4 Identifier and Route Grammars (ABNF)

```abnf
node-char = ALPHA / DIGIT / "." / "_" / "-"
node-id   = (ALPHA / DIGIT / "_" / "-") *63node-char

id-char   = ALPHA / DIGIT / "." / "_" / "-" / ":"
item-id   = 1*128id-char      ; MUST NOT contain ".."

rt-char   = %x61-7A / DIGIT / "." / "_" / "-"
rt-seg    = 1*rt-char         ; MUST NOT contain ".."
route     = rt-seg *( "/" rt-seg ) ; max 128 octets
```

Route ACL pattern matching (`route_matches_pattern`): rejects invalid routes; `"*"` matches any valid route; `"<prefix>/*"` matches `"<prefix>/<non-empty>"` on a `/` segment boundary; otherwise exact byte equality.

### 4.5 Frame Types

Discriminator `"type"` (`snake_case`, `deny_unknown_fields`):

1. `hello`: `{"type":"hello","version":1,"node_id":"mars-a"}`
2. `hello_ack`: `{"type":"hello_ack","version":1,"node_id":"mars-b"}`
3. `publish`: `{"type":"publish","version":1,"id":...,"route":...,"origin":...,"seq":1,"classification":"public_export","export_grant":true,"created_at":...,"expires_at":...,"hop_limit":4,"path":["mars-a"],"payload":...}`
4. `withdraw`: `{"type":"withdraw","version":1,"id":...,"route":...,"origin":...,"seq":2,"created_at":...,"expires_at":...,"hop_limit":4,"path":["mars-a"],"reason":"..."}` (`reason` optional, defaults to `""`)
5. `ack`: `{"type":"ack","id":"...","kind":"publish"|"withdraw"}` (sender verifies both `id` and `kind`)
6. `nack`: `{"type":"nack","id":"...","code":"...","detail":"..."}` (session remains open)
7. `error`: `{"type":"error","code":"...","detail":"..."}` (fatal; connection closes)

### 4.6 Validation, Routing, Bounded Persistence, and Error Codes

- **Peer Activeness (`check_peer_active`):** Peer MUST exist in `config.peers` (`unknown_peer`), have `enabled == true` (`peer_disabled`), and have at least one pinned leaf certificate in `tls_state.peer_certs` (`credential_withdrawn`).
- **Inbound `publish` Validation Order:** `check_peer_active` -> `version == 1` (`unsupported_version`) -> `id`/`route`/`origin`/`seq >= 1` (`invalid_envelope`) -> `classification == "public_export" && export_grant` (`non_public_export`) -> `1 <= hop_limit <= 16` (`invalid_envelope`) -> `path` checks (`invalid_envelope`, `loop_detected`, `origin_mismatch`, `identity_mismatch`) -> `payload.len() <= min(peer.max_item_bytes, 65_536)` (`policy_rejected`) -> `expires_at > now_s` (`expired`) -> `expires_at - now_s <= peer.max_ttl_s` (`policy_rejected`) -> `route_allowed(route, peer.allow_import_routes)` (`unauthorized_route`) -> durable store insert (`withdrawn`, `origin_mismatch`, `duplicate_replay`, `store_full`) -> atomic `commit_or_revert` (`storage_error`).
- **Bounded Tombstones and Monotone Watermarks (`src/fed/store.rs`):**
  - `PersistentState` persists `route_withdraw_watermarks: BTreeMap<origin, BTreeMap<route, u64>>`.
  - When a `WithdrawalRecord` expires during `prune_expired`, folding its `seq` into `route_withdraw_watermarks[origin][route]` is limited to a safe ceiling: one below the lowest `seq` of any live item, archive work, or queued publish envelope on the same `(origin, route)` (excluding the withdrawn id). The tombstone is removed only when the watermark reaches the tombstone's full `seq`; otherwise it is retained (possibly after partial watermark advancement) until folding becomes safe.
  - When `withdrawals.len() >= max_seen_entries`, `apply_withdraw` evicts the earliest-expiring safely foldable record (tie-broken by `seq`, then `id`) and folds its `seq` into `route_withdraw_watermarks[origin][route]`; if no record can be safely folded it fails closed with `store_full` rather than dropping protection or withdrawing live items.
  - Local `ctl withdraw` reuses the targeted local item's `seq` when that item is active for the same `origin` and `route`; otherwise it allocates the next local sequence number.
  - Distinct `(origin, route)` watermark slots and unexpired `seen_items` entries are each capped at `max_seen_entries`; exceeding either fails closed with `store_full` rather than silently rolling back watermarks or replay protection.
  - `insert_publish` rejects with `withdrawn` if `id` is in `withdrawals` OR `seq <= route_withdraw_watermark(origin, route)` (when watermark `> 0`).
  - `apply_withdraw` rejects with `duplicate_replay` if `seq <= route_withdraw_watermark(origin, route)` and no active item for `id` remains.
- **Multi-Hop Transit & Outbound Re-Authorization:**
  - Accepted envelopes with `hop_limit > 1` and `ingress.allow_transit == true` are forwarded with `hop_limit - 1` and `path.push(self.node_id)` to enabled peers with pinned certs, `allow_transit == true`, not in `path`, matching `allow_export_routes`. The serialized JSON frame body length `L` MUST be rechecked against `MAX_FRAME_BYTES` (`131_072` B, separately from the 4-byte length prefix) after every path extension; oversized forwarded frames are not enqueued and increment `policy_rejected`.
  - Before every outbound frame (`next_authorized_outbound`), queued envelopes are re-validated against current config, pinned certs, withdrawals, import/export ACLs, transit flags, upstream size caps, and `L <= MAX_FRAME_BYTES`; newly disallowed or permanently unsendable oversized entries (including legacy entries already on disk) are popped and dropped locally so the queue advances. In `carriage`'s verified-transit mode, only the per-peer `allow_transit` flags are waived for payloads accepted by its `payload_policy`; expiry, route ACL, loop, upstream, frame-limit, and size checks still apply.
  - Similarly, local `ctl` `get`/`list`/`status` re-validate imported items via `authorize_item_lookup` against current peer credentials and policy (`status: "unauthorized"` on `get` if revoked by reload).
- **Withdrawal Preemption, Backpressure, & NACK Handling:**
  - Enqueuing a `Withdraw` into a full peer queue evicts oldest pending `Publish` items (`EvictedOldestForWithdraw`). When a target peer queue is already full of withdrawals during relay forwarding, the remaining forwarding obligation is persisted durably in `pending_withdrawals` (bounded globally by `max_seen_entries`) and promoted into the peer queue as slots free up; if neither the peer queue nor the pending buffer can hold the obligation, ingress rolls back and returns a transient `nack(code="store_full")`.
  - Permanent NACK codes popped immediately: `unauthorized_route`, `duplicate_replay`, `stale_sequence`, `withdrawn`, `expired`, `non_public_export`, `policy_rejected`, `invalid_envelope`, `origin_mismatch`, `identity_mismatch`, `loop_detected`, `unsupported_version`. (`stale_sequence` is returned by `apply_withdraw` when `w.seq < item.seq` for an active stored item.)
  - Transient NACK codes retained for retry (closing the current session): `store_full`, `storage_error`, `peer_disabled`, `unknown_peer`, `credential_withdrawn`.
- **Atomic Persistence and Rollback:** `write_atomic` writes `state.json.tmp`, calls `sync_all()`, atomically renames to `state.json`, fsyncs the parent directory, and unlinks the temp file on failure. `commit_or_revert` restores the prior in-memory `PersistentState` on save error.
- **Control Interface (`ctl_addr`):** Enforced numeric loopback address (`127.0.0.1` / `::1`) at startup (`validate_loopback_ctl_addr`) and on accept; `ctl_addr` cannot be changed across `reload`; requests are bounded to `MAX_CTL_LINE_BYTES = 131_072` bytes. Commands: `status`, `publish`, `withdraw`, `get`, `list`, `reload`, `partition`, `heal`, `flush`, `shutdown`.

---

## 5. Authorized Replica Vault & Action Journal (v1)

Implemented by `src/vault/{mod,error,crypto,model,policy,store,storage,ingest,query,actions,cli}.rs`; `src/bin/vault.rs` is a thin CLI entrypoint.

### 5.1 Cryptographic Formats and Domain Separation

- **Signature Algorithm:** Ed25519 [RFC 8032]; PKCS#8 private keys [RFC 5958] (`pkcs8_hex`), 64-char lowercase hex 32-byte public keys (`public_key_hex`), 128-char lowercase hex 64-byte signatures (`signature_hex`).
- **Domain Prefixes (exact ASCII + NUL):**
  - Bundle domain (`18` B): `nearnet-bundle-v1\0` (`6e6561726e65742d62756e646c652d763100`)
  - Revocation domain (`22` B): `nearnet-revocation-v1\0` (`6e6561726e65742d7265766f636174696f6e2d763100`)
- **Signing Input:** `DOMAIN || compact_json(payload)` in exact Rust struct field declaration order (`BundlePayload`, `BundleItem`, `RevocationPayload`) with `vary_values` keys sorted lexicographically.
- **Publisher Key Fingerprint:** `publisher_key_fp = hex(SHA-256(ASCII_bytes(lowercase(public_key_hex))))[0..16]`.

### 5.2 Input Normalization and Collision-Free Storage Keys (`src/vault/policy.rs`)

- **`normalize_origin(origin)`:** Lowercase ASCII authority without control chars, whitespace, `/`, `\`, `?`, `#`, `@`, `*`, `|`, leading/trailing `.`, or `..`; optional `:port` must be non-empty ASCII digits. ACL rules also permit `"*"`.
- **`normalize_path(path)`:** Must begin with `/`; rejects control chars, whitespace, `\`, `?`, `#`, empty segments (`//` or trailing `/` except root `/`), dot-segments (`.`/`..`), and percent-encoded `%2f`, `%5c`, `%2e`, `%00` (case-insensitive). ACL `path_prefix` canonicalizes non-root trailing `/` (`/staged/` -> `/staged`).
- **`normalize_audience(audience)`:** Non-empty, no leading/trailing whitespace, no control chars.
- **Canonical Storage Key (`canonical_item_key`):** Bijective, length-prefixed format preventing origin/path concatenation collisions:
  ```text
  <norm_origin.len()>:<norm_origin><norm_path>
  ```
  Example: `10:earth.test/reference`. Legacy unprefixed `"{origin}{path}"` keys are removed during ingest eviction/overwrite.

### 5.3 Four-Dimensional ACL Resolution (`evaluate_acl`)

Each `AclRule` specifies `(origin, path_prefix, audience, reach, store, serve, forward)`:

1. Invalid `(origin, path, audience)` inputs fail closed (`false`).
2. `path_matches_prefix` is segment-boundary-aware: `/staged` matches `/staged` and `/staged/doc`, never `/staged2` or `/staged-public`; `/` matches any normalized path.
3. Every matching rule gets a 3D specificity vector `(origin_exact: 0|1, path_depth: usize, audience_exact: 0|1)` where `path_depth("/") == 0` and `path_depth("/a/b") == 2`.
4. Filter to **Pareto-maximal** matching rules: rule `a` strictly dominates `b` iff `a >= b` on all three axes and `a > b` on at least one.
5. Apply **conservative intersection (logical AND)** across all non-dominated rules: return `true` iff at least one rule matches AND every non-dominated matching rule allows `op`. Incomparable or tied rules fail closed if any non-dominated rule denies.

### 5.4 Strict Shared `Cache-Control`, Effective Lifetimes, and `Vary` Allowlist

- **`parse_shared_cache_policy(cc)`:** Parses comma-separated directives outside quoted strings and fails closed on:
  - `no-store` (`cache_control_no_store`)
  - `private` (bare or parameterized, `cache_control_private`)
  - `no-cache` (bare or parameterized, `cache_control_no_cache`)
  - malformed tokens, unclosed quotes, or non-numeric delta-seconds (`cache_control_invalid`)
  - missing both `s-maxage` and `max-age` (`cache_control_missing_max_age`)
  - zero effective freshness (`cache_control_expired_max_age`)
  Per [RFC 9111] Section 5.2.2.10, `s-maxage` overrides `max-age` for shared archives; duplicate `s-maxage` or `max-age` directives conservatively take the minimum.
- **Effective Expiration:**
  ```text
  freshness_base = revalidated_at.unwrap_or(issued_at)
  eff_expires_at = min(grant_expires_at, expires_at, freshness_base + effective_max_age_s)
  ```
  `grant_expires_at` is the immutable signed grant expiry; `expires_at` is the stored HTTP freshness cap (equal to the grant at ingest and refreshed by `304` up to `grant_expires_at`).
- **Safe `Vary` Allowlist (`SAFE_VARY_HEADERS`):** Only `accept`, `accept-charset`, `accept-encoding`, `accept-language`, `save-data`, and `x-theme` are permitted. Rejects `*` (`vary_wildcard_denied`), unlisted headers (`vary_header_denied`), undeclared values (`vary_undeclared_value`), missing values (`vary_missing_value`), ambiguous duplicate case-variants (`vary_ambiguous_values`), and duplicate case-variant request headers. Error messages never echo header values or sensitive header names. Headerless `search` skips items with non-empty `vary_headers` or `vary_values`.

### 5.5 Ingest, Query, Revalidation, Revocation, and Action State Machine

- **Ingest (`ingest_bundle(signed, now, clock_uncertainty_s)`):**
  1. Validate non-empty `bundle_id`, `version >= 1`, normalized `origin` and `audience`.
  2. Verify active publisher, `origin` in `allowed_origins`, valid 64-char Ed25519 pubkey, and Ed25519 signature over `BUNDLE_DOMAIN || compact_json(payload)`.
  3. Enforce the migrated legacy origin-wide replay floor (`replay_rejected`).
  4. Collect candidate items: `normalize_path` (skip invalid paths with `invalid_path`), reject duplicate normalized paths (`duplicate_item_path`), compute each path watermark, and skip stale entries (`replay_rejected`). A migrated legacy origin maximum remains a lower bound for all its paths. Reject a bundle with no pending items when any item was skipped as `replay_rejected`.
  5. Clock & grant bounds: require `expires_at > issued_at` (`invalid_grant`), `now + clock_uncertainty_s < expires_at` (`expired_on_ingest`), `issued_at <= now + clock_uncertainty_s` (`future_grant_rejected`), and reject if the bundle is already revoked (`revoked_on_ingest`).
  6. Per-item validation order: `private_principal.is_some()` (`private_principal_denied`) -> `AclOp::Reach` (`acl_reach_denied`) -> `AclOp::Store` (`acl_store_denied`) -> path revocation (`revoked_on_ingest`) -> `validate_item_policy` (`online_only_not_storable`, `Cache-Control` checks, `now + uncertainty >= eff_expires_at` -> `cache_control_expired_max_age`, `Vary` checks).
  7. **Restrictive eviction & empty bundles:** A newer restrictive update can remove an older copy and advances the path watermark even when no body remains. An ACL denial cannot establish a watermark on an unseen path or evict another audience’s copy. A bundle that neither stores nor evicts any item (including an empty `items: []` bundle) returns `no_items_stored`, even when it has recorded a restrictive watermark. The aggregate `max_bundle_version` is diagnostic. See [archive ordering](authority.md) for details.
- **Query (`query(origin, path, audience, now, clock_uncertainty_s, req_headers)`):**
  1. Normalize inputs (`invalid_request_denied`).
  2. Enforce `Serve`, `Store`, and `Reach` ACLs (`acl_serve_denied`, `acl_store_denied`, `acl_reach_denied`).
  3. Lookup `canonical_item_key`. If absent and a path revocation exists, return `revoked`; else `miss`.
  4. Check revocation (`revoked`) before cache checks so redacted tombstones report `revoked`.
  5. Re-verify active publisher, origin scope, and `publisher_key_fp` (`publisher_denied`).
  6. Check audience binding (`audience_denied`), `private_principal` (`private_denied`), `online_only` (`online_only`), and `parse_shared_cache_policy` (`cache_policy_denied`).
  7. Clock-uncertainty and effective expiry checks (fail-closed):
     - `now < issued_at + clock_uncertainty_s` -> `uncertain_clock`
     - `revalidated_at.is_some_and(|r| now < r + clock_uncertainty_s)` -> `uncertain_clock`
     - `now >= eff_expires_at` -> `expired`
     - `now + clock_uncertainty_s >= eff_expires_at` -> `uncertain_clock`
  8. Validate and match `Vary` headers (`vary_policy_denied`, `vary_mismatch`).
  9. Hit returns `status: "hit"`, `allowed: true`, `source: "authorized_archive"`, `age_s = now - freshness_base`, `remaining_s = eff_expires_at - now`, `expires_at = eff_expires_at`.
- **Revalidation (`revalidate`):**
  - **Status `304` only:** Requires non-revoked stored item, active publisher/origin/key-fp, `Reach` and `Store` ACLs, valid cache/vary policy, `now >= issued_at` (and `>= prev_reval`), `now < grant_expires_at` (`grant_expired`), `new_expires_at > now`, `new_body_utf8.is_none()` (`invalid_304`), and exact `ETag` match (`etag_mismatch`). Updates `revalidated_at = Some(now)` and sets the stored HTTP freshness expiry to `min(new_expires_at, grant_expires_at)`, never extending past the original signed grant; the signed grant expiry itself is immutable.
  - The trusted HTTPS adapter MUST supply the observed status, ETag, Cache-Control and Vary fields via `--code`, `--etag`, `--cache-control` and `--vary`. Omit `--vary` only when the response lacks that field. This profile accepts only non-varying representations with an unchanged Cache-Control value after trimming outer whitespace. A matching 304 with a missing or changed policy, a new selector or existing selectors removes the entry and returns `revalidation_policy_changed`. The bundle version watermark survives removal.
  - **Status `200`:** Rejected with `unsigned_body_replacement_denied`. Body updates require a fresh signed bundle.
- **Revocation (`apply_revocation`):**
  - Requires non-empty `revocation_id`, valid `origin`, serialized size plus the 20-byte persisted `ordered_key` `<= 16_384` bytes (`revocation_too_large`), and at least one target (`revoke_bundle_id`, `revoke_path`, or `revoke_before_version`; else `empty_revocation_target`). `revoke_bundle_id` and `revoke_path` may be combined and act as a union of selectors. `revoke_before_version` must be the sole target (it must be `>= 1` and cannot be combined with the other targets; otherwise `invalid_revocation_target`).
  - Verifies active publisher, origin scope, and Ed25519 signature over `REVOCATION_DOMAIN || compact_json(payload)`.
  - Permits out-of-order unseen revocations (`seq < max_revocation_seq`), while rejecting exact duplicate `revocation_id` or duplicate `(publisher_id, seq)` for the same origin (`replay_rejected`).
  - **Immediate redaction (`redact_stored_item`):** In-place wipes `body_utf8`, `body_b64`, `title`, `links`, `etag`, `vary_headers`, `vary_values`, `private_principal`, sets `content_type = "application/x-nearnet-redacted"`, `cache_control = "no-store"`, `online_only = true`, and clears `revalidated_at` on every matching stored item.
- **Action Journal (`ActionRecord`):** Idempotent `action_create` keyed by `action_id`. Legal transitions: `queued -> {in_flight, rejected}`; `in_flight -> {confirmed, uncertain, conflict, rejected}`; `uncertain -> {in_flight, confirmed, conflict, rejected}`; `confirmed -> confirmed` (idempotent). Entering `in_flight` increments `attempts`. Any other transition fails with `invalid_transition`.
### 5.6 Browser Action Profile

A nonblank UTF-8 ID of at most 128 bytes binds one origin, path, JSON payload, and optional unsigned expected revision. The client records the intent before sending; a different binding MUST fail with `idempotency_conflict`. The CLI serializes writers with an exclusive advisory file lock (`.writer.lock`) and commits atomically to `vault.sqlite3` (SQLite rollback journal in `DELETE` mode with `synchronous=EXTRA`; see [`storage.md`](storage.md)). Do not run the embedded carriage store and the standalone CLI against the same state directory.

The cooperating test origin accepts HTTPS `POST` with `Content-Type: application/json` and the console origin. For example, a request to `/api/actions` with body `{"action_id":"a1","expected_revision":0,"payload":{"note":"test"}}` at revision zero commits once and returns HTTP 200 with `{"ok":true,"action_id":"a1","commit_seq":1,"revision":1,"deduplicated":false,"total_commits":1}`. A duplicate returns the original receipt with `deduplicated:true` and the current total. A conflicting binding or stale expected revision returns HTTP 409 with `ok:false`, the action ID, and an error string. The fixture-only Boolean `drop_ack` simulates lost delivery of the first receipt and is outside the intent.

Only the `queued` state may initiate a mutation in this profile. The client MUST persist `in_flight` first. Reconciliation of dispatched intents sends the same ID, payload, and expected revision to the read-only `POST` endpoint `/api/actions/status`. Unknown IDs return HTTP 404 and remain `uncertain`. A successful receipt MUST contain `ok:true`, the matching ID, and positive safe-integer sequence and revision numbers. Missing proof or an ambiguous response MUST NOT complete the action. The journal rejects absent or zero receipt numbers, changed receipts, and receipt fields on non-confirming transitions. The local adapter is trusted to authenticate the HTTPS response; generic web servers need neither endpoint for forwarding.


---

## 6. Carriage Signed-Archive Transport Profile (v1)

Implemented by `src/carriage/{mod,filter,journal,node,control}.rs`; `src/bin/carriage.rs` is a thin CLI entrypoint. Composes `peer` and `vault` into an end-to-end authenticated distribution node:

- **Strict Wire Schema (`CarriageRecord`, `deny_unknown_fields`):** Carried as JSON string inside `PublishItem.payload`:
  - `{"carriage_kind":"signed_bundle","bundle":<SignedBundle>}`
  - `{"carriage_kind":"signed_revocation","revocation":<SignedRevocation>}`
- **Transport Item IDs:** Carriage derives `PublishItem.id` as `<kind>:<norm_origin>:<record_id>` (`bundle:` or `rev:`) whenever `record_id` contains no `:` and the combined string satisfies `fed::proto::valid_item_id`. For Vault-valid IDs containing `:`, spaces, slashes, Unicode, `..`, or exceeding `128` bytes, carriage derives a deterministic `<kind>-sha256:<64-hex>` identifier from length-prefixed `(kind, norm_origin, record_id)`.
- **Custody & Admission Checks:** Before committing a local submission or an inbound `Publish` to the transport journal, a carriage peer MUST parse the typed record, verify publisher identity, signature, and scope, and check replay, freshness, local `reach` and `store` policy, and shared Vault capacity limits (`check_bundle_capacity` for bundles, `check_revocation_capacity` for revocations). It MUST NACK invalid or over-limit inbound records with `policy_rejected` before taking custody. An ACK indicates transport custody; ingestion repeats the checks transactionally, and outbound delivery additionally requires current matching stored grants, `forward` authority, and `L <= MAX_FRAME_BYTES` after path extension. Raw control publications are disabled.
- **Archive retries.** A policy snapshot read failure returns a retryable `storage_error` on ingress and preserves the outbound queue on egress. The transport commits inbox work before acknowledging custody. The vault commits a receipt with the archive update. Recovery checks that receipt before repeating ingestion. Permanent per-record limit rejections (such as a >4,096-byte ledger key or >16 MiB item, or an append-only revocation capacity error) remove the ticket so valid tickets behind it proceed; temporary bundle capacity pressure leaves the ticket deferred while permitting other valid tickets to progress. Queue insertion and completion of the corresponding peer obligation share a transport transaction. If a queue is full, the obligation remains pending subject to expiration, frame-size limits, and current export policy.
- **No Blind Transit:** On startup, `carriage` sets `allow_transit = false` on all underlying `peer` configs. Inbound bundles MUST pass `check_bundle_public_carriable` (`no-store`, `private`, `private_principal`, `online_only` rejected), `AclOp::Reach`, `AclOp::Store`, and `vault.ingest_bundle`. Forwarding (`hop_limit > 1`) additionally requires `AclOp::Forward` (for bundles) or successful `vault.apply_revocation` (for revocations) and forwards the verified `PublishItem` with its original `origin` and `seq`, `path` extended by `self.node_id`, and `hop_limit - 1` to eligible downstream peers not already in `path`. Because carriage enables an internal verified-transit path, outbound authorization skips only the per-peer `allow_transit` flag for payloads accepted by the carriage `payload_policy` (which enforces Forward ACL and permit checks); expiry, route ACL, loop, and upstream checks still apply.
- **Queue Purge on Revocation:** A verified revocation removes matching signed bundles from pending forwarding work and outbound queues. Matching uses the signed origin, bundle, version, and paths. Bytes already in flight cannot be recalled.

---

## 7. Verified Interoperability Wire Examples (`data/vectors.json`)

Verified via `.venv/bin/python lab/vectors.py --verify` against live `gate`, `peer`, and `vault` binaries on `127.0.0.1`:

- **Federation `hello` (`L = 47 = 0x0000002f`):**
  - JSON: `{"type":"hello","version":1,"node_id":"mars-a"}`
  - Hex: `0000002f7b2274797065223a2268656c6c6f222c2276657273696f6e223a312c226e6f64655f6964223a226d6172732d61227d`
- **Federation `hello_ack` (`L = 51 = 0x00000033`):**
  - JSON: `{"type":"hello_ack","version":1,"node_id":"mars-b"}`
  - Hex: `000000337b2274797065223a2268656c6c6f5f61636b222c2276657273696f6e223a312c226e6f64655f6964223a226d6172732d62227d`
- **Federation `ack` (`L = 54 = 0x00000036`):**
  - JSON: `{"type":"ack","id":"vec-weather-001","kind":"publish"}`
  - Hex: `000000367b2274797065223a2261636b222c226964223a227665632d776561746865722d303031222c226b696e64223a227075626c697368227d`
- **Vault Ed25519 Signed Bundle (`bundle-earth-v1`, test key):**
  - `public_key_hex`: `e20e55badd317c34aebaa28d4fe974d77ce6f763fe2e719ae69514466e207ca7`
  - `publisher_key_fp`: `2750c9a196b2e2b2`
  - `SHA-256(BUNDLE_DOMAIN || canonical_json)`: `2e011171b5a538642d6985fcc30ae9caac10bba40c9fa7c6eba62065878db00c`
  - `signature_hex`: `b174005d9ecb9aec3686380236cbcbf24b4cc2e5568ad987c7fee39d91b325322bf7d332e8b771428a2ff9837212d5f242f24900da2938fc2ae3f5e1deef8000`

---

## 8. Scope Boundaries and Known Limitations

1. **Hop-by-Hop vs. End-to-End Authentication:** Standalone `peer` authenticates hops via mTLS 1.3 and validates `path[0] == origin` / `path[last] == auth_peer_id`, without per-item origin cryptographic signatures. End-to-end publisher authentication requires `carriage` (`CarriageRecord` wrapping Ed25519-signed `vault` bundles/revocations).
2. **JSON Serialization Order for `vault` Signatures:** `Vault::sign_bundle` and `Vault::sign_revocation` sign compact `serde_json` output in Rust struct field order rather than [RFC 8785] (JCS) or deterministic CBOR [RFC 8949]. Independent implementations MUST match the field order in Section 5.1.
3. **Pinned Cert Calendar Validity:** `peer` mTLS verifiers compare exact pinned leaf DER bytes and ignore X.509 `notBefore`/`notAfter`; credential retirement requires removing the pin and invoking `reload`.
4. **Loopback Control Interface:** `peer` and `carriage` control ports are unauthenticated plaintext JSON restricted by code to loopback (`127.0.0.1` / `::1`) with line limits of 131,072 bytes for `peer` and 262,144 bytes for `carriage`. Host-local process isolation is the control security boundary.
5. **Single-Variant `vault` Storage Key:** `canonical_item_key` stores at most one representation per `(origin, path)` rather than multiple concurrent `Vary` variants for the same path.
6. **Store Byte Accounting:** `peer` `max_store_bytes` sums `payload.len()`, whereas `max_queue_bytes` sums framed `encoded_len() = json.len() + 4`.
7. **Gate Relay Constraints:** `gate` scales matched-route read/write timeouts to `max(90 s, 3 * path_one_way_us + 30 s)` (`90 s` overall header deadline / `30 s` write timeout before route match), caps concurrent connections (`256` default), supports TCP `CONNECT` only (no UDP/QUIC `CONNECT-UDP` [RFC 9298]), does not authenticate proxy clients (isolated-host/loopback deployment only), and checks `<dir>/routes` during pacing (re-parsing only when the file bytes change).
8. **Strict Version Match:** `hello` / `hello_ack` require `version == 1` with no capability bitmask or version-range negotiation.
9. **BPv7 / ION Interoperability:** Nearnet defines its own mTLS/JSON federation and Ed25519 bundle formats rather than [RFC 9171] CBOR bundles or [RFC 9172] BPSec blocks; interoperability with ION is untested.

---

## 9. Standards Choices and Citations

- **[RFC 2119]** Bradner, S., "Key words for use in RFCs to Indicate Requirement Levels", BCP 14, RFC 2119, March 1997. https://www.rfc-editor.org/rfc/rfc2119
- **[RFC 8174]** Leiba, B., "Ambiguity of Uppercase vs Lowercase in RFC 2119 Key Words", BCP 14, RFC 8174, May 2017. https://www.rfc-editor.org/rfc/rfc8174
- **[RFC 5234]** Crocker, D. and P. Overell, "Augmented BNF for Syntax Specifications: ABNF", STD 68, RFC 5234, January 2008. https://www.rfc-editor.org/rfc/rfc5234
- **[RFC 8259]** Bray, T., Ed., "The JavaScript Object Notation (JSON) Data Interchange Format", STD 90, RFC 8259, December 2017. https://www.rfc-editor.org/rfc/rfc8259
- **[RFC 8785]** Rundgren, A., B. Jordan, and S. Erdtman, "JSON Canonicalization Scheme (JCS)", RFC 8785, June 2020. https://www.rfc-editor.org/rfc/rfc8785
- **[RFC 8949]** Bormann, C. and P. Hoffman, "Concise Binary Object Representation (CBOR)", STD 94, RFC 8949, December 2020. https://www.rfc-editor.org/rfc/rfc8949
- **[RFC 8446]** Rescorla, E., "The Transport Layer Security (TLS) Protocol Version 1.3", RFC 8446, August 2018. https://www.rfc-editor.org/rfc/rfc8446
- **[RFC 8032]** Josefsson, S. and I. Liusvaara, "Edwards-Curve Digital Signature Algorithm (EdDSA)", RFC 8032, January 2017. https://www.rfc-editor.org/rfc/rfc8032
- **[RFC 5958]** Turner, S., "Asymmetric Key Packages", RFC 5958, August 2010. https://www.rfc-editor.org/rfc/rfc5958
- **[RFC 9110]** Fielding, R., M. Nottingham, and J. Reschke, "HTTP Semantics", STD 97, RFC 9110, June 2022. https://www.rfc-editor.org/rfc/rfc9110
- **[RFC 9111]** Fielding, R., M. Nottingham, and J. Reschke, "HTTP Caching", STD 98, RFC 9111, June 2022. https://www.rfc-editor.org/rfc/rfc9111
- **[RFC 9000]** Iyengar, J. and M. Thomson, "QUIC: A UDP-Based Multiplexed and Secure Transport", RFC 9000, May 2021. https://www.rfc-editor.org/rfc/rfc9000
- **[RFC 9001]** Thomson, M. and S. Turner, "Using TLS to Secure QUIC", RFC 9001, May 2021. https://www.rfc-editor.org/rfc/rfc9001
- **[RFC 9298]** Schinazi, D., "Proxying UDP in HTTP", RFC 9298, August 2022. https://www.rfc-editor.org/rfc/rfc9298
- **[RFC 9171]** Burleigh, S., K. Fall, and E. Birrane, "Bundle Protocol Version 7", RFC 9171, January 2022. https://www.rfc-editor.org/rfc/rfc9171
- **[RFC 9172]** Birrane, E. and K. McKeever, "Bundle Protocol Security (BPSec)", RFC 9172, January 2022. https://www.rfc-editor.org/rfc/rfc9172
- **[RFC 2606]** Eastlake 3rd, D. and A. Panitz, "Reserved Top Level DNS Names", BCP 32, RFC 2606, June 1999. https://www.rfc-editor.org/rfc/rfc2606
