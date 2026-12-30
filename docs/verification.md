# Running the checks

After [setup](../README.md#setup-and-command-reference), run `make check` (also available as `make test`) and `make lint`. If a check fails, use the table to find its command and expected output. [Past runs](provenance.md) include timings and historical reference results.

These checks cover the local experiments. They don't establish that Nearnet is safe to deploy on a spacecraft.

## Checks and expected results

| Requirement | Executable Check | Evidence / Artifact | Expected / Observed Outcome |
|---|---|---|---|
| **Pre-run artifact integrity** (checked-in results match deterministic CSV/figure/TeX rendering right after clone) | `bash scripts/verify.sh --pre-check` (`.venv/bin/python lab/analyze.py --check`) | `results/{summary,profiles,pilot,physical,censored,demo,federation,carriage,replay,failover,trunk,geometry}.json`, `results/*.csv`, `paper/generated/` | Exit 0; all 12 recorded JSON files present/passing, evidence unit tests pass, and byte-for-byte SHA-256 match against re-rendered artifacts |
| **Core timing, simulator & security unit tests** (`arrival_us`, CBOR checkpoint equivalence, shared FIFO trunk invariants, blackout/queueing, `fed`/`vault`/`carriage`/`orbit`/`replay`/`gate` invariants) | `cargo test --locked` | Rust unit tests in library modules under `src/` (`src/tests.rs`, `src/*/tests.rs`, and module tests); `src/bin/*.rs` are thin CLI entry points | Exit 0; all unit and property tests pass with 0 failures |
| **Orbital timing, CGR and Direct Live routing** (exact 1-tick analytic bounds + brute-force DFS comparison) | `./target/debug/orbit verify` | JSON report to stdout | Exit 0; `"passed": true`, 2/2 analytic 1-tick checks, 60 graphs / 240 queries per policy (480 comparisons), 0 mismatches |
| **Scheduled carriage (3-node mTLS + vault)** (public-only filter, `reach`/`store`/`serve`/`forward` ACLs, revocation; see [`carriage.md`](carriage.md)) | `.venv/bin/python lab/carriage.py --no-write` (`lab/carriage.py` to record) | `results/carriage.json` | Exit 0; `"all_passed": true` across earth ↔ relay ↔ mars scenarios |
| **Wire & cryptographic interop vectors** (`arrival_us`, `gate`, `peer` framing, `vault` Ed25519/ACL/revocation/replay) | `.venv/bin/python lab/vectors.py --verify` | `data/vectors.json`, stdout JSON | Exit 0; `"ok": true`, byte-for-byte match against live `gate`, `peer`, `vault` binaries |
| **Decentralized mTLS federation** (per-peer pinned ECDSA P-256 without central CA, route ACLs, transit/loop limits; see [`federation.md`](federation.md)) | `.venv/bin/python lab/federation.py --no-write` (`lab/federation.py` to record) | `results/federation.json` | Exit 0; 10/10 scenarios pass, including two-way Mars–station peering with Earth offline |
| **Matched virtual & live peer transport replay** (compares virtual contact delivery against live `peer`/`replay` transport) | `.venv/bin/python lab/replay.py --no-write` (`lab/replay.py` to record) | `results/replay.json` | Exit 0; virtual and live peer transport checks pass across all 6 barriers |
| **Redundant relay failover & standalone local HTTPS** (new-tunnel failover to approved backup relay, lost write stays uncertain with 1 commit, live 403 stops without fallback, ordinary local HTTPS without bridge) | `.venv/bin/python lab/failover.py --no-write` (`lab/failover.py` to record) | `results/failover.json` | Exit 0; `"passed": true`, `writes == 1`, `denied_without_fallback == true`, `ordinary_local_without_bridge == true` |
| **Shared-link FIFO trunk contention up to 2B represented users** (310 runs across 11 cases, cohort-vs-detailed validation across 100 pairs, shared FIFO vs. matched independent capacity; see [`trunk.md`](trunk.md)) | `.venv/bin/python lab/trunk.py --no-write --skip-build` (`lab/trunk.py` to record) | `results/trunk.json` | Exit 0; 6/6 checks pass, 310/310 runs conserved, byte-exact seed-101 replay, [completion differences against the detailed model](trunk.md#41-overlapping-scale-validation-cohort-vs-detailed-100-paired-runs) |
| **Expanded browser, live signed carriage & vault suite** (3-hop gateway, offline cache, live 3-process Rust mTLS carriage delivery & disconnected revocation, labeled seeded archive, Ed25519, `Vary`, uncertain clock, 304 revalidation, HTTP 410 revocation, replay rejection, idempotent actions; see [`demo.md`](demo.md), [`authority.md`](authority.md)) | `.venv/bin/python lab/demo.py --test --out /tmp/demo.json` (`--test` to record) | `results/demo.json` | Exit 0; 13/13 checks pass, including live empty-Mars carriage delivery (`404 -> 200 -> 410`), mismatched receipt rejection, read-only reconciliation after reload, and eviction on changed 304 policy |
| **Loopback browser pilot & causal bounds** (`>= causal floor - 5 ms`, within `max(250 ms, 25%)`, 0-byte warm cache hit, outage blocking, `wrong.test` TLS rejection) | `.venv/bin/python lab/record.py pilot` | `results/pilot.json` | Exit 0; `cache_bytes == 0`, `blocked == true`, `identity` contains `SSL_ERROR_BAD_CERT_DOMAIN` |
| **Unscaled Earth–Mars light-time probe** (182 s one-way) | `.venv/bin/python lab/record.py physical` | `results/physical.json`, `results/censored.json` | <!-- BEGIN physical probe -->Neither request completed. On macOS Apple M4 Pro, Firefox reported `NS_ERROR_NET_TIMEOUT` at 30.40 s. In `results/censored.json`, Playwright stopped waiting at 75.00 s.<!-- END physical probe --> |
| **Multi-fidelity batch & analysis regeneration** (`flow` 10 seeds, `packet` 2 seeds, `aggregate` 2 seeds -> analysis -> check) | `make batch && make analyze` | `tmp/{flow,packet,aggregate}.jsonl`, `results/profiles.json`, `results/summary.json`, `results/*.csv`, `paper/generated/` | Exit 0; all seven batch resource and policy checks pass; regenerated outputs pass `--check` |
| **Dashboard TypeScript build, unit tests & Playwright smoke test** (local `npm` inside `dashboard/` + `dashboard/server.py` + `orbit`) | `cargo build --locked --release --bin orbit && npm --prefix dashboard run typecheck && npm --prefix dashboard run build && npm --prefix dashboard test && .venv/bin/python dashboard/test_server.py && .venv/bin/python dashboard/smoke_test.py` | `dashboard/dist/app.{js,css}` | Exit 0; unit & server tests pass, 0 TypeScript errors, 4 policies rendered, 3D canvas & CDF chart verified, 0 console/page errors |
| **NASA/JPL Horizons geometry cross-check** (optional online check, see [orbit.md](orbit.md)) | `.venv/bin/python lab/validate_horizons.py` | `results/geometry.json` | 28 comparisons, maximum position error 3.98%, maximum range error 1.70%, no position errors above 5% |
| **License and attribution inventory** (Rust crates, npm packages, Python lab dependencies) | `.venv/bin/python lab/licenses.py --verify` (`make licenses`) | `THIRD_PARTY.md`, `NOTICE`, `licenses/` | Exit 0; lockfile inventory matches preserved license texts and notices |
| **Paper compilation (`latexmk`)** | `bash paper/build.sh` | `output/pdf/nearnet.pdf` | Exit 0; `output/pdf/nearnet.pdf` built cleanly with `lmodern` and all generated figures |

---

## Measured Resource Footprint (Recorded Host)

The [regional profiles](../results/profiles.json) identify the host and toolchain for each study run. Times are single observations. Peak resident memory uses decimal MB. For carriage and Firefox, the value is the largest child RSS, not the combined footprint of concurrent processes. A dash means the manifest omits that measurement.

<!-- BEGIN recorded resources -->
| Workload | Wall time | CPU time | Peak RSS | Source |
|---|---:|---:|---:|---|
| Study (flow, 10 seeds) | 4.14 s | 0.92 s | 3.18 MB | [`profiles.json`](../results/profiles.json) |
| Study (packet, 2 seeds) | 0.24 s | 0.21 s | 2.93 MB | [`profiles.json`](../results/profiles.json) |
| Study (aggregate, 2 seeds) | 0.21 s | 0.18 s | 3.03 MB | [`profiles.json`](../results/profiles.json) |
| Trunk (310 runs) | 5.08 s | 4.93 s | 10.47 MB | [`trunk.json`](../results/trunk.json) |
| Archive delivery | 6.77 s | - | 42.99 MB | [`carriage.json`](../results/carriage.json) |
| Relay failover | 5.15 s | - | - | [`failover.json`](../results/failover.json) |
| Federation | 18.05 s | - | - | [`federation.json`](../results/federation.json) |
| Firefox (pilot) | 7.70 s | - | 440.71 MB | [`pilot.json`](../results/pilot.json) |
| Firefox (physical) | 32.59 s | - | 456.46 MB | [`physical.json`](../results/physical.json) |
<!-- END recorded resources -->

Run `python3 scripts/resource_table.py` to compare this table with the manifests. The analysis targets refresh the table automatically. To refresh only this table, use `python3 scripts/resource_table.py --write`.

---

## Reproduce or Resume a Run

Historical reference baselines are recorded in [provenance.md](provenance.md). The current `scripts/verify.sh` has 23 stages in `--full`, 15 in `--quick`, and 2 in `--pre-check`.

Before replacing analysis outputs, `make analyze` and the full verification run use `scripts/check_study.py --raw` to require exactly one record per case, seed, region and policy for each fidelity. They check task counts, weights and observations. The summary check compares the CSV against the JSON, verifies denominators and cumulative deadline rates, and checks the input and output hashes. It also runs before the paper build.

The pre-check also compares the compiled report and its sources with [the build checksums](../output/pdf/nearnet.sha256). After editing the paper or regenerating its figures, run `make paper` to refresh both the PDF and checksums.

For an uninterrupted clean run use `make setup && bash scripts/verify.sh --full`. Use a disposable clone for timed reruns, which replace the sample manifests. To validate the reference results without replacing them, run the first two checks below after setup (`make test` is an alias for `make check`).

```bash
# 1. Inspect working tree state and validate checked-in results before regenerating runs
git status -sb
bash scripts/verify.sh --pre-check

# 2. Rebuild locked Rust binaries and run non-mutating quick verification
#    (all checked-in results/ files are preserved)
make check

# 3. Only if regenerating timed runs, simulation traces, analysis outputs, and paper PDF:
make experiments && make paper
```

To resume an interrupted `study` sweep using mid-run CBOR checkpoints (equivalent output verified by `cargo test --locked checkpoint`):

```bash
mkdir -p tmp
checkpoint_dir=$(mktemp -d tmp/checkpoint-XXXXXX)
./target/release/study scenarios/study.json flow 10 "$checkpoint_dir" > tmp/first.jsonl
./target/release/study scenarios/study.json flow 10 "$checkpoint_dir" > tmp/resumed.jsonl
cmp tmp/first.jsonl tmp/resumed.jsonl
```

Repeat the same invocation to resume. The simulator rejects checkpoints with a different format version, effective case configuration, region name or index, seed, policy, fidelity, or external rank weights. Older unversioned checkpoints cannot be resumed. Use a fresh directory after changing inputs or simulator versions. These checks detect incompatible runs. Only load checkpoints you generated locally.

### Failure recovery

For setup failures, see [Troubleshooting](../README.md#troubleshooting). For verification state after an interrupted `batch.py` or an `analyze.py --check` mismatch, re-run `make batch && make analyze`.
