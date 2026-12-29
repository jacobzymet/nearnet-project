# Delivering signed archives

A relay can authenticate the peer that sent a page. How does it know the publisher signed that page, or that it can pass the page on?

[`carriage`](../src/carriage/mod.rs) uses `peer` for transport and `vault` for publisher checks. It disables unchecked transit (`allow_transit = false`). Each hop checks the Ed25519 signature, public sharing rules and operator permissions before storing or forwarding a record.

See the [CLI](../src/bin/carriage.rs), [protocol section 6](spec.md), [test driver](../lab/carriage.py) and [recorded results](../results/carriage.json).

## Architecture

1. **Transport layer (`src/fed`)**:
   - Mutual TLS 1.3 (`fed::tls`) with out-of-band pinned leaf certificate DERs per peer ID; unknown or ambiguous certificates fail the handshake (`tls_rejected`).
   - Length-prefixed JSON wire framing (`fed::proto`) with protocol version, hop limit, loop prevention (`path`), origin checks, and per-peer route ACLs (`allow_import_routes` / `allow_export_routes`).
   - The archive inbox, forwarding work, replay records, and peer queues share the durable federation journal in `fed/state.json`.
   - `carriage` disables blind federation transit and requires archive revocations to use signed `Publish` records.

2. **Verification, ACL, and archive layer (`src/vault`)**:
   - Domain-separated Ed25519 verification (`nearnet-bundle-v1\0` and `nearnet-revocation-v1\0`) bound to registered publisher keys and per-publisher `allowed_origins`.
   - Distinct operator ACLs (`reach`, `store`, `serve`, `forward`) with default deny and conservative resolution of competing rules.
   - Vault persists bundle ordering per normalized origin and path, revocation sequence state, and the archive commit receipt in `vault/vault.sqlite3`.
   - Receiver authorization (`vault.query`) enforced **before serving**: checks `AclOp::Serve`, publisher-signed audience grant, revocation state, expiry, clock uncertainty, non-shareable cache directives, and `Vary` headers.

3. **Eliminating unprotected arbitrary payload sharing**:
   - The `carriage` control API exposes no arbitrary raw `publish` command; callers must supply a typed `SignedBundle` or `SignedRevocation`.
   - On the wire, `PublishItem.payload` must deserialize strictly into `CarriageRecord` (`#[serde(tag = "carriage_kind", deny_unknown_fields)]` with variants `SignedBundle` and `SignedRevocation`).
   - Any raw/unprotected `PublishItem` received over mTLS fails parsing and receives a `policy_rejected` NACK before durable custody.
   - Before storing or sending any `SignedBundle`, every item is checked to confirm it is explicitly public and shareable: items with `Cache-Control: private`, `Cache-Control: no-store`, `private_principal`, or `online_only: true` are rejected (`non_public_item_rejected`) before leaving the node.

## Enforcement Flow

### Sending / Origin Publish (`publish_bundle`)
1. Parse strict `SignedBundle` (reject arbitrary payloads) and derive a bounded deterministic transport ID (`bundle:<norm_origin>:<bundle_id>` when `bundle_id` contains no `:` and the result satisfies `fed::proto::valid_item_id`, or `bundle-sha256:<64-hex>` for Vault-valid IDs containing `:`, spaces, slashes, Unicode, `..`, or exceeding 128 bytes; revocations use `rev:` / `rev-sha256:`).
2. Verify all items are public/shareable (`!no-store`, `!private`, `private_principal.is_none()`, `!online_only`) and check that the serialized frame body fits within `MAX_FRAME_BYTES` (separate from the 4-byte length prefix).
3. Check operator Vault ACLs `AclOp::Reach` and `AclOp::Store` for every item before storing or sending.
4. Verify the signature, authority, ordering, expiry, revocation status, and shared Vault admission capacity limits (`check_bundle_capacity` / `check_revocation_capacity`) against the current Vault. Journal the accepted request before applying it to Vault.
5. Check operator Vault ACL `AclOp::Forward` for every item **before** enqueuing onto `fed` peer queues. If denied, the item may remain stored locally (subject to `serve` ACL) but is never transmitted to peers.
6. Check `fed` per-peer `enabled` and `allow_export_routes`, then durably enqueue `CarriageRecord::SignedBundle` for mTLS delivery. `pending_peers` lists peers whose exports are durably waiting for queue capacity. Local revocation publishes use the same handoff.

### Inbound Relay & Receiver Verification (`process_inbound_items`)
1. Authenticate peer via pinned TLS 1.3 mTLS and `fed` envelope validation (`validate_inbound_publish`, `allow_import_routes`).
2. Parse and preflight the signed record (including shared Vault capacity checks for both bundles and revocations) against the saved Vault. An ACK follows the successful inbox commit; invalid or over-capacity records receive `policy_rejected` before custody.
3. Apply a signed bundle under the current public-only, reach, store, and transactional Vault capacity checks. If the record has hops remaining, every path still qualifies for forwarding, and the serialized body still fits within `MAX_FRAME_BYTES` after extending `path`, decrement the hop limit, keep the original `origin` and `seq`, append the local node id to `path`, and forward the record toward eligible downstream peers not already in `path` (the transport outbound authorization permits these carriage-verified forwards despite `allow_transit = false`).
4. Apply a signed revocation under current publisher authority, capacity, and replay rules. Purge matching queued and pending bundle exports by signed bundle identity or scope. Forward the revocation the same way if the hop limit, frame-size limit, and export route allow it.

### Restart recovery and backpressure

A local publish can return `ok: true` with `status: "accepted_pending"`. The transport journal has accepted the submission and will retry processing it. Keep the returned `fed_id` and journal `ticket`. Use `status` to check recent events for that ID before resubmitting. The pending response leaves storage and forwarding outcomes unspecified because the vault may already have committed the item.

Vault commits a receipt bound to the exact journal entry in the same transaction as each archive mutation. If a restart occurs after that commit, carriage completes the forwarding handoff without reapplying the record. Permanent per-record limit failures (such as a >4,096-byte ledger key or >16 MiB record, or an append-only revocation ledger at capacity) remove the invalid ticket so valid tickets behind it still apply; temporary bundle ledger capacity pressure keeps the ticket deferred without blocking other valid tickets. Each peer queue insertion and the removal of that peer from the pending work commit together. Peers that already received a queue entry therefore keep their progress when a different peer's queue is full.

The inbox and pending forwarding records share the configured `max_store_items` and `max_store_bytes` limits. When the journal reaches either limit, new transport publishes receive a retryable `store_full` NACK. Carriage retries retained work until a peer queue accepts it, export policy or frame-size limits reject it, or the transport expiry passes. The federation worker checks current transport and archive policy again before sending. `status` exposes `archive_inbox_count` and `archive_outbox_count`. The transport replay index remains bounded by `max_seen_entries`.

### Receiver Serving (`query`)
1. Drain and verify any newly arrived inbound mTLS bundles/revocations before answering.
2. Delegate exclusively to `vault.query(...)` so `AclOp::Serve`, audience binding, revocations, expiry, clock uncertainty, and cache policy are enforced before returning content.

## Verified Test Matrix (`lab/carriage.py`)

Topology: three independent Rust `carriage` OS processes (`earth <-> relay <-> mars`) communicating over loopback TLS 1.3 mTLS with disposable synthetic ECDSA P-256 leaf certs and Ed25519 publisher keys.

| Scenario | What is exercised |
|---|---|
| `s1_multihop_verified_carriage_and_receiver_auth` | Multi-hop `earth -> relay -> mars` signed bundle carriage; authorized read (`hit`); default-deny `unlisted-region` (`acl_serve_denied`); publisher audience binding for `guest-region` (`audience_denied`); stored-but-not-servable `/staged/bulletin` (`acl_serve_denied`). |
| `s2_operator_acl_reach_store_and_denied_forwarding` | Origin `reach=false` (`acl_reach_denied`) and `store=false` (`acl_store_denied`) rejected before storing/sending; origin `forward=false` stored locally only (`miss` on `relay`/`mars`); relay `forward=false` verified & stored on `relay` (`hit`) but denied forwarding to `mars` (`miss`). |
| `s3_public_only_and_unprotected_payload_eliminated` | Signed bundles with `private`, `no-store`, `online_only`, or `private_principal` blocked before sending; raw control publish rejected; raw mTLS wire `PublishItem` denied before custody by `relay`; forged signature & unauthorized publisher origin rejected; untrusted mTLS peer cert rejected by TLS 1.3 handshake (`UnknownCA`, `tls_rejected`). |
| `s4_signed_revocation_during_partition_queued_and_delivered` | Partition `relay <-> mars`; confirm `mars` still reads `/public/reference` (`hit`); issue signed revocations `rev-1` (already-delivered `bundle-v1`) and `rev-2` (queued `bundle-v4-pending`) during partition; confirm pending bundle purged and revocations queued on `relay`; heal partition; confirm delivery over mTLS and `/public/reference` now denied (`revoked`). |
| `s5_signed_stale_replay_rejection_after_restart` | Deliver a lower-version bundle for an independent path, restart `mars`, and verify the path survives. Fresh transport IDs still receive `policy_rejected` for stale bundles and revocations. Duplicate transport IDs receive `duplicate_replay`. |

Rust carriage tests inject a journal write failure after the Vault commits, reopen from disk, and exercise retry through a full downstream queue. They also verify recovered revocations purge queued and waiting exports and local publish requests report pending peers.

## Security assumptions and limits

- **Scope**: This integration validates public signed archive carriage and revocation across trusted-operator mTLS relays and edge vaults using synthetic test identities on loopback TCP. It does not implement browser UI integration, HTTP CONNECT tunneling, orbital link scheduling, or user-private session replication.
- **Control plane trust**: The local `carriage` control socket (`127.0.0.1`) and underlying `fed` internal control socket are loopback-only and unauthenticated at the OS socket layer; the host operator and loopback boundary are assumed trusted. In production, control interfaces should use restricted Unix domain sockets with filesystem permissions rather than loopback TCP.
- **Transport and archive acceptance**. The carriage profile checks signatures, publisher scope, revocations, cache directives, freshness and operator policy against a disposable snapshot of the last saved vault before committing the transport journal. A malformed or ineligible payload receives a generic `policy_rejected` NACK. The receiving archive repeats validation on ingest. A transport ACK proves durable custody only. Before sending, the worker also checks forward authority and exact stored grant versions. Changes after a check cannot recall bytes in flight.
- **Revocation propagation policy**: Verified `SignedRevocation` records from trusted publishers propagate along configured `fed` revocation routes (`archive.revocations/*`) without requiring per-path `AclOp::Forward`, so a revocation cannot be accidentally blocked by a narrower content-forwarding ACL. Nodes still require mTLS peer authentication, route ACL allowance, valid Ed25519 signature, publisher origin authority, and unseen `revocation_id` / `(publisher_id, seq)` pairs per origin (out-of-order unseen revocations are accepted while duplicate replays are rejected).
- **Clock and replay assumptions**. Persisted path watermarks and revocation sequence state block stale updates across restarts. This depends on retaining the current Vault database. Expiry enforcement depends on host wall-clock integrity and configured `clock_uncertainty_s`.
- **Payload size cap**: Each carried `SignedBundle` or `SignedRevocation` JSON envelope must fit within `fed::MAX_PAYLOAD_BYTES` (64 KiB). Larger archives would require chunking or external content-addressed blob carriage with signed manifests.
- **Synthetic identities**: All TLS leaf certificates and Ed25519 publisher keys used in `lab/carriage.py` are ephemeral, disposable, and generated inside a temporary directory deleted on exit. No production keys or external endpoints are touched.

## Reproducing

```bash
.venv/bin/python lab/carriage.py
```

This builds `target/debug/carriage`, runs all five integration scenarios, asserts every invariant, and writes the signed-off manifest and metrics to [results/carriage.json](../results/carriage.json).
