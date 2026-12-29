# Rebuilding the tables and figures

`lab/analyze.py` reads the recorded experiments and calculates the metrics below. Use `--check` to see whether the checked-in tables and figures still match the results.

## Reproducibility and CLI

- **Full analysis (default, requires raw traces from `lab/batch.py`):**
  ```bash
  make analyze
  ```
  The Makefile checks trace coverage, weights and task counts before running the analysis. The analysis streams `tmp/flow.jsonl` (3,120 records), `tmp/packet.jsonl` (624 records), and `tmp/aggregate.jsonl` (624 records) line by line after verifying each file's SHA-256 against `results/profiles.json`, merges `scenarios/study.json`, `data/ranks.json`, `results/pilot.json`, and `results/physical.json`, writes `results/summary.json` and six analysis CSVs, renders five deterministic full-width (179.3 mm) PDF figures, and writes `paper/generated/evaluation.tex` and `paper/generated/evidence.tex` (13 generated artifacts in total).

- **Stale results and figure check (clean checkout, no `tmp/` required):**
  ```bash
  make analyze-check
  ```
  Verifies:
  1. All 35 tracked input SHA-256 digests (`scenarios/study.json`, `data/ranks.json`, the recorded `results/*.json` manifests, `lab/analyze.py`, `lab/analysis/*.py`, `lab/evidence.py`, and `lab/_shared/*.py`) match `results/summary.json`.
  2. Raw trace digests in `results/summary.json` match `results/profiles.json` (`flow`, `packet`, `aggregate`), and tracked simulator/scenario inputs recorded in `results/profiles.json` match disk. If `tmp/*.jsonl` is present locally, its SHA-256 is verified as well.
  3. Zero local arrival-before-use or freshness violations across all 4,368 simulation runs and zero mismatches in the 260 exhaustive oracle checks.
  4. The 9 active recorded manifests pass `check_recorded_inputs` (`censored.json` and `geometry.json` are historical reference runs).
  5. Re-rendering all CSVs, PDF figures (fixed `SOURCE_DATE_EPOCH`, `CreationDate: None`, `pdf.fonttype = 42`), `paper/generated/evaluation.tex`, and `paper/generated/evidence.tex` into a temporary directory matches every committed artifact byte-for-byte. `render_evidence()` reads the recorded `results/*.json` manifests directly rather than using only `results/summary.json`.

## Metric Definitions and Accounting

In the regional and shared-trunk simulations, an expired replica cannot serve a request. Its bytes still count toward capacity until eviction or replacement. A validation or delta reply must be fresh on arrival and match a resident base version. The simulator credits unused background bytes from the previous copy only if it was still fresh at receipt. These rules describe simulated caches. The signed vault enforces its own grants.

For dependent replies, `updates_attempted` counts send attempts and `updates_received` counts arrivals. Each arrival either installs a copy (`updates_installed`, also reported as `updates`) or increments `updates_rejected`. Full replacements are separate. Earlier datasets counted scheduled dependent replies as updates.

- **Synthetic regional cells (`Mars` and `Station`):** In `scenarios/study.json`, `Mars` and `Station` represent two independent synthetic 8-user remote regional cells at a nominal one-way light time of `360 s` from Earth (`182 s` in `close`, `700 s` in `relay`). Each cell has independent `64 kbps` uplink, `512 kbps` downlink, `4 MiB` cache, and `3,000 J` nominal energy caps and draws tasks from its own deterministic PRNG stream. (In the separate shared-bottleneck `trunk` suite, `Luna` is added as a third synthetic region at `2 s` one-way light time alongside `Mars` at `360 s` and `Station` at `180 s` in `scale_2b_tri_region`; see [`trunk.md`](trunk.md).)
- **Task-once empirical CDF:** Every scheduled authorized task (600 per regional cell; 12,000 per scenario across 10 paired seeds 101–110 and two regions, Mars and Station) is counted exactly once from scheduled start time. Dropped, timed-out, or TTL-expired tasks receive latency $+\infty$. Landmarks are evaluated at 1 s, 60 s, 3,600 s, and 86,400 s, with `local` (100% at 25 ms, 0 link bytes) as the local-authority reference.
- **Latency quantiles:** Median and p95 latencies are computed using the empirical inverse CDF $F^{-1}(q)=\inf\{x:F(x)\ge q\}$ over all scheduled starts including failures at $+\infty$ (rendered as $\infty$ when failure rate exceeds $1-q$). Conditional quantiles over completed tasks are stored separately in `results/summary.json` and `results/case_policy_metrics.csv`.
- **Task classes:** `read` ($\approx 55\%$), `search` ($\approx 10\%$), `private` ($\approx 10\%$), `write` ($\approx 10\%$), `async` ($\approx 10\%$, 86,400 s deadline with durable carriage), and `service` ($\approx 5\%$, local authority).
- **Useful local availability:** Reported both as overall $\le 1\text{ s}$ completion (which includes $\approx 5.2\%$ local `service` tasks) and specifically as `public_local_frac`, the fraction of eligible public (`read` + `search`) tasks served locally within TTL.
- **Loss draws and weather sampling.** An ordered mix of seed, region, transfer type and event identifiers supplies a separate key for each transfer. Matching demand legs share draws across policies. The packet model uses a counter within each transfer. When `weather` is enabled (the `asymmetric` case), link rates fall to one quarter of their nominal values during the second hour of each three-hour cycle, with a minimum of 1 bit/s for active links. Each transfer uses the link rate sampled at transmission start even if serialization crosses an hour boundary. Public responses whose age reaches `ttl_s` before arrival are counted separately in `resources.expired` and treated as unfinished in completion fractions. Version 2 checkpoints include the region and cannot resume older simulations.
- **Age, wasted transfers, and break-even:** Local hit age (`now + local - born`) is tracked separately from remote response age and strictly verified `< ttl_s` (0 violations). The first hit credits a transfer once. A dependent delta or validation carries forward the uncredited bytes of its base. A full replacement discards that dependency. The fraction of background traffic without a credited hit is $(B_{\mathrm{bg}} - B_{\mathrm{used}}) / B_{\mathrm{bg}}$. Break-even demand multipliers against `direct` and `cache` compare fixed regional-mirror background refresh overhead against demand-fetch savings: $k^*_{\mathrm{total}} = B_{\mathrm{bg}} / (B_{\mathrm{dem,base}} - B_{\mathrm{dem,pol}})$ and $k^*_{\mathrm{steady}} = (B_{\mathrm{bg}} - B_{\mathrm{seed}}) / (B_{\mathrm{dem,base}} - B_{\mathrm{dem,pol}})$. These multipliers are reported only for fixed-overhead regional mirrors (`popular`, `near`, and mirror ablations), not for `predict`, whose per-user speculative prefetch traffic scales linearly with demand.
- **Pairwise intervals and regional fairness:** Paired comparisons across seeds 101–110 use seed-paired differences ($n=10$, averaging Mars and Station per seed) with two-sided 95% Student-$t$ intervals ($t_{0.975,9}=2.2622$). Regional fairness pairs Mars minus Station per seed ($n=10$).
- **Extrapolation caveat:** The `aggregate` fidelity multiplies each 8-user regional cell by a weight of `125,000,000` (1 billion extrapolated users per region, 2 billion across Mars and Station) over seeds 101–102. Weights extrapolate independent regional cells and do not simulate 2 billion independent interacting clients or shared-link contention. Deviations above 5 percentage points relative to the 10-seed flow benchmark are explicitly flagged in `results/fidelity_errors.csv` and `paper/generated/evaluation.tex`.

## Verified Small-Instance Oracle Upper Bound

`lab/analyze.py` reconstructs the ordered task classes and object IDs for all 260 combinations of case, seed and region. Each Rust record carries a SHA-256 digest over two bytes per task in start order (class index, object ID). The analysis compares these digests across policies and fidelities, checks them against the Python reconstruction and verifies the flow counts for each class. It then solves the storage-constrained static hindsight 0–1 knapsack problem maximizing locally served public (`read` + `search`) tasks under `cache_bytes`. Before applying the dynamic-programming solver to the full 64-object catalog (15,360 KiB raw, 15,424 KiB indexed), it verifies the solver against brute-force exhaustive enumeration over all $2^{16}=65,536$ subsets on 260 small $M=16$ subproblems (0 mismatches). It also reports a two-phase hindsight bound (separate optimal subsets for the first and second halves of the horizon) for `shift` and the unbounded authorization ceiling (`read` + `search` + `service`, $\approx 69.9\%$).

## Generated Artifacts

| File | Description |
|---|---|
| `results/summary.json` | Canonical machine-readable summary, CDF grids, oracle bounds, pilot/profile stats, and SHA-256 provenance |
| `results/case_policy_metrics.csv` | Full 13 scenarios $\times$ 12 policies (156 rows) metric table |
| `results/task_groups.csv` | Per-task-class metrics across 8 key scenarios and 7 core policies |
| `results/pairwise_ci.csv` | Evaluation seeds 101–110 paired 95% Student-$t$ intervals across all 13 scenarios |
| `results/fairness_region.csv` | Mars minus Station paired differences and 95% CIs across all 13 scenarios |
| `results/fidelity_errors.csv` | 2-seed aggregate vs. 10-seed flow errors (pooled and per-region) with `>5 pp` flags |
| `results/oracle_bounds.csv` | Verified small-instance and full-64 storage oracle bounds vs. observed policies |
| `paper/generated/fig_primary_cdf.pdf` | Primary empirical CDF (Nominal & Outage) with 1/60/3600/86400 s landmarks |
| `paper/generated/fig_scenarios_tradeoff.pdf` | All 13 scenarios at $\le 1\text{ s}$ (vs. oracle) and $\le 3600\text{ s}$ (shading loss regimes) |
| `paper/generated/fig_task_groups_ablations.pdf` | Outage completion by task class and paired ablation 95% CIs |
| `paper/generated/fig_resources_breakeven.pdf` | Nominal link byte decomposition (demand/used/wasted) and max queue depth vs. 8.39 MB cap |
| `paper/generated/fig_validation_pilot.pdf` | Packet/aggregate error ECDF, Mars–Station regional fairness, and scaled browser pilot vs. model |
| `paper/generated/evaluation.tex` | Self-contained LaTeX evaluation section body (179.3 mm full-width floats, `graphicx`, `booktabs`, `xcolor`) |
| `paper/generated/evidence.tex` | Recorded-evidence macros and tables generated by `lab/evidence.py` from the `results/*.json` manifests |
