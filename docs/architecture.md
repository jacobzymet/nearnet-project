# Nearnet architecture

[Explore the interactive system maps](architecture-explorer.md) in the local dashboard.

[Trace a browser request, a signed delivery or an orbital route](follow-a-request.md).

- **Document Identifier:** `NEARNET-ARCH-0.1`
- **Applies To:** Nearnet `v0.1` (`gate`, `peer`, `vault`, `carriage`, `orbit`, `study`, `trunk`, `replay`)
- **Companion Specifications:** [spec.md](spec.md), [federation.md](federation.md)

---

## 1. Architectural Overview and Trust Boundaries

A gateway can forward encrypted traffic while the link is open. Once the link closes, a browser needs a valid cached response, a publisher-approved replica or a local service that can handle the request on its own.

```text
┌──────────────────────── REGIONAL CELL (e.g., Mars Regional Node) ────────────────────────┐
│                                                                                           │
│  ┌────────────────────┐      HTTP CONNECT       ┌───────────────────┐                     │
│  │  Ordinary Browser  │ ──────────────────────▶ │   Regional Gate   │                     │
│  │ (private HTTP cache│   (opaque TLS 1.3 end   │  (src/gate/)      │                     │
│  │  + local services) │    to end to origin)    └─────────┬─────────┘                     │
│  └─────────┬──────────┘                                   │                               │
│            │ explicit archive/action API                  │ Chained CONNECT               │
│            ▼                                              │ (only during contact)         │
│  ┌────────────────────┐      mTLS 1.3 pinned    ┌─────────┴─────────┐                     │
│  │   Carriage Node    │ ◀─────────────────────▶ │  Regional Peers   │                     │
│  │ (vault + peer)     │   CarriageRecord JSON   │  (src/fed/)       │                     │
│  │ Ed25519 + 4-op ACL │                         └───────────────────┘                     │
│  └────────────────────┘                                   │                               │
└───────────────────────────────────────────────────────────┼───────────────────────────────┘
                                                            │ Deep-Space / Intermittent Link
                                                            │ (light-time, blackouts, caps)
┌─────────────────────────── UPSTREAM DOMAIN (e.g., Earth) ─┼───────────────────────────────┐
│                                                           ▼                               │
│  ┌────────────────────┐      Direct TCP         ┌───────────────────┐                     │
│  │  Unchanged HTTPS   │ ◀────────────────────── │   Upstream Gate   │                     │
│  │  Origin + Publisher│                         │  (src/gate/)      │                     │
│  │  (Ed25519 signer)  │                         └───────────────────┘                     │
│  └────────────────────┘                                                                   │
└───────────────────────────────────────────────────────────────────────────────────────────┘
```

### 1.1 Component Map

Each program starts in `src/bin/`. The code that handles traffic and runs the simulations lives in the modules below.

#### Network processes

| Program | Module | What it checks |
|---|---|---|
| `gate` | `src/gate/` | Opens tunnels to approved destinations. A new tunnel may use a backup relay. An interrupted request is never replayed, and a 403 ends the attempt. |
| `peer` | `src/fed/` | Checks the neighbor's pinned certificate and route permissions. It limits queue size and remembers withdrawals by origin and route after individual records expire. |
| `vault` | `src/vault/` | Checks the publisher's signature, access rules, cache headers and expiry. A valid withdrawal removes the payload. |
| `carriage` | `src/carriage/` | Each hop verifies the signed record and local permissions before storing or forwarding it. The browser demo connects through `lab/demo_suite/live_archive.py`. |

#### Simulations and replay

The gateway and simulators use `arrival_us` in `src/lib.rs` to compute arrival times.

| Module | What it tests |
|---|---|
| `src/orbit/` | When nodes have line of sight and which routes those contacts allow. |
| `src/study/` | How often each policy finishes a task within the regional limits. Runs can resume from CBOR checkpoints. |
| `src/trunk/` | How a shared queue affects each region. Smaller runs compare grouped requests with individual tasks. |
| `src/replay/` | Whether simulated and live peers agree at each checkpoint. Both use the same validators and storage code in `src/fed/`. |

### 1.2 Permissions

A publisher can let a region contact a site without letting it keep a copy. The vault checks four permissions separately.

- **`reach`:** Permission to contact or accept material for an origin/path.
- **`store`:** Permission to persist a publisher-signed public export in local replica storage.
- **`serve`:** Permission to serve stored material to a local audience.
- **`forward`:** Permission to relay verified signed bundles to downstream federation peers.

The vault matches path prefixes at segment boundaries. It compares rules by exact origin, path depth and exact audience. A more specific rule replaces a less specific one only if it is at least as specific on every dimension. All remaining rules must allow the operation. No match means denial. See `src/vault/policy.rs`.

Every `vault` query re-verifies `serve`, `store`, and `reach` ACLs, active publisher status, origin scope, and key fingerprint. Every `vault` ingest enforces `reach` and `store` and evicts a previously stored copy when a newer version fails policy or ACL checks for a permitted/same-audience target (while preserving other-audience copies and avoiding ACL-denial watermarks on unseen paths; see [authority](authority.md)).

---

## 2. Link outages and recovery

### 2.1 What works offline

1. **Autonomous Local Services:** Regional applications with independent local storage, identity providers, and authority operate at local LAN/compute latency, unaffected by external blackouts until a local dependency expires (Section 3.2).
2. **Ordinary Browser Private Cache:** Unmodified [RFC 9111] client caches serve warm resources within `max-age` at zero link bytes.
3. **Authorized Local Archive (`vault` / `carriage`):** Serves Ed25519-verified public bundles for matching `audience` and allowlisted `Vary` headers while `now >= issued_at + clock_uncertainty_s` (and `>= revalidated_at + clock_uncertainty_s` if revalidated) and `now + clock_uncertainty_s < min(grant_expires_at, stored_http_expires_at, freshness_base + effective_max_age_s)` with no applicable revocation. Responses carry explicit provenance (`source: "authorized_archive"`, `publisher_id`, `publisher_key_fp`, `age_s`, `remaining_s`).
4. **Intra-Cell Federation (`peer` / `carriage`):** Regional multi-hop dissemination and revocation propagation continue across pinned local peers during external link blackouts.
5. **Pending writes**. The vault records each request as `queued` with its `action_id` and `expected_revision`. If the reply is lost, the client shows `uncertain` until it can check the outcome.

### 2.2 When contact resumes

1. **Interactive Tunnel Activation (`gate`):** Removing `<dir>/down` and enabling routes activates opaque `CONNECT` tunnels for `online_only`, `no-store`, `private`, or cache-miss HTTPS requests, bounded by causal latency (`>= 6 * light_us` cold 3-RTT).
2. **Archive Refresh and Revalidation (`vault`):** Signed updates advance version watermarks independently for each normalized origin and path. The origin maximum remains available for reporting. HTTP `304 Not Modified` revalidation refreshes `revalidated_at` strictly within the original signed grant (`now < grant_expires_at`; the stored HTTP freshness expiry is capped at `min(new_expires_at, grant_expires_at)` while the signed grant expiry itself never shrinks; exact `ETag` match, no replacement body). Unsigned `200` body replacement is rejected (`unsigned_body_replacement_denied`).
3. **Priority Revocation Drain (`peer` / `carriage`):** Pending `Withdraw` frames evict oldest pending `Publish` frames in full peer queues (`EvictedOldestForWithdraw`), and `carriage` purges queued bundles matching `revoke_bundle_id` while immediately redacting stored payloads in `vault`.
4. **Action Reconciliation (`vault`):** `queued` actions move to `in_flight`, resolving to `confirmed`, `conflict`, or `rejected`. Link loss mid-flight transitions to `uncertain` for idempotent reconciliation (`deduplicated: true`) on the next contact.

---

## 3. Operational Guide

### 3.1 Operating Under Indefinite Isolation

Regional cells MUST be operated assuming external contact could be absent indefinitely:

- **Fail-Closed Expiry vs. Local Authority:** External publisher-signed replicas stop serving once `min(grant_expires_at, stored_http_expires_at, freshness_base + effective_max_age_s)` is reached (`expired`) or overlapped by clock uncertainty (`uncertain_clock`). Material required permanently under indefinite isolation MUST be provisioned under local regional authority rather than overriding expired external grants.
- **Bounded State Under Prolonged Partition:**
  - `peer` enforces `max_store_items`, `max_store_bytes`, `max_queue_items`, `max_queue_bytes`, and `max_seen_entries` across active stores, outbound queues, `seen_items`, `withdrawals`, and `(origin, route)` withdrawal watermark slots.
  - Expired withdrawal tombstones are automatically pruned while folding their sequence monotonically into `route_withdraw_watermarks`, and capacity pressure folds the earliest-expiring tombstone into its watermark rather than dropping revocation protection or growing state unboundedly. If distinct `(origin, route)` watermark slots or unexpired `seen_items` reach `max_seen_entries`, `peer` fails closed (`store_full`) instead of silently rolling back replay/withdrawal protection.
  - Persistence uses temp-file `fsync` + atomic `rename` + parent-dir `fsync` with in-memory rollback (`commit_or_revert`) on save failure.

### 3.2 Local Internet Dependencies and Expiry Hazards

Local services remain functional during external blackouts only until a local dependency expires:

| Dependency | Failure Mode Under Isolation | Required Mitigation |
|---|---|---|
| **DNS Resolution** | Recursive resolvers fail once upstream root/TLD TTLs expire. | Operate local authoritative zones for regional services; mirror the root zone locally per [RFC 8806]; treat serve-stale [RFC 8767] strictly as a temporary grace window. |
| **DNSSEC** | `RRSIG` signatures expire, causing validating resolvers to return `SERVFAIL` [RFC 4035]; root trust-anchor rollover [RFC 5011] stalls. | Sign regional zones with locally managed keys on local renewal cycles; isolate regional trust anchors from Earth root anchors; monitor `RRSIG` margins against max expected blackout duration. |
| **Identity & Auth** | Upstream OIDC/SAML IdPs become unreachable; refresh tokens and remote attestation checks expire. | Run an autonomous local IdP per cell with locally issued tokens and offline-verifiable credentials decoupled from upstream links. |
| **Time & Clock Uncertainty** | Clock drift breaks TLS, DNSSEC, and `vault` freshness checks. | Maintain local stratum-0/1 holdover oscillators distributing time via intra-cell NTPv4 [RFC 5905] or IEEE 1588 PTP. Feed conservative holdover drift into `vault`'s `clock_uncertainty_s` so uncertain grants fail closed (`uncertain_clock`). |
| **TLS Certs & Renewal** | Public CAs and ACME [RFC 8555] fail without Earth reachability; hard-fail OCSP [RFC 6960] or expired CRLs [RFC 5280] reject valid local certs. | Operate a local CA for regional HTTPS; disable hard-fail remote OCSP/CRL fetches for isolated cells. For `peer` mTLS, rotate pins with zero downtime by adding `[old.pem, new.pem]` in `trust_certs` + `reload`, switching local `cert_path`/`key_path` + `reload`, then removing `old.pem` + `reload` (which also immediately drops open sessions using `old.pem` with `credential_withdrawn`). |
| **Software Distribution** | Live package repositories become unreachable; unverified updates risk compromise. | Maintain an offline, cryptographically signed local software mirror using role separation (offline root, snapshot, timestamp, targets keys per [TUF]) with reproducible builds and rollback slots. |
| **Peering & Federation** | Unbounded transit or permissive wildcards risk broadcast storms or unauthorized export. | Pin bilateral mTLS 1.3 leaf certs out of band; restrict `allow_import_routes` / `allow_export_routes` to narrow segment-safe prefixes; use `carriage` (with blind `peer` transit disabled) for multi-hop signed archive distribution. |

### 3.3 When operators disagree

1. **Local Policy Precedence:** Every `peer`, `vault`, and `carriage` node enforces its own local ACLs, TTL caps, and size caps. In `vault`, overlapping or incomparable ACL rules resolve via conservative intersection (deny wins). Policy reloads in `peer` take effect immediately on open sessions, queued outbound envelopes, and local `get`/`list` lookups.
2. **Origin Signature Authority vs. Local Serve Control:** The publisher’s signature establishes the scope of the grant. An operator can withhold local serving by setting `--serve false` on the matching `vault acl-set` rule. Supply the other permissions explicitly when replacing a rule. Local operators cannot forge publisher signatures or replace signed bodies via unsigned `200` revalidation.
3. **Revocation Precedence:** Valid signed revocations immediately redact stored payloads in `vault` and purge queued copies in `carriage`. Out-of-order unseen revocations are accepted so delayed recalls still apply even after newer revocations arrive.
4. **Conflicting edits**. Each write carries an `expected_revision`. If two disconnected clients edit the same revision, a conflicting write ends in `ActionStatus::Conflict` with a `conflict_reason` [Coda 1992].

### 3.4 How to check a region claim

1. **IP Addresses Are Not Secure Region Proof:** Source IP addresses, BGP prefixes, and GeoIP databases can point to the wrong location because of NAT, VPNs, anycast, and chained HTTP `CONNECT` proxies. Security and compliance policies MUST NOT treat IP addresses or unauthenticated forwarding headers as proof of physical region.
2. **What the origin sees**
   - Tunneling an ordinary browser through an upstream `gate` presents the upstream gate's egress IP to the origin. Operators MUST disclose egress gateway identity/jurisdiction and MUST NOT silently reroute traffic across regions.
   - Intermediaries MUST NOT silently substitute archived replicas for live origin responses. Every `vault` hit returns explicit provenance (`source: "authorized_archive"`, `bundle_id`, `publisher_id`, `publisher_key_fp`, `version`, `age_s`, `remaining_s`).
3. **Limits of Region Attestation:**
   - Cryptographic keys (`peer` pinned certs, `vault` Ed25519 keys) prove private-key possession, not physical coordinates.
   - Physics provides only a causal lower bound: observing a fresh unpredictable nonce sooner than `2 * light_us` falsifies physical separation at `c * light_us` (distance-bounding [Brands & Chaum 1993]), whereas artificial delay can always mimic distance. Region labels therefore represent administrative trust scopes backed by key governance and causal checks, not unforgeable physical location proofs.

### 3.5 Deployment on Separate Hosts and Lab Restrictions

#### Separate-Host Deployment
- Isolate upstream `gate`, regional `gate`, `peer`/`carriage` replication nodes, `vault` archive storage, and ordinary client hosts on separate machines or hardened network namespaces.
- Keep `peer` and `carriage` `ctl_addr` bound strictly to loopback (`127.0.0.1` / `::1`, enforced by code); expose only mTLS 1.3 `listen_addr` (pinned clients only) and authorized client-subnet `gate` ports on non-loopback NICs.
- Keep publisher Ed25519 signing keys (`pkcs8_hex`) off replica and relay hosts.

#### Lab Restrictions
- All automated harnesses (`lab/pilot.py`, `lab/federation.py`, `lab/vectors.py`, `lab/batch.py`, `lab/demo.py`, `lab/carriage.py`, `lab/failover.py`, `lab/trunk.py`) bind and dial `127.0.0.1` loopback exclusively, generate disposable short-lived test certificates and test-only Ed25519 keys in temporary directories, use reserved `.test` names [RFC 2606], and evaluate disclosed synthetic workloads only.

---

## 4. Architecture and Operational Citations

- **[RFC 4035]** Arends, R. et al., "Protocol Modifications for the DNS Security Extensions", RFC 4035, March 2005. https://www.rfc-editor.org/rfc/rfc4035
- **[RFC 5011]** StJohns, M., "Automated Updates of DNS Security (DNSSEC) Trust Anchors", STD 74, RFC 5011, September 2007. https://www.rfc-editor.org/rfc/rfc5011
- **[RFC 5280]** Cooper, D. et al., "Internet X.509 Public Key Infrastructure Certificate and Certificate Revocation List (CRL) Profile", RFC 5280, May 2008. https://www.rfc-editor.org/rfc/rfc5280
- **[RFC 5905]** Mills, D. et al., "Network Time Protocol Version 4: Protocol and Algorithms Specification", RFC 5905, June 2010. https://www.rfc-editor.org/rfc/rfc5905
- **[RFC 6960]** Santesson, S. et al., "X.509 Internet Public Key Infrastructure Online Certificate Status Protocol - OCSP", RFC 6960, June 2013. https://www.rfc-editor.org/rfc/rfc6960
- **[RFC 8555]** Barnes, R. et al., "Automatic Certificate Management Environment (ACME)", RFC 8555, March 2019. https://www.rfc-editor.org/rfc/rfc8555
- **[RFC 8767]** Lawrence, D., W. Kumari, and P. Sood, "Serving Stale Data to Improve DNS Resiliency", RFC 8767, March 2020. https://www.rfc-editor.org/rfc/rfc8767
- **[RFC 8806]** Kumari, W. and P. Hoffman, "Running a Root Server Local to a Resolver", RFC 8806, June 2020. https://www.rfc-editor.org/rfc/rfc8806
- **[RFC 9110]** Fielding, R., M. Nottingham, and J. Reschke, "HTTP Semantics", STD 97, RFC 9110, June 2022. https://www.rfc-editor.org/rfc/rfc9110
- **[RFC 9111]** Fielding, R., M. Nottingham, and J. Reschke, "HTTP Caching", STD 98, RFC 9111, June 2022. https://www.rfc-editor.org/rfc/rfc9111
- **[RFC 2606]** Eastlake 3rd, D. and A. Panitz, "Reserved Top Level DNS Names", BCP 32, RFC 2606, June 1999. https://www.rfc-editor.org/rfc/rfc2606
- **[Coda 1992]** Kistler, J. J. and M. Satyanarayanan, "Disconnected Operation in the Coda File System", *ACM TOCS*, Vol. 10, No. 1, pp. 3–25, February 1992. https://www.cs.cmu.edu/~dga/15-849/papers/kistler-coda1992.pdf
- **[Brands & Chaum 1993]** Brands, S. and D. Chaum, "Distance-Bounding Protocols", *EUROCRYPT '93*, LNCS 765, pp. 344–359, Springer, 1994. https://doi.org/10.1007/3-540-48285-7_30
- **[ION / CGR 2013]** Segui, J. S. and S. Burleigh, "Contact Graph Routing Enhancements Developed in ION for DTN", NASA Tech Briefs, September 2013, NTRS 20140001448. https://ntrs.nasa.gov/citations/20140001448
- **[TUF]** Samuel, J., N. Mathewson, J. Cappos, and R. Dingledine, "Survivable Key Compromise in Software Update Systems", *ACM CCS 2010*, pp. 61–72. https://theupdateframework.io/
