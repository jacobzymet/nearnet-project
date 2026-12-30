# Nearnet

What can a reader on Mars do while waiting for a reply from Earth? In Nearnet's main simulation, a signal takes six minutes each way. Even an instant reply takes twelve minutes to arrive.

Nearnet is a research testbed for browsing over long delays. Try a cached page in Firefox, let the browser fetch a link before you click, or send a signed copy from Earth during a scheduled contact. The dashboard lets you compare routes as planets and relays move.

## Start here

**[Follow one request from the screen to the code](docs/follow-a-request.md)** to see why the same simulated read takes one millisecond with a local copy and more than ten hours on a fixed route.

- [Understand the parts of the project](#project-overview) and [how they fit together](#how-the-parts-fit-together)
- [Try the browser demo or web dashboard](#try-it-locally)
- [Explore the findings](#findings) or [read the technical report (PDF)](output/pdf/nearnet.pdf)
- [Set up the project and run commands](#setup-and-command-reference) or [browse the docs](docs/README.md)
- [View the roadmap](ROADMAP.md) for future development

After [setup](#try-it-locally), run `make dashboard` and open the [architecture explorer](http://127.0.0.1:8765/architecture). Step through a withdrawal while Mars is offline to see when the local copy becomes unavailable. [Illustrated guide](docs/architecture-explorer.md)

## Project overview

| Part | Path | What it is | Main entrypoint / output |
|---|---|---|---|
| **Core engine & simulators** | [`src/`](src/) | Rust crate (`nearnet`) with 8 CLI binaries: 4 networking processes and 4 simulators/validators. | `src/bin/{gate,peer,vault,carriage,study,trunk,orbit,replay}.rs` |
| **Experiment & test harness** | [`lab/`](lab/) ([index](lab/README.md)) | Python scripts that drive the Rust binaries and Firefox/Playwright to run demos, security/federation suites, statistical analysis, and figure/table generation. | [`lab/demo.py`](lab/demo.py), [`lab/batch.py`](lab/batch.py), [`lab/analyze.py`](lab/analyze.py) |
| **Web dashboard** | [`dashboard/`](dashboard/) | Local TypeScript + Bootstrap web UI for the `orbit` simulator (2D/3D routes, edits, playback) and a static viewer for saved `study`/`trunk` result tables. | [`dashboard/server.py`](dashboard/server.py) (`http://127.0.0.1:8765`) |
| **Inputs & recorded results** | [`scenarios/`](scenarios/), [`data/`](data/), [`results/`](results/) ([index](results/README.md)) | Synthetic orbital/study/trunk scenarios, aggregate Wikimedia popularity ranks, crypto wire vectors, and recorded JSON/CSV outputs with SHA-256 provenance. | `scenarios/*.json`, `data/*.json`, `results/*.{json,csv}` |
| **Paper & documentation** | [`paper/`](paper/), [`output/pdf/`](output/pdf/), [`docs/`](docs/) | LaTeX source for the technical report (with generated figures and tables), compiled PDF, and architecture/protocol/verification guides. | [`paper/main.tex`](paper/main.tex), [`output/pdf/nearnet.pdf`](output/pdf/nearnet.pdf), [`docs/README.md`](docs/README.md) |

## How the parts fit together

```text
  data/ + scenarios/                        (inputs: ranks, vectors, orbit/study/trunk configs)
          |
          v
    src/ (Rust binaries)                    (core engine: 4 network processes + 4 simulators)
      ^              ^
      |              |
      |              +--- dashboard/        (server.py calls `orbit` live; reads scenarios/ + results/)
      |
    lab/ (Python + Firefox/Playwright)      (runs demos, test suites, batch sims, and analysis)
      |              |
      v              v
  results/      paper/generated/            (JSON/CSV manifests, LaTeX tables, PDF figures)
                     |
                     v
  paper/ ----(paper/build.sh)----> output/pdf/nearnet.pdf
```

- **If you want to understand the system design**, start with [`src/`](#core-rust-components-src) and [`docs/architecture.md`](docs/architecture.md).
- **To try both simulations**, run `make dashboard` and `make demo` in separate terminals. Choose **Browser demo** in the dashboard or architecture explorer for Firefox instructions. In Firefox, **Dashboard** opens the orbital simulator or architecture explorer in your regular browser. The two simulations run independently.
- **If you want to verify or rebuild the report**, `lab/` writes manifests to `results/`, `lab/analyze.py` regenerates `results/summary.json`, CSVs, and `paper/generated/`, and `make paper` compiles [`output/pdf/nearnet.pdf`](output/pdf/nearnet.pdf).

### Core Rust components (`src/`)

The eight [command entry points](src/bin/) lead into the modules below. The [shared timing function](src/lib.rs) computes arrival time from delay, message size and link speed.

**Networking & runtime processes** (used by the Firefox demo and live tests):

| Binary | Module | Role |
|---|---|---|
| `gate` | [`src/gate/`](src/gate/mod.rs) | Forwards encrypted traffic to allowed destinations and simulates delay, bandwidth limits, and outages. |
| `peer` | [`src/fed/`](src/fed/mod.rs) | Queues messages on disk and forwards them over mTLS when an authorized peer reconnects. |
| `vault` | [`src/vault/`](src/vault/mod.rs) | Checks publisher signatures and permissions, and stores local copies and pending actions in [SQLite](docs/storage.md). |
| `carriage` | [`src/carriage/`](src/carriage/mod.rs) | Sends signed archives between peers; each hop verifies the signature and sharing rules. |

**Simulators & validation tools** (used by experiments and the dashboard):

| Binary | Module | Role |
|---|---|---|
| `study` | [`src/study/`](src/study/mod.rs) | Compares browsing policies under different traffic patterns, budgets, and outages. |
| `trunk` | [`src/trunk/`](src/trunk/mod.rs) | Compares one shared link with separate links of the same total capacity. |
| `orbit` | [`src/orbit/`](src/orbit/mod.rs) | Predicts when nodes can communicate and finds routes through those contact windows. |
| `replay` | [`src/replay/`](src/replay/mod.rs) | Checks that a simulated peer matches two live local peer processes at six checkpoints. |

## Findings

In the [regional simulation](results/summary.json), a signal takes six minutes to reach Earth. Only local responses can meet a one-second deadline.

| Delivery policy | Tasks completed within one second |
|---|---:|
| Direct forwarding | 5.22% |
| Browser cache | 15.02% |
| Adaptive replication | 46.47% |
| Fixed ranking with the same index | 51.78% |

**What if interests change?** Adaptive replication then finished 43.91% of tasks within a second, compared with 32.09% for the fixed ranking.

**What if copies expire before a reply arrives?** A replica can keep an expired copy to reconstruct a fresh one. It cannot serve the expired copy. With a ten-minute lifetime and a 3,000 J budget, adaptive replication completed 99.61% of tasks within an hour, compared with 99.44% for direct forwarding. Disabling deduplication reduced adaptive completion to 22.44%.

<!-- BEGIN physical probe -->
**How long did Firefox wait?** With 182 seconds of one-way delay, neither request completed. In [the current macOS Apple M4 Pro run](results/physical.json), Firefox reported a network timeout (`NS_ERROR_NET_TIMEOUT`) after 30.40 seconds. In [the archived run](results/censored.json), Playwright stopped waiting after 75.00 seconds. Neither measurement establishes a universal browser timeout. See the [run history](docs/provenance.md).
<!-- END physical probe -->

**Does sharing bandwidth help?** When demand peaked at different times, sharing a link raised completion from 87.0% to 99.4%. During a burst on Mars, the station's completion rate fell from 99.4% to 69.8%. See the [shared-link experiments](docs/trunk.md) and [recorded results](results/trunk.json).

These experiments use scheduled tasks and synthetic traffic. The [technical report](output/pdf/nearnet.pdf) describes the workloads and uncertainty intervals.

<!-- BEGIN active provenance -->
**Reproducing the recorded runs.** All nine active manifests record clean inputs (`git_dirty: false`). To repeat the runs and rebuild the PDF, run `make experiments && make paper` after setup (or `bash scripts/verify.sh --full` in a clean clone). See the [experiment history](docs/provenance.md) for the separate Horizons check and archived browser probe.
<!-- END active provenance -->

## Try it locally

**Run the demos on an isolated test host.** The peer and carriage control ports accept commands from any local process. Keep them bound to loopback. See the [security policy](SECURITY.md).

Install the [prerequisites](#setup-and-command-reference), then clone the repository with Git. `make check` needs the `.git` directory, which GitHub omits from ZIP downloads.

```bash
git clone https://github.com/jacobzymet/nearnet-project.git
cd nearnet-project
```

Run setup once to build the Rust binaries, create a Python environment, and install Firefox and the dashboard dependencies.

```bash
make setup            # use make setup-linux on Ubuntu 24.04
make check            # check the project without replacing results
make demo             # terminal 1, opens Firefox
make dashboard        # terminal 2, open http://127.0.0.1:8765
```

Every test binds exclusively to `127.0.0.1` and creates ephemeral certificates and profiles inside temporary directories. Host trust stores and personal browser profiles are never modified.

## Repository layout

```text
.
├── src/                      # Rust crate `nearnet` (edition 2024)
│   ├── lib.rs, cli.rs, tests.rs
│   ├── gate/, fed/, vault/, carriage/    # Runtime/networking modules
│   ├── study/, trunk/, orbit/, replay/   # Simulator/validation modules
│   └── bin/                              # Thin CLI entrypoints (8 binaries)
├── lab/                      # Python verification harnesses and experiment scripts
│   ├── _shared/              # Browser, TLS, polling, process, and check helpers
│   ├── analysis/             # Metrics, statistics, CSV export, figures, LaTeX tables
│   ├── *_suite/              # carriage, demo, fed, and vectors test suites
│   ├── fixtures/             # Browser console HTML/CSS/JS, manifest, and media
│   └── *.py                  # Entry scripts: demo, batch, analyze, trunk, replay, etc.
├── dashboard/                # Local TypeScript + Bootstrap web dashboard
│   ├── src/, public/         # UI source (2D/3D views, playback, charts) and HTML shell
│   ├── server.py             # Local HTTP server backed by `orbit` + scenarios/results
│   └── test_server.py, smoke_test.py     # API and Playwright dashboard tests
├── scenarios/                # Orbital, regional study, and shared-trunk JSON configs
├── data/                     # Aggregate Wikimedia ranks (ranks.json) and wire vectors
├── results/                  # Recorded JSON manifests and CSVs with SHA-256 provenance
├── paper/                    # LaTeX source, refs.bib, build.sh, and paper/generated/
├── output/pdf/               # Compiled technical report (nearnet.pdf)
├── docs/                     # Guides, protocol spec, architecture, glossary, provenance
├── scripts/verify.sh         # End-to-end verification driver (--pre-check, --quick, --full)
├── licenses/                 # Verbatim third-party Rust and npm license texts
├── .github/                  # GitHub Actions CI workflows
├── Makefile                  # Top-level task runner (setup, check, demo, dashboard, paper)
├── Cargo.toml, Cargo.lock, rust-toolchain.toml
├── pyproject.toml, requirements.txt, requirements-dev.txt
├── .nvmrc, .editorconfig, .gitattributes
└── LICENSE, NOTICE, THIRD_PARTY.md, CONTRIBUTING.md, SECURITY.md, CITATION.cff
```

`Cargo.lock`, `requirements.txt`, `requirements-dev.txt`, `dashboard/package-lock.json`, and `.nvmrc` pin the dependency and Node.js inputs; `rust-toolchain.toml` tracks the Rust `stable` channel while `Cargo.toml` sets `rust-version = "1.89"` as the minimum supported Rust version.

## Key documentation

The [documentation index](docs/README.md) groups guides by topic. See the [glossary](docs/glossary.md) for terms, [CONTRIBUTING.md](CONTRIBUTING.md) for changes, and [SECURITY.md](SECURITY.md) for private reports.

## Setup and command reference

See the [verification guide](docs/verification.md) for expected results and recovery steps.

<details>
<summary>Platform prerequisites & manual setup (macOS / Ubuntu 24.04)</summary>

Install **Rust 1.89+** with Cargo (edition 2024 and standard-library file locking), **Python 3.13**, **Node.js 22 with npm**, **OpenSSL**, and **NSS `certutil`**. Building the PDF paper also requires **TeX Live / MacTeX** with `latexmk` and **Latin Modern**.

The [patched Pillow build](SECURITY.md#plotting-dependency) requires a C compiler and JPEG and zlib headers. On macOS, install the Xcode Command Line Tools before running the commands below. On Ubuntu, use Python 3.13 with matching development headers.

Node.js/`npm` is used only inside `dashboard/` (there is no root `package.json`). Set `PLAYWRIGHT_SKIP_BROWSER_GC=1` during Playwright installs so cached browser revisions are not pruned.

**macOS (24 GB Apple M4 Pro - tested reference host):**

```bash
brew install nss openssl node jpeg-turbo
uv venv --python 3.13 .venv && uv pip install --python .venv/bin/python -r requirements.txt -r requirements-dev.txt
# or: python3.13 -m venv .venv && .venv/bin/python -m pip install -r requirements.txt -r requirements-dev.txt
PLAYWRIGHT_SKIP_BROWSER_GC=1 .venv/bin/python -m playwright install firefox
cargo build --locked --bins && cargo build --locked --release --bins
npm --prefix dashboard ci && npm --prefix dashboard run typecheck && npm --prefix dashboard run build
```

**Ubuntu 24.04 (Python 3.13):**

Install Rust and Node.js separately. For Python, use `uv` with `make setup-linux` or provide `python3.13` with venv support for the manual steps below.

```bash
sudo apt-get update && sudo apt-get install -y --no-install-recommends \
  build-essential pkg-config libssl-dev openssl libnss3-tools libjpeg-dev zlib1g-dev curl git \
  latexmk texlive-latex-base texlive-latex-recommended texlive-latex-extra \
  texlive-fonts-recommended lmodern texlive-science
python3.13 -m venv .venv && .venv/bin/python -m pip install -r requirements.txt -r requirements-dev.txt
PLAYWRIGHT_SKIP_BROWSER_GC=1 .venv/bin/python -m playwright install --with-deps firefox
cargo build --locked --bins && cargo build --locked --release --bins
npm --prefix dashboard ci && npm --prefix dashboard run typecheck && npm --prefix dashboard run build
```

### Run times and memory

The [resource table](docs/verification.md#measured-resource-footprint-recorded-host) lists elapsed time, CPU time and peak resident memory for each run, with links to the original measurements.

</details>

<details>
<summary>Full verification, experiment, and paper commands</summary>

| Task | Command |
|---|---|
| Verify checked-in results right after setup | `make analyze-check` |
| Non-mutating quick check (preserves `results/`) | `make check` (`bash scripts/verify.sh --quick`) |
| Alias for the non-mutating quick check | `make test` |
| Run repository lint checks | `make lint` |
| Full 23-stage clean reproduction (mutates timed manifests) | `bash scripts/verify.sh --full` |
| Rust unit & property tests and locked builds | `cargo test --locked && cargo build --locked --bins && cargo build --locked --release --bins` |
| Orbital timing, CGR and Direct Live verifier (480 policy comparisons) | `./target/debug/orbit verify` |
| Scheduled carriage (3-node mTLS + vault) | `.venv/bin/python lab/carriage.py --no-write` (use `make carriage` to record) |
| Wire & crypto interoperability vectors | `.venv/bin/python lab/vectors.py --verify` |
| Multi-process mTLS federation | `.venv/bin/python lab/federation.py --no-write` (use `make federation` to record) |
| Virtual vs. live peer transport replay | `.venv/bin/python lab/replay.py --no-write` (use `make replay` to record) |
| Redundant relay failover & local HTTPS | `.venv/bin/python lab/failover.py --no-write` (use `make failover` to record) |
| Shared-FIFO 2B-user trunk suite | `.venv/bin/python lab/trunk.py --no-write --skip-build` (use `make trunk` to record) |
| Headless browser + live carriage + vault suite | `.venv/bin/python lab/demo.py --test --out /tmp/demo.json` (default `--out results/demo.json`) |
| Loopback pilot & 182 s Mars probe | `make pilot` / `make physical` |
| Multi-fidelity study batch & analysis | `make batch && make analyze` |
| Dashboard typecheck, bundle, unit/server & smoke tests | `npm --prefix dashboard run typecheck && npm --prefix dashboard run build && npm --prefix dashboard test && .venv/bin/python dashboard/test_server.py && .venv/bin/python dashboard/smoke_test.py` |
| NASA/JPL Horizons check (requires network) | `make geometry` |
| Regenerate experiments and analysis (excludes Horizons and historical censored probe) | `make experiments` |
| Rebuild paper PDF (`latexmk`) | `make paper` (`bash paper/build.sh`) |
| Verify license texts and attribution inventory | `make licenses` (`.venv/bin/python lab/licenses.py --verify`) |

</details>

## Scope & limitations

- The report has not been peer reviewed. Nearnet has not been tested in flight.
- **Workloads and pacing:** results describe synthetic scheduled tasks without a human study. Browser and carriage tests run over loopback TCP with user-space pacing; deep-space RF coding, LTP, and physical link dynamics are not modeled.
- **External interoperability:** wire interoperability with flight DTN stacks (for example, NASA ION / RFC 9171 BPv7) is untested.
- **Orbital accuracy:** The largest sampled lunar position error was 3.98% on day 12. Earth-Mars range error stayed below 0.2% at the seven sample times over 180 days. See [the Horizons comparison](results/geometry.json).

## Troubleshooting

| Issue | Fix |
|---|---|
| `uv venv` lacks `pip` | Use `uv pip install --python .venv/bin/python -r requirements.txt -r requirements-dev.txt` (handled by `make setup`). |
| Playwright Firefox missing or pruned | Reinstall with `PLAYWRIGHT_SKIP_BROWSER_GC=1 .venv/bin/python -m playwright install firefox` (add `--with-deps` on Linux). |
| Missing `certutil` | Install NSS tools: `brew install nss` (macOS) or `sudo apt-get install -y libnss3-tools` (Debian/Ubuntu). |
| `latexmk` missing `lmodern.sty` or stale `.aux` | Install `lmodern` (Linux) or Latin Modern for MacTeX/TeX Live; run `make clean && make paper`. |
| Local port already in use | Stop the lingering test process, or pass a different `--port` to `dashboard/server.py`. |
| `analyze.py --check` mismatch after regenerating | Run `make batch && make analyze`. |

## License

Nearnet is licensed under the [Apache License 2.0](LICENSE). Redistribution notices for statically linked Rust crates and bundled dashboard assets are listed in [`NOTICE`](NOTICE), with full dependency provenance and verbatim license texts tracked in [`THIRD_PARTY.md`](THIRD_PARTY.md). External popularity weights in `data/ranks.json` come from Wikimedia Analytics aggregate pageview counts (no article text or personal data; see [`data/README.md`](data/README.md)). Verify the license inventory with `make licenses` (`.venv/bin/python lab/licenses.py --verify`). Citation metadata is in [`CITATION.cff`](CITATION.cff).
