# Nearnet lab scripts

`lab/` holds the Python scripts that run demos, verify the Rust binaries, execute experiments, and build analysis outputs for [`results/`](../results/) and [`paper/generated/`](../paper/generated/).

All scripts expect the repository virtualenv (`.venv/bin/python`, created by `make setup`) and bind test services to `127.0.0.1` using temporary directories.

## Interactive demo and browser UI

| Path | What it does |
|---|---|
| [`demo.py`](demo.py) | Opens the Firefox browsing demo (`make demo`), or runs the headless verification suite (`--test`). |
| [`demo_suite/`](demo_suite/) | Implementation for `demo.py`: browser environment, test origins, checks, vault CLI, and live 3-node carriage manager. |
| [`live_archive.py`](live_archive.py) | Thin re-export for `demo_suite.live_archive`. |
| [`fixtures/`](fixtures/) | Local console page (`console.html`, `console.css`, `console.js`, `network.js`, `document.js`, `tour.js`, `actions.js`, `outcomes.js`), manifest, and media used by `demo.py`. |

## Integration and verification suites

| Path | What it does |
|---|---|
| [`carriage.py`](carriage.py) + [`carriage_suite/`](carriage_suite/) | End-to-end 3-node mTLS archive carriage and vault tests. |
| [`federation.py`](federation.py) + [`fed_suite/`](fed_suite/) | Multi-process mTLS peer federation tests (lifecycle, resilience, malformed input). |
| [`vectors.py`](vectors.py) + [`vectors_suite/`](vectors_suite/) | Executable wire-format and cryptographic interoperability vector checks. |
| [`replay.py`](replay.py) | Compares virtual peer simulation states against two live local `peer` processes. |
| [`failover.py`](failover.py) | Measures new-tunnel failover and failure isolation in a disposable Firefox profile. |
| [`test_evidence.py`](test_evidence.py) | Regression tests for evidence validators and shared helpers. |

## Experiment runners

| Path | What it does |
|---|---|
| [`batch.py`](batch.py) | Runs the multi-fidelity regional study batch and writes `results/profiles.json`. |
| [`trunk.py`](trunk.py) | Runs the shared-link FIFO contention suite and writes `results/trunk.json`. |
| [`pilot.py`](pilot.py) | Runs the scaled loopback browser pilot (and the unscaled 182 s Mars probe via `--physical`). |
| [`record.py`](record.py) | Wrapper that runs a JSON-producing probe (`pilot` or `physical`) and records input provenance. |
| [`validate_horizons.py`](validate_horizons.py) | Cross-checks Rust Keplerian orbital geometry against NASA/JPL Horizons (requires network). |

## Analysis and paper generation

| Path | What it does |
|---|---|
| [`analyze.py`](analyze.py) + [`analysis/`](analysis/) | Aggregates study outputs into `results/summary.json`, CSV tables in `results/`, and LaTeX tables/PDF figures in `paper/generated/`. Pass `--check` to verify checked-in artifacts. |
| [`evidence.py`](evidence.py) | Validates recorded manifests (`--check-results`) and renders `paper/generated/evidence.tex`. |

## Shared helpers and housekeeping

| Path | What it does |
|---|---|
| [`_shared/`](_shared/) | Common browser, TLS, hashing, polling, process, and check utilities used by the suites above. |
| [`licenses.py`](licenses.py) | Verifies third-party dependency inventory and verbatim license texts (`make licenses`). |
