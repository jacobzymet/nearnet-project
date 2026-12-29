# Peer federation

Each peer keeps a bounded queue on disk while its next hop is offline. When the link returns, the peers authenticate each other with TLS 1.3 and check which routes they can use. Operators exchange certificate pins directly. There's no central registry or certificate authority.

A trusted connection alone gives a peer no right to copy an archive. See [carriage](carriage.md) for publisher checks and [section 4 of the specification](spec.md) for the wire format, limits and validation order.

## Contents

- [1. Architecture and Trust Boundaries](#1-architecture-and-trust-boundaries), [2. Wire Protocol Specification](#2-wire-protocol-specification)
- [3. Validation, Bounded Watermarks, and Durability](#3-validation-bounded-watermarks-and-durability), [4. Protocol Limits and Defaults](#4-protocol-limits-and-defaults)
- [5. Interoperability Test Vectors](#5-interoperability-test-vectors), [6. Verification Commands](#6-verification-commands)

---

## 1. Architecture and Trust Boundaries

Each federation node runs as an independent OS process (`peer run <data-dir>`) with local configuration (`config.json`), X.509 identity (`cert_path`, `key_path`), and atomic on-disk state (`state.json`).

### 1.1 Out-of-Band Per-Peer mTLS Trust and Live Revocation

- **Transport:** TCP with mandatory **TLS 1.3** (`rustls 0.23` with `ring`; TLS 1.2 and plaintext fallback are disabled on the federation port).
- **Pinned Leaf Certificates:** Operators exchange peer leaf certificates and addresses out of band and list pinned PEM files in `peers.<peer_id>.trust_certs`.
  - Outbound clients verify the server leaf certificate DER bytes against `trust_certs` for the expected `peer_id` plus TLS 1.3 handshake signature verification.
  - Inbound servers require a client certificate, verify the TLS 1.3 signature, and resolve `auth_peer_id` by exact DER match across configured peers. A certificate shared by multiple peer IDs is rejected as ambiguous.
  - TLS SNI (nominal `"nearnet.peer"`) and X.509 CN/SAN are never used for authorization.
- **Zero-Downtime Rotation and Immediate In-Session Revocation:**
  - `trust_certs` accepts multiple certificates per peer, and `ctl {"cmd":"reload"}` atomically updates local identity, trust pins, and peer policies in memory after persisting updated store limits (reverted if disk save fails).
  - **In-session credential check:** Inbound sessions cache the authenticated client leaf DER and re-verify `tls_state.identify_peer(&client_leaf_der) == Some(auth_peer_id)` before and after reading every frame. Removing a pin and invoking `reload` terminates already-open sessions immediately with `error(code="credential_withdrawn")` and increments `tls_rejected`, without waiting for reconnect.
  - Outbound sessions similarly re-verify `tls_state.peer_allows_cert(peer_id, &remote_leaf_der)`, peer enablement, and unchanged peer `addr` before transmitting each frame, breaking the session immediately if trust or configuration changed.
- **Pin Validity Note:** Exact DER pin verification does not check X.509 `notBefore`/`notAfter` calendar timestamps; operators MUST remove expired or compromised pins from `trust_certs` and run `reload`.

### 1.2 Loopback-Enforced Control Boundary

Each node exposes a local management listener (`ctl_addr`, default `127.0.0.1:0`) accepting newline-delimited JSON commands (`status`, `publish`, `withdraw`, `get`, `list`, `reload`, `partition`, `heal`, `flush`, `shutdown`).

For `publish` and `withdraw`, omit optional fields to use defaults. The control listener rejects unknown fields, null values and values of the wrong type. A successful local withdrawal lists any `skipped_peers` and the reason for each omission. If `retry_required` is true, retry the withdrawal once the affected queues have capacity. The local withdrawal remains in effect.

- **Enforced Loopback Binding:** `validate_loopback_ctl_addr` requires a numeric loopback `SocketAddr` (`127.0.0.1` or `::1`) at startup; non-loopback `ctl_addr` values fail startup with `PermissionDenied`. `ctl_accept_loop` also drops any connection whose peer IP is not loopback.
- **Immutable Across Reload & Bounded Lines:** Changing `ctl_addr` or `listen_addr` requires a restart. Control requests are bounded to `MAX_CTL_LINE_BYTES = MAX_FRAME_BYTES` (`131_072` bytes).
- **Security Boundary:** Control commands are unauthenticated on loopback; host/OS user isolation is the operator authorization boundary.

### 1.3 Physical vs. Protocol Connectivity

Network reachability is decoupled from federation authorization:

1. **TCP reachable, mTLS pin absent or withdrawn:** Fails TLS 1.3 handshake (`tls_rejected`) or terminates active sessions with `credential_withdrawn`.
2. **mTLS established, route ACL denied:** Receiver returns `nack(code="unauthorized_route")`; item is neither stored nor forwarded.
3. **Multi-hop mTLS established, transit disabled:** A peer with `allow_transit = false` may store authorized imports locally while refusing to forward them onward.

---

## 2. Wire Protocol Specification

### 2.1 Framing

```text
+-----------------------+----------------------------------------+
| length: u32 (BE, 4 B) | payload: UTF-8 JSON object (length B)  |
+-----------------------+----------------------------------------+
```

- `length == 0` or `length > MAX_FRAME_BYTES` (`131_072` bytes) is rejected before allocating payload memory; receiver sends `error(code="malformed_frame")`, increments `malformed_frames`, and closes the connection.
- Unknown JSON fields are rejected (`#[serde(deny_unknown_fields)]`).

### 2.2 Session Handshake

1. Initiator sends `{"type":"hello","version":1,"node_id":"mars-alpha"}`.
2. Responder verifies `version == 1` (`unsupported_version`) and `hello.node_id == auth_peer_id` (`identity_mismatch`), else emits `error` and closes.
3. Responder replies `{"type":"hello_ack","version":1,"node_id":"mars-beta"}`.
4. Initiator verifies `version == 1` and `hello_ack.node_id == expected_peer_id`.

### 2.3 Message Types

Up to `MAX_FRAMES_PER_CONN` (`256`) envelopes are processed per session; each `publish` or `withdraw` yields a synchronous `ack` or `nack`. Outbound senders require `ack.id == env.id()` AND `ack.kind == expected_kind`.

```json
{"type":"publish","version":1,"id":"pub-doc-01","route":"mars.public/bulletin-01","origin":"mars-alpha","seq":1,"classification":"public_export","export_grant":true,"created_at":1766400000,"expires_at":1766400600,"hop_limit":4,"path":["mars-alpha"],"payload":"sample=610;status=ok"}
{"type":"withdraw","version":1,"id":"pub-doc-01","route":"mars.public/bulletin-01","origin":"mars-alpha","seq":2,"created_at":1766400010,"expires_at":1766403610,"hop_limit":4,"path":["mars-alpha"],"reason":"superseded"}
{"type":"ack","id":"pub-doc-01","kind":"publish"}
{"type":"nack","id":"pub-doc-01","code":"unauthorized_route","detail":"route denied by local import ACL"}
{"type":"error","code":"credential_withdrawn","detail":"peer certificate is no longer trusted"}
```

---

## 3. Validation, Bounded Watermarks, and Durability

### 3.1 Inbound Validation Pipeline

For every received `publish` or `withdraw` from mTLS-authenticated `auth_peer_id`:

1. **Peer activeness (`check_peer_active`):** Peer MUST be configured (`unknown_peer`), `enabled == true` (`peer_disabled`), and have non-empty pinned `trust_certs` (`credential_withdrawn`).
2. **Version & identifier syntax:** `version == 1` (`unsupported_version`), valid `id` (`1..=128` `[A-Za-z0-9._:-]`, no `..`), `route` (`1..=128` `[a-z0-9._/-]`, no leading/trailing `/`, no `//`, no `..`), `origin` and `path` entries (`1..=64` `[A-Za-z0-9._-]`, not starting with `.`), `seq >= 1`, `1 <= hop_limit <= 16`, `reason.len() <= 256`.
3. **Public-export gate (`publish` only):** `classification == "public_export"` and `export_grant == true` (`non_public_export`).
4. **Path authenticity and loop prevention:** Non-empty `path` (`<= 16`), `path[0] == origin` (`origin_mismatch`), `path[last] == auth_peer_id` (`identity_mismatch`), no duplicate hops, and receiver `node_id` absent (`loop_detected`).
5. **Expiry and local caps:** `expires_at > now_unix_s` (`expired`); for `publish`, `payload.len() <= min(peer.max_item_bytes, 65_536)` and `expires_at - now_unix_s <= peer.max_ttl_s` (`policy_rejected`).
6. **Import route ACL:** `route` MUST match `peer.allow_import_routes` (`unauthorized_route`). Supports exact match, segment-safe `<prefix>/*`, or `*`. Default is empty (deny all).
7. **Replay, bounded tombstones, and monotone watermarks (`src/fed/store.rs`):**
   - `publish`: rejected with `withdrawn` if `id` has an active tombstone in `withdrawals` OR `seq <= route_withdraw_watermark(origin, route)` (when watermark `> 0`); rejected with `origin_mismatch` if `id` was seen with a different `origin`; rejected with `duplicate_replay` if already in `seen_items`; rejected with `store_full` if unexpired `seen_items`, `items`, or `store_bytes` would exceed capacity.
   - `withdraw`: rejected with `origin_mismatch` if an existing item, seen record, or tombstone for `id` has a different `origin`; rejected with `stale_sequence` if `w.seq < item.seq` for an active stored item; rejected with `duplicate_replay` if already in `withdrawals` or if `seq <= route_withdraw_watermark(origin, route)` and no active item for `id` remains. On acceptance, removes any active item and queued outbound `publish` envelopes for `id`, reserves a watermark slot for `(origin, route)`, and stores a bounded `WithdrawalRecord`.
   - **Bounded tombstone compaction:** Expired withdrawal tombstones are pruned by `prune_expired` while folding `rec.seq` monotonically (`max`) into `route_withdraw_watermarks[origin][route]`, but only up to a safe ceiling one below the lowest `seq` of any live item, archive work, or queued publish envelope on the same `(origin, route)` (excluding the withdrawn id). A tombstone is removed only when the watermark reaches its full `seq`; otherwise it is retained until folding becomes safe, preventing both stale resurrection and over-withdrawing live unrelated items. If `withdrawals.len() >= max_seen_entries`, `apply_withdraw` evicts the earliest-expiring safely foldable record (tie-broken by `seq`, then `id`) and folds its `seq`; if none can be safely folded it fails closed with `store_full`. Local `ctl withdraw` reuses the targeted local item's `seq` when that item is active for the same `origin` and `route`. Distinct `(origin, route)` watermark slots are capped at `max_seen_entries`; exceeding the cap fails closed with `store_full` rather than rolling back an existing watermark.
   - **Unexpired `seen_items` cap:** If `seen_items.len() >= max_seen_entries`, expired entries are pruned first; if still at capacity, `insert_publish` fails closed with `store_full` rather than silently dropping replay protection.

### 3.2 Multi-Hop Forwarding and Dynamic Re-Authorization

- **Enqueue on inbound accept:** Accepted envelopes with `hop_limit > 1` and `ingress.allow_transit == true` are forwarded with `hop_limit - 1` and `path.push(self.node_id)` to every peer `P` where `P != auth_peer_id`, `P` is not in `path`, `check_peer_active(P)` succeeds, `P.allow_transit == true`, and `route` matches `P.allow_export_routes`. After extending `path`, the serialized JSON body length `L` is rechecked against `MAX_FRAME_BYTES` (`131_072` B, separate from the 4-byte length prefix); oversized forwarded envelopes are not enqueued and increment `policy_rejected`.
- **Outbound re-authorization (`next_authorized_outbound`):** Before transmitting any queued envelope, the node promotes any eligible `pending_withdrawals` into the peer queue and re-checks expiry, `L <= MAX_FRAME_BYTES`, target `check_peer_active`, `allow_export_routes`, `public_export`, withdrawal status, `allow_transit` on both upstream and target peers, upstream `allow_import_routes`, and upstream `max_item_bytes`. Envelopes invalidated by a policy reload, withdrawal, or frame size limit (including permanently unsendable entries already on disk) are popped and dropped locally without transmission so subsequent queued items advance. In `carriage`'s internal verified-transit mode (used with `payload_policy` enforcing signed-record Forward ACL and permit checks), only the per-peer `allow_transit` check is waived for payloads accepted by that policy; all other checks remain.
- **Local lookup re-authorization (`authorize_item_lookup`):** `ctl` `get`, `list`, and `status` re-check imported items against current import-peer credentials, enablement, `allow_import_routes`, `max_item_bytes`, and `max_ttl_s`. `get` returns `status: "unauthorized"` if an imported item is no longer authorized after reload.

### 3.3 Atomic Persistence, Rollback, and Queue Delivery

- **Crash-safe persistence:** `write_atomic` writes `state.json.tmp`, calls `sync_all()`, renames to `state.json`, fsyncs the parent directory, and removes `state.json.tmp` on error. State mutations use `commit_or_revert(backup)`, restoring in-memory state if disk persistence fails (emitting transient `nack(code="storage_error")` on inbound frames).
- **Bounded queues, withdrawal preemption, and durable backpressure:** Expired queue and pending entries are pruned before enqueue. Full queues drop `publish` (`queue_full_drops++`), whereas `withdraw` evicts oldest pending `publish` items (`EvictedOldestForWithdraw`) so revocations are not starved. When an inbound relayed `withdraw` encounters a downstream peer queue already full of withdrawals, the node durably persists the remaining forwarding obligation in `pending_withdrawals` (bounded globally by `max_seen_entries`) and promotes it into the peer queue as soon as a slot opens (including across restarts). If neither the peer queue nor the bounded pending buffer can accept the obligation, ingress rolls back and returns a transient `nack(code="store_full")` so the upstream peer retains and retries the withdrawal.
- **Delivery outcomes:**
  - Matching `ack(id, kind)` pops head and increments `delivered_out`.
  - Permanent `nack` (`unauthorized_route`, `duplicate_replay`, `stale_sequence`, `withdrawn`, `expired`, `non_public_export`, `policy_rejected`, `invalid_envelope`, `origin_mismatch`, `identity_mismatch`, `loop_detected`, `unsupported_version`) pops head and increments `remote_nacks`.
  - Transient `nack` (`store_full`, `storage_error`, `peer_disabled`, `unknown_peer`, `credential_withdrawn`), I/O error, TLS rejection, or partition retains the envelope for retry on subsequent `sync_interval_ms` cycles.

### 3.4 Signed Carriage Layer (`src/carriage/`)

Standalone `peer` provides hop-by-hop mTLS authentication without origin payload signatures. Deployments requiring end-to-end publisher authentication and four-dimensional `reach`/`store`/`serve`/`forward` enforcement run `carriage`, which wraps `peer` + `vault`, sets `allow_transit = false` on the underlying `peer` links, rejects any payload outside strict `CarriageRecord` (`signed_bundle` / `signed_revocation`), purges raw payloads from `fed` after processing, and only forwards verified, ACL-authorized records.

---

## 4. Protocol Limits and Defaults

| Parameter | Value / Default | Unit | Enforcement |
|---|---|---|---|
| `PROTOCOL_VERSION` | `1` | version | `hello`, `hello_ack`, `publish`, `withdraw` |
| `MAX_FRAME_BYTES` / `MAX_CTL_LINE_BYTES` | `131_072` (128 KiB) | bytes | Wire JSON body `L` before allocation (separate from 4 B prefix); bounded `ctl` line read |
| `MAX_PAYLOAD_BYTES` | `65_536` (64 KiB) | bytes | Local publish & inbound validation |
| `MAX_ID_LEN` / `MAX_ROUTE_LEN` | `128` | bytes | `id` and `route` validators |
| `MAX_NODE_ID_LEN` | `64` | bytes | `node_id`, `origin`, `path` elements |
| `MAX_REASON_LEN` | `256` | bytes | `withdraw.reason` |
| `MAX_HOPS` | `16` | hops | `hop_limit` and `path.len()` |
| `MAX_FRAMES_PER_CONN` | `256` | frames | Per-session loop bound |
| `IO_TIMEOUT_MS` | `5_000` | ms | mTLS and `ctl` socket read/write timeout |
| `max_queue_items` / `max_queue_bytes` | `64` / `262_144` | items / B | Per-peer durable outbound queue |
| `max_store_items` / `max_store_bytes` | `1_024` / `4_194_304` | items / B | Local active store (payload bytes) |
| `max_seen_entries` | `4_096` | entries | Bound on `seen_items`, active `withdrawals`, and `(origin, route)` watermark slots |
| `max_ttl_s` | `86_400` | seconds | Per-peer inbound remaining-TTL cap |

---

## 5. Interoperability Test Vectors

Executable vectors are stored in `data/vectors.json` and exercised against live binaries on `127.0.0.1` via `.venv/bin/python lab/vectors.py --verify`.

### 5.1 Wire Framing Vectors

- **Valid `hello` (47-byte JSON body):**
  - Prefix (u32 BE hex): `0000002f`
  - Body: `{"type":"hello","version":1,"node_id":"mars-a"}`
- **Oversize header (`131_073` B):** `00020001` -> `error(code="malformed_frame")` + close without allocating.
- **Empty header (`0` B):** `00000000` -> `error(code="malformed_frame")` + close.

### 5.2 Route ACL Vectors

| Route | Pattern | Match | Rationale |
|---|---|---|---|
| `mars.public/bulletin-01` | `mars.public/*` | Allow | Segment boundary `/` matches |
| `mars.public/a/b` | `mars.public/*` | Allow | Nested sub-route |
| `mars.public2/bulletin-01` | `mars.public/*` | Deny | Segment boundary prevents prefix confusion |
| `mars.public` | `mars.public/*` | Deny | Missing child segment |
| `../etc/passwd` | `*` | Deny | Invalid route (`..`) |
| `mars//public` | `*` | Deny | Invalid route (`//`) |

### 5.3 Adversarial Envelope Vectors

| Vector | Input / Condition | Expected Wire Result |
|---|---|---|
| Non-public export | `classification: "private"` or `export_grant: false` | `nack(code="non_public_export")` |
| Unauthorized route | Route outside `allow_import_routes` | `nack(code="unauthorized_route")` |
| Spoofed sender hop | `path[last] != auth_peer_id` | `nack(code="identity_mismatch")` |
| Loop injection | Receiver `node_id` in `path` | `nack(code="loop_detected")` |
| Unknown JSON field | Extra key in frame | `error(code="malformed_frame")` + close |
| Expired item | `expires_at <= now_unix_s` | `nack(code="expired")` |
| Duplicate replay | Resend previously seen `id` | `nack(code="duplicate_replay")` |
| Forged withdrawal | Different `origin` for existing `id` | `nack(code="origin_mismatch")` |
| Resurrection after withdrawal / expiry | Publish with withdrawn `id` or `seq <= route_withdraw_watermark` | `nack(code="withdrawn")` |
| Live pin removal on open session | Remove peer cert + `reload` mid-session | `error(code="credential_withdrawn")` + close |

---

## 6. Verification Commands

```bash
cargo test --locked
.venv/bin/python lab/vectors.py --verify
.venv/bin/python lab/federation.py
```

`lab/federation.py` writes sanitized multi-process scenario results (excluding keys, certs, and host paths) to `results/federation.json`.
