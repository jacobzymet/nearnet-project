# Recorded results

`results/` stores both raw experiment/test manifests (`.json`) and derived analysis tables (`.csv` and `summary.json`). Do not hand-edit numbers here; regenerate via the corresponding `lab/` scripts or `make experiments`, and verify integrity with `.venv/bin/python lab/analyze.py --check`.

## Derived analysis outputs (written by `lab/analyze.py`)

These power the paper tables/figures and the **Task completion** (`Saved`) tab in the web dashboard:

| File | Contents |
|---|---|
| [`summary.json`](summary.json) | Top-level study summary, fidelity checks, and SHA-256 hashes of generated paper inputs (`provenance.outputs`). |
| [`case_policy_metrics.csv`](case_policy_metrics.csv) | Per-case, per-policy completion rates (`c1`, `c60`, `c3600`, `c86400`), traffic, energy, storage, and break-even metrics. Also read by `/api/study` in the dashboard. |
| [`pairwise_ci.csv`](pairwise_ci.csv) | Paired confidence intervals comparing policies across seeds. |
| [`fairness_region.csv`](fairness_region.csv) | Mars vs. Station regional fairness differences and confidence intervals. |
| [`fidelity_errors.csv`](fidelity_errors.csv) | Differences between simulation fidelity levels (flags errors > 5 pp). |
| [`oracle_bounds.csv`](oracle_bounds.csv) | Theoretical upper-bound baselines vs. evaluated policies. |
| [`task_groups.csv`](task_groups.csv) | Completion and latency broken down by task group. |

## Simulator and benchmark manifests

| File | Written by | Contents |
|---|---|---|
| [`profiles.json`](profiles.json) | `lab/batch.py` | Multi-fidelity regional `study` batch metadata, timings, and raw output SHA-256 digests. |
| [`trunk.json`](trunk.json) | `lab/trunk.py` | Shared-link FIFO vs. split-link contention suite (also read by `/api/trunk` in the dashboard). |
| [`geometry.json`](geometry.json) | `lab/validate_horizons.py` | Rust Keplerian ephemeris comparison against NASA/JPL Horizons (also read by `/api/geometry` in the dashboard). |

## Live networking and browser verification manifests

| File | Written by | Contents |
|---|---|---|
| [`demo.json`](demo.json) | `lab/demo.py --test` | Headless Firefox console, live carriage, and vault suite results. |
| [`carriage.json`](carriage.json) | `lab/carriage.py` | 3-node mTLS archive carriage and vault verification run. |
| [`federation.json`](federation.json) | `lab/federation.py` | Multi-process mTLS peer federation suite run. |
| [`replay.json`](replay.json) | `lab/replay.py` | Virtual peer vs. live local peer checkpoint comparison. |
| [`failover.json`](failover.json) | `lab/failover.py` | Firefox relay failover and non-retry measurement. |
| [`pilot.json`](pilot.json) | `lab/record.py pilot` | Scaled loopback browser pilot (40 ms one-way delay). |
| [`physical.json`](physical.json) | `lab/record.py physical` | <!-- BEGIN physical probe -->Current macOS Apple M4 Pro unscaled 182 s one-way Earth-Mars timeout probe (`NS_ERROR_NET_TIMEOUT` at 30.34 s).<!-- END physical probe --> |

## Historical reference

| File | Contents |
|---|---|
| [`censored.json`](censored.json) | Earlier macOS Apple M4 Pro run of `lab/pilot.py --physical` retained as a historical reference (see [`docs/provenance.md`](../docs/provenance.md)). |
