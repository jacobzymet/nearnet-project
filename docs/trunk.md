# What happens when regions share a link?

In `study`, multiplying the traffic of an eight-user region by 125 million leaves each region independent. A burst on Mars can't slow down a station using a separate link.

`trunk` puts both regions in one first-in, first-out queue and compares it with separate links of the same total capacity. It groups requests into cohorts to model up to two billion users. At smaller scales we can also track each task separately and measure the error from grouping.

The [scenarios](../scenarios/trunk.json) set the traffic and capacity. [The test driver](../lab/trunk.py) runs the [simulator](../src/bin/trunk.rs).

## 1. Model Architecture and Timing

### 1.1 Wire Timing (`nearnet::arrival_us`)
All uplink and downlink serialization and propagation arrival times use `nearnet::arrival_us` from `src/lib.rs`:
$$A(t, L, R, \tau) = t + \left\lceil \frac{8 \cdot 10^6 \, L}{R} \right\rceil + \tau.$$
For very large cohorts whose byte count could exceed `u64::MAX / 8_000_000` ($\approx 2.31\,\text{TB}$), `wire_arrival_us` chunks at exact zero-remainder multiples of $R / \gcd(R, 8 \cdot 10^6)$ bytes and routes every chunk through `nearnet::arrival_us`, matching exact 128-bit ceiling arithmetic bit-for-bit without overflow.

### 1.2 Shared Finite-Rate FIFO vs. Matched Independent Capacity
Each case defines competing synthetic regional cells $r \in \{0, \dots, R-1\}$ with represented populations $U_r$ (up to $\sum_r U_r = 2 \times 10^9$), explicit trunk rates `(up_bps, down_bps)`, per-direction simultaneous queue buffer cap `queue_bytes`, cumulative energy cap `energy_j` at `joules_byte`, packet framing (`40` B header per `packet` B segment), optional `loss_ppm`, optional `weather`, and optional shared blackout interval `[blackout[0], blackout[1])` offset after `training_s`. In all two-region cases (`overlap_*` and two-region `scale_2b_*`), `Mars` and `Station` represent two synthetic remote regional cells at `360 s` nominal one-way light time from Earth (configured with equal or asymmetric demand bursts/policies). In the tri-region case (`scale_2b_tri_region`), `Mars` (1B users, `360 s` one-way light time), `Station` (600M users, `180 s` one-way light time), and `Luna` (400M users, `2 s` one-way light time) represent three competing regions at distinct propagation distances sharing a single Earth-facing trunk.

- **`shared_fifo`**: All competing regions share a single uplink FIFO channel, a single downlink FIFO channel, a shared queue buffer, and a shared cumulative energy budget.
- **`matched_independent`**: The exact same total capacity (`up_bps`, `down_bps`, `queue_bytes`, and integer `max_energy_bytes = floor(energy_j / joules_byte)`) is partitioned across regions via exact largest-remainder allocation using each region's `capacity_share` (defaulting to $U_r / \sum_j U_j$), guaranteeing $\sum_r C_r = C_{\text{trunk}}$ with zero cross-region head-of-line interference.

### 1.3 Explicit Traffic and Regional Mirror Policy
Tasks follow Nearnet's six traffic classes (`read` 55%, `search` 10%, `private` 10%, `write` 10%, `async` 10%, `service` 5%) and 64-object catalog (`size(id) = 65536 << (id % 4)`, analytical $\lfloor 64 U^4 \rfloor$ popularity or `data/ranks.json`), with Nearnet's 6-leg remote handshake (8 legs for `search`) and deadlines (`patience_s = 3600` s for interactive tasks, `async_deadline_s = 86400` s for durable `async` jobs, `local_ms = 25` ms for local `service` and mirror hits):

- **`direct`**: Only `service` completes locally; all remote traffic traverses the trunk. Non-durable tasks arriving during or blocked into an active blackout drop (`dropped_outage`); durable `async` jobs defer across the blackout. A message already partially on the wire when a blackout begins (at least one byte sent before blackout start) is cut and counted in `dropped_outage` without retry; any unsent durable suffix (including zero-byte remainders at an exact boundary or sub-byte rounding) defers until blackout end.
- **`near`**: Each region maintains an authorized `4 MiB` local mirror refreshed periodically over the trunk (`Tick -> Pull -> Fill`, with same-version 256 B dedup and 25% version-roll delta). Refreshes start during training and continue until the end of demand. At that boundary the scheduler stops starting new rounds and drains transfers already in progress. Because catalog refresh scales as $O(|\mathcal{O}|)$ rather than $O(U_r)$, local mirrors absorb fresh public `read`/`search` hits at 25 ms while uncacheable traffic (`private`, `write`, `async`) and tail misses still compete on the trunk.
- **`mixed`**: Per-region policy overrides (e.g., Mars running `direct` while Station runs `near` on the same shared trunk).

### 1.4 Memory-Bounded Cohort Engine vs. Detailed Reference Engine
Both engines consume the **exact same deterministic per-slot, per-subslot, per-region, per-class, and per-object task counts** generated via SplitMix64 (`mix`), with lazy subslot scheduling (`Event::Subslot` schedules only the next subslot) and a bounded latency histogram. The histogram starts with 64 bins and adds up to two boundaries to isolate the exact local delay. For remote cohorts, each bin counts samples using the same inclusive rule as the deadline metrics. Reported quantiles interpolate between the smallest and largest represented delays in the selected bin. A rank among incomplete tasks yields null.

- **`detailed` (small-scale reference)**: Expands every individual task with deterministic microsecond arrival offsets inside each subslot and simulates every individual message leg through the discrete-event `BinaryHeap`.
- **`cohort` (scalable model up to $2 \times 10^9$ users)**: Evaluates the exact 64-object regional cache per subslot (fixed `< 8 KB` per region independent of $U_r$), aggregates remote misses by `(region, class, size_tier)` with deterministic unbiased per-subslot region ordering, and splits cohorts exactly at queue caps, energy caps, outage boundaries, and deadlines. Each queued cohort occupies one `Segment` in `Channel.pending` whose queued bytes drain message-by-message at wire rate $R$ (reducing identically to per-message eviction when `count == 1`). Memory is therefore strictly $O(R \cdot \text{in-flight subslots})$ and independent of represented user count $U$.

---

## 2. Conservation, Fairness, and Assumptions

### 2.1 Verified Conservation Invariants
Asserted in Rust (`src/trunk/` and `src/trunk/tests.rs`) and re-verified in Python (`lab/trunk.py`) on every run:
1. **Per-region & global task conservation:**
   `tasks_started == completed_local + completed_remote + dropped_queue + dropped_energy + dropped_outage + dropped_loss + timed_out`
2. **Class & deadline conservation:**
   `sum_c class_started[c] == tasks_started`, `sum_c class_completed[c] == completed_total`, and `within_1s <= within_60s <= within_3600s <= within_86400s == completed_total`.
3. **Byte & energy conservation:**
   `up_bytes + down_bytes == total_bytes == demand_bytes + background_bytes == sum_r region_total_bytes[r]`, `used_background_bytes <= background_bytes`, `seed_bytes <= background_bytes`, `energy_j <= energy_budget_j`, `queue_peak_bytes <= queue_budget_bytes`, `storage_peak_bytes <= cache_bytes`.
4. **Causal & freshness compliance:**
   Zero freshness/causality violations (`violations == 0`), and every remote completion satisfies `latency_us >= 6 * light_us`.

### 2.2 Fairness Metrics
- **Jain's Fairness Index** across regions on completion rate ($J_{\text{comp}}$), $\le 3600\,\text{s}$ rate ($J_{3600}$), and wire bytes per task.
- **Min-max completion ratio** ($\min_r x_r / \max_r x_r$), **max-min gap** (pp), and **per-region interference delta** (`shared_fifo - matched_independent` in pp).

### 2.3 Explicit Modeling Assumptions and Scope Limits
- **Cohort temporal granularity (`slot_s = 10`, `subslots = 2`) and midpoint/cache approximations:** Arrivals within a 5 s subslot are grouped at the subslot midpoint with linear serialization spread `[first_arr, last_arr]`. Two cohort approximations follow from this grouping:
  1. *Midpoint leg advancement*: when a cohort finishes a leg across `[first_arr, last_arr]`, the whole surviving group advances to its next leg at `(first_arr + last_arr) / 2`, so later messages in a cohort can advance before their individual wire arrival while earlier messages wait past theirs. The end-to-end causal check (`latency_us >= 6 * light_us`) verifies minimum total propagation, not individual per-leg ordering.
  2. *Subslot-start cache snapshot*: `Event::Subslot` evaluates mirror hits at the start of the subslot using the cache state available then while timestamping remote cohort starts at the subslot midpoint; a mirror `Fill` arriving strictly between subslot start and midpoint becomes visible from the next subslot onward.
  Sub-5 s micro-burst jitter inside a subslot is also smoothed relative to `detailed`; the net empirical discrepancy is measured explicitly across 100 paired runs below without assuming a fixed bias direction across workloads.
- **Half-open mirror refresh drain policy:** For finite demand horizons, `Tick` scheduling stops once `next >= horizon_end` so no new mirror refresh round begins after all tasks have started; already-scheduled transfers drain to completion.
- **Weather sampling convention:** When `weather` is enabled, link rates fall to one quarter of their nominal values during the second hour of each three-hour cycle, with a minimum of 1 bit/s for active links. Each transfer samples the link rate at transmission start and retains it through serialization.
- **Whole-message FIFO without transport congestion control:** Like `study` (`src/study/`), transmissions use whole-message FIFO queueing and explicit timeout/drop accounting without TCP/QUIC adaptive congestion window backoff or end-to-end retransmission loops.
- **2B-scale optical trunk provisioning:** The 2-billion-user cases provision explicit high-rate interplanetary optical trunks (`180-360 Gbps` downlink, `10 nJ/byte` optical transmission energy, `12-15 TB` buffers, `1` task per represented user over a 2-hour contention window) so that offered load straddles $\rho \approx 0.5\text{–}1.5$ and exercises queue buildup, drops, timeouts, and energy exhaustion rather than trivial 0% or 100% saturation.
- **Fixed 64-object catalog at 2B scale:** The 2-billion-user cases keep the shared public catalog fixed at 64 objects (15 MiB total) and regional mirrors at 4 MiB over a 2-hour window (`ttl_s = 14,400 s`). The [balanced case](../results/trunk.json) reports background traffic separately from demand. Larger or fast-changing catalogs would raise refresh costs and could reduce the local hit rate.
- **Research simulation only:** Measurements establish internal mathematical consistency, conservation, and deterministic reproducibility inside this testbed; they make no claim of flight qualification or operational capacity sizing.

---

## 3. Reproducible Commands

```bash
# 1. Run Rust library unit and invariant tests
cargo test --locked --lib trunk

# 2. Validate full suite without writing results/trunk.json
.venv/bin/python lab/trunk.py --no-write

# 3. Run full suite and record manifest to results/trunk.json
.venv/bin/python lab/trunk.py

# 4. Direct binary invocation (deterministic JSONL stream)
./target/release/trunk scenarios/trunk.json --seeds 5
```

---

## 4. Empirical Findings (`results/trunk.json`)

Recorded on macOS 26.6.2 arm64 / Apple M4 Pro (`rustc 1.100.1`, Python 3.13.5, seeds `101..105`, 310 total runs across 11 cases). All **6/6** acceptance checks pass:

- **Determinism.** Repeating seed 101 across all cases reproduced the corresponding rows of the five-seed stream byte for byte. The [manifest](../results/trunk.json) records separate digests for the full stream and the repeated subset.
- **Execution footprint.** The largest event heap held 20,189 entries, and the peak pending queue contained 14,688 segments. See the [resource table](verification.md#measured-resource-footprint-recorded-host) for measured time and peak memory. These observations do not establish a constant memory bound for other workloads.
- **Conservation:** **310/310** runs conserved with 0 freshness/causality violations.

### 4.1 Overlapping-Scale Validation (`cohort` vs. `detailed`, 100 Paired Runs)

<!-- BEGIN trunk overlap -->
Across 100 pairs, the largest difference in scheduled task counts was 0. The two engines can assign different arrival times. The mean absolute gap in completion was **0.45 pp** overall, 0.02 pp at one second and 0.49 pp at one hour. The largest gaps were **6.64 pp** overall and **7.81 pp** at one hour. Mean absolute errors were 0.27% for wire bytes and 0.0006 for Jain's fairness index.

| Case | Users | Policy | Mode | Detailed (%) | Cohort (%) | Bias (pp) | MAE (pp) | Max Err (pp) | Bytes MAE (%) |
|---|---:|---|---|---:|---:|---:|---:|---:|---:|
| `overlap_64` | 64 | `direct` | `shared_fifo` | 71.72 | 71.25 | -0.47 | 2.34 | 6.64 | 0.77 |
| `overlap_64` | 64 | `direct` | `matched_independent` | 70.86 | 71.64 | +0.78 | 1.09 | 3.91 | 0.52 |
| `overlap_64` | 64 | `near` | `shared_fifo` | 94.45 | 94.22 | -0.23 | 0.39 | 0.78 | 0.00 |
| `overlap_64` | 64 | `near` | `matched_independent` | 93.36 | 93.20 | -0.16 | 0.31 | 0.39 | 0.11 |
| `overlap_256` | 256 | `direct` | `shared_fifo` | 87.75 | 87.91 | +0.16 | 0.59 | 0.78 | 0.01 |
| `overlap_256` | 256 | `direct` | `matched_independent` | 86.54 | 85.72 | -0.82 | 0.82 | 1.66 | 0.38 |
| `overlap_256` | 256 | `near` | `shared_fifo` | 99.75 | 99.79 | +0.04 | 0.08 | 0.20 | 0.07 |
| `overlap_256` | 256 | `near` | `matched_independent` | 99.75 | 99.77 | +0.02 | 0.10 | 0.20 | 0.07 |
| `overlap_1024` | 1,024 | `direct` | `shared_fifo` | 86.70 | 86.96 | +0.25 | 0.25 | 0.42 | 0.00 |
| `overlap_1024` | 1,024 | `direct` | `matched_independent` | 87.23 | 87.24 | +0.01 | 0.14 | 0.32 | 0.00 |
| `overlap_1024` | 1,024 | `near` | `shared_fifo` | 99.73 | 99.77 | +0.04 | 0.09 | 0.20 | 0.04 |
| `overlap_1024` | 1,024 | `near` | `matched_independent` | 99.73 | 99.77 | +0.03 | 0.08 | 0.20 | 0.47 |
| `overlap_asymmetric_512` | 512 | `direct` | `shared_fifo` | 77.57 | 77.77 | +0.20 | 0.61 | 1.02 | 0.58 |
| `overlap_asymmetric_512` | 512 | `direct` | `matched_independent` | 72.45 | 73.69 | +1.23 | 1.23 | 2.66 | 0.06 |
| `overlap_asymmetric_512` | 512 | `near` | `shared_fifo` | 99.72 | 99.77 | +0.05 | 0.12 | 0.31 | 0.29 |
| `overlap_asymmetric_512` | 512 | `near` | `matched_independent` | 98.08 | 98.15 | +0.07 | 0.14 | 0.31 | 0.16 |
| `overlap_outage_512` | 512 | `direct` | `shared_fifo` | 55.08 | 55.12 | +0.04 | 0.12 | 0.24 | 0.28 |
| `overlap_outage_512` | 512 | `direct` | `matched_independent` | 54.52 | 54.50 | -0.02 | 0.12 | 0.24 | 0.27 |
| `overlap_outage_512` | 512 | `near` | `shared_fifo` | 82.33 | 82.15 | -0.19 | 0.22 | 0.93 | 0.59 |
| `overlap_outage_512` | 512 | `near` | `matched_independent` | 81.55 | 81.65 | +0.10 | 0.20 | 0.63 | 0.77 |
<!-- END trunk overlap -->

### 4.2 Two-Billion-User Shared FIFO vs. Matched Independent Findings

All six `scale_2b_*` cases represent **2,000,000,000 users** across competing regions (5-seed means):

<!-- BEGIN trunk scale_2b -->
| Case (2B Users) | Policy | Shared Comp (%) | Indep. Comp (%) | $\Delta$ (pp) | Shared $\le 1\,\text{s}$ (%) | Shared Jain $J$ | Per-Region Shared vs. Indep. (%) |
|---|---|---:|---:|---:|---:|---:|---|
| `scale_2b_balanced` | `direct` | 73.3 | 73.4 | -0.1 | 5.0 | 1.0000 | Mars 73.3 vs 73.4; Station 73.3 vs 73.4 |
| `scale_2b_balanced` | `near` | 99.7 | 99.7 | +0.0 | 52.3 | 1.0000 | Mars 99.7 vs 99.7; Station 99.7 vs 99.7 |
| `scale_2b_asymmetric_burst` | `direct` | 64.9 | 68.2 | -3.3 | 5.0 | 0.9971 | Mars 62.6 vs 53.7 (+9.0 pp); **Station 69.8 vs 99.4 (-29.6 pp)** |
| `scale_2b_asymmetric_burst` | `near` | 99.7 | 98.5 | +1.2 | 52.3 | 1.0000 | Mars 99.7 vs 97.9 (+1.8 pp); Station 99.7 vs 99.7 (+0.0 pp) |
| `scale_2b_staggered` | `direct` | 99.4 | 87.0 | **+12.4** | 5.0 | 1.0000 | Mars 99.4 vs 86.8 (+12.6 pp); Station 99.4 vs 87.2 (+12.2 pp) |
| `scale_2b_staggered` | `near` | 99.7 | 99.7 | +0.0 | 52.3 | 1.0000 | Mars 99.7 vs 99.7; Station 99.7 vs 99.7 |
| `scale_2b_mixed_policy` | `mixed` | 78.2 | 75.7 | +2.5 | 28.7 | 0.9831 | Mars (`direct`) 67.9 vs 51.7; Station (`near`) **88.4 vs 99.7 (-11.3 pp)**, 52.3% $\le 1\,\text{s}$ |
| `scale_2b_outage_tight` | `direct` | 53.9 | 53.9 | +0.0 | 5.0 | 1.0000 | 41.3% outage drops, 4.5% timeouts, 0.3% loss; durable `async` 100.0% |
| `scale_2b_outage_tight` | `near` | 83.7 | 83.7 | +0.0 | 52.3 | 1.0000 | 0.0% outage drops, 2.0% queue drops, 14.1% timeouts, 0.2% loss |
| `scale_2b_tri_region` | `direct` | 86.0 | 81.0 | +5.0 | 5.0 | 0.9892 | Mars (360 s) 76.7 vs 73.4; Station (180 s) 93.0 vs 88.7; **Luna (2 s) 98.8 vs 88.7** |
| `scale_2b_tri_region` | `near` | 99.7 | 99.7 | +0.0 | 52.3 | 1.0000 | All 3 regions 99.7% (52.3% $\le 1\,\text{s}$) |
<!-- END trunk scale_2b -->

### When sharing helps

With staggered demand, each region can use the other's spare capacity. Completion rose from 87.0% on separate links to 99.4% on the shared link. Queue drops fell from 7.3% to zero and timeouts from 5.2% to zero.

A burst on Mars had the opposite effect. Station's completion rate fell from 99.4% to 69.8% with direct forwarding. Across the shared link, 8.8% of tasks hit queue limits and 25.8% timed out. With mirrors in both regions, traffic fell from 248.3 TB to 148.3 TB and both regions completed 99.7% of tasks.

With a mirror only at Station, its completion rate still fell by 11.3 percentage points when the regions shared a link. Local reads took 25 ms, so Station could still finish 52.3% of tasks within a second.

### Distance and the transfer budget

In the three-region run, Luna could finish more round trips before the 250 TB budget ran out. With direct forwarding, Luna completed 98.8% of tasks and Mars completed 76.7%. With mirrors, all three regions reached 99.7% (Jain's index 1.0000). Transfers used 134.8 TB, or 53.9% of the budget, with 0.5% queue utilization.

In the balanced run, mirrors raised one-second completion from 5.0% to 52.3% and overall completion from 73.3% to 99.7%. Traffic fell from 250.0 TB to 134.8 TB, a 46.1% reduction overall and 60.4% fewer bytes per completed task.
