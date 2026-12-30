# Orbital routes and the dashboard

[Explore the interactive system maps](architecture-explorer.md) in the local dashboard.

[Compare one request under four policies](follow-a-request.md#3-where-did-the-time-go).

When can two nodes exchange data, and which route gets a message there first? [`orbit`](../src/orbit/mod.rs) calculates contact windows from orbital motion and uses them to plan deliveries.

Run `make dashboard` to change the orbital scenario. Choose **Browser demo** in the sidebar to see how to start the separate Firefox experiment. Only the orbit view runs a new simulation. The regional and shared-link views display recorded results. The [command-line interface](../src/bin/orbit.rs) uses the same model.

## 1. Governing Equations

### 1.1 Two-Body Keplerian Propagation (`src/orbit/kepler.rs`)
Each orbiting celestial body or orbital relay station is parameterized by classical osculating Keplerian elements $(a, e, i, \Omega, \omega, M_0)$ and central gravitational parameter $\mu = GM$ ($\text{km}^3/\text{s}^2$) at scenario epoch $t_0$:

1. **Mean motion & mean anomaly**:
   $$n = \sqrt{\frac{\mu}{a^3}}, \qquad M(t) = (M_0 + n t) \bmod 2\pi$$
2. **Kepler's equation** solved for eccentric anomaly $E(t)$ via Newton–Raphson iteration ($|E_{k+1} - E_k| < 10^{-13}\,\text{rad}$):
   $$E - e \sin E = M(t)$$
3. **Perifocal coordinates**:
   $$x_p = a(\cos E - e), \qquad y_p = a\sqrt{1 - e^2}\sin E$$
4. **Perifocal-to-inertial rotation** $R_z(\Omega)\,R_x(i)\,R_z(\omega)$ yields the relative position vector $\vec{r}_{\text{rel}}(t) = x_p \vec{P} + y_p \vec{Q}$ in the scenario inertial frame (ICRF / Ecliptic J2000 for heliocentric scenarios). Hierarchical parent-child bodies resolve recursively as $\vec{r}_b(t) = \vec{r}_{\text{parent}(b)}(t) + \vec{r}_{\text{rel},b}(t)$.

### 1.2 Rotating Surface Station Kinematics
A surface station on body $B$ with radius $R_B$, rotation period $T_{\text{rot}}$, prime meridian angle $\theta_0$, obliquity $\varepsilon$, planetocentric latitude $\phi$, longitude $\lambda_0$, and altitude $h$ has body-fixed longitude $\lambda(t) = \lambda_0 + \theta_0 + \frac{2\pi}{T_{\text{rot}}} t$, local vector:
$$\vec{r}_{\text{local}} = R_x(-\varepsilon)\begin{bmatrix}(R_B+h)\cos\phi\cos\lambda(t) \\ (R_B+h)\cos\phi\sin\lambda(t) \\ (R_B+h)\sin\phi\end{bmatrix}$$
and outward surface normal $\hat{n}(t) = \vec{r}_{\text{local}} / \|\vec{r}_{\text{local}}\|$. In the J2000 ecliptic frame this equatorial-to-ecliptic rotation $R_x(-\varepsilon)$ (the transpose of the Hipparcos Vol. 1, Sec. 1.5 basis matrix) maps Earth's north pole to $(0, +\sin\varepsilon, +\cos\varepsilon)$. Bodies whose rotational poles are not aligned with Earth's vernal equinox (such as Mars or the Moon) require their own pole right-ascension/declination orientations beyond a single `obliquity_deg` tilt around $+X$ for exact pole-orientation fidelity.

### 1.3 Line-of-Sight, Horizon Mask & Ray-Sphere Occultation
For stations $A, B$ with displacement $\vec{v} = \vec{p}_B - \vec{p}_A$ and range $d = \|\vec{v}\|$:
- **Range constraint**: $d \le d_{\max}$ if `max_range_km` is configured.
- **Surface horizon elevation mask**: if $A$ lies on a body surface, $\sin\alpha_A = (\vec{v}\cdot\hat{n}_A)/d \ge \sin\alpha_{\min}$ (and symmetrically for $B$).
- **Third-body occultation**: for every celestial body $C$ (excluding the parent surface body of $A$ or $B$, already handled by the horizon mask) with effective occultation radius $R_{\text{occ},C}$ (e.g., Sun solar-corona exclusion radius during Mars solar conjunction), let $u^* = \operatorname{clamp}\!\left(\frac{(\vec{c}-\vec{p}_A)\cdot\vec{v}}{\|\vec{v}\|^2}, 0, 1\right)$. The link is occluded iff $\|\vec{p}_A + u^*\vec{v} - \vec{c}\| < R_{\text{occ},C}$.
- **One-way light time** ($c = 299\,792.458\text{ km/s}$): each contact window records light times at its start, midpoint, and end from $\tau_{\text{light}}(t) = \operatorname{round}(\frac{d(t)}{c}\cdot 10^6)\ \mu\text{s}$, and the router linearly interpolates between the start and end values at transmission start.

Contact boundaries detected across coarse steps $\Delta t_{\text{step}}$ are refined by binary search until the bracket is at most $100\,000\,\mu\text{s}$ ($0.1$ s) wide (with the iteration count derived from $\Delta t_{\text{step}}$), then intersected with exact microsecond **known scheduled outage** intervals (`scenario.outages`). Reason layers (scheduled outages and geometric horizon/occultation intervals) are both preserved in `down_intervals` and may overlap; total downtime uses their union, and the 2D contact chart separates outage-only spans from spans already blocked geometrically.

### 1.4 Finite-Rate Queues & Exact Arrival Timing (`nearnet::arrival_us`)
The link editor accepts acquisition time in seconds and extra transmitted bits as a percentage of payload bits. Scenario JSON uses `acquisition_us` and `overhead_per_mille`, both nonnegative integers defaulting to zero. Each uninterrupted visibility window, including the initial window and each recovery after an outage, starts with acquisition. Windows too short for acquisition carry no data. The simulator computes the distance-dependent raw rate at the midpoint of the remaining window, then rounds `raw_bps * 1000 / (1000 + overhead_per_mille)` down to whole payload bits per second. Zero payload rate closes the window. For example, 250 extra bits per 1,000 payload bits reduce 10 Mbps to 8 Mbps. These parameters approximate fixed pointing and coding costs. They do not predict signal quality or bit errors.

Every directed link $e = (u \to v)$ maintains an independent finite-rate transmitter queue cursor `tx_free_us[e]`. When a bundle of size $B$ bytes is ready at time $t_{\text{ready}}$, any feasible transmission in contact window $c = [t_{\text{start}}, t_{\text{end}}]$ with rate $R_c$ bps satisfies:
$$t_{\text{tx}} = \max(t_{\text{ready}}, \text{tx\_free}[e], t_{\text{start}}), \qquad t_{\text{tx\_end}} = \text{nearnet::arrival\_us}(t_{\text{tx}}, B, R_c, 0, \text{true}) \le t_{\text{end}}$$
$$t_{\text{arr}} = \text{nearnet::arrival\_us}(t_{\text{tx}}, B, R_c, \tau_{\text{light}}(t_{\text{tx}}), \text{true})$$
Because `nearnet::arrival_us` computes $t_{\text{tx}} + \lceil 8\,000\,000\,B / R_c \rceil + \tau_{\text{light}}$, every hop respects exact integer microsecond serialization and causal propagation.

### 1.5 Time-Dependent Routing Policies (Same Seeded Workload)
All four policies execute on the exact same SplitMix64-generated workload (shown with their dashboard UI labels in parentheses):
1. **`direct` (Direct Live)**: Live-only shortest-arrival routing; requires each hop to be UP at $t_{\text{ready}}$ with remaining contact duration $\ge$ serialization time. Each phase follows a simple path. A later arrival can use a link that was closed to an earlier arrival. When the earliest CGR route needs a future contact or revisits a previous relay, Direct Live searches alternative paths and prunes those that cannot beat the best delivery found. This search can take exponential time on dense graphs.
2. **`static_dtn` (Static DTN)**: Fixed topological shortest-hop path (tie-broken by nominal light time) with store-and-forward custody queuing across contact outages.
3. **`cgr` (Contact Routing / Contact Graph Routing)**: Time-dependent earliest-arrival Dijkstra over the known contact plan and live transmitter queue state `tx_free_us`. On each directed edge, evaluates feasible contacts (stopping once $c.\text{start\_us} \ge \text{best\_arr}$) using the current queue snapshot. Later traffic can change the route before the next hop.
4. **`cache_cgr` (Cache + Contact Routing)**: Combines CGR with a source-station LRU cache (`cache_bytes`, TTL freshness) for cacheable read requests (local hit completes in $1\,000\,\mu\text{s}$ with 0 link bytes); only the requesting source station reads, populates, or invalidates its cache, and authoritative writes traverse CGR to origin and invalidate stale local entries.

---

The latency CDF uses all scheduled requests as its denominator. Conditional p50 and p95 include only deliveries and use the first observed latency at which the empirical cumulative fraction reaches the requested percentile. With two deliveries, p50 is the faster one. With no deliveries, both percentiles are null.

## 2. CLI Reference

Build and run with Cargo. The `orbit` module itself uses only `serde` and `serde_json`; the `nearnet` crate as a whole also links `rustls`, `ring`, `rustls-pemfile`, `ciborium`, and `rusqlite` for federation, TLS, vault SQLite storage, and checkpoint support (see `Cargo.toml`).

```bash
# Run discrete-event simulation across all 4 policies (JSON on stdout or --out)
cargo run --bin orbit -- simulate --scenario scenarios/orbit_earth_mars.json --out tmp_sim.json

# Run a single policy or read scenario JSON from stdin
cargo run --bin orbit -- simulate --scenario - --policy cgr < scenarios/orbit_cislunar.json

# Sample Keplerian ephemeris positions and inter-body distances/light times at arbitrary times (s)
cargo run --bin orbit -- ephemeris --scenario scenarios/orbit_earth_mars.json --times-s 0,86400,2592000

# Run exhaustive small-graph routing verification + 1-tick analytic checks
cargo run --bin orbit -- verify

# Run Rust orbit module tests
cargo test --locked --lib orbit
```

### Interactive Dashboard
```bash
# Bundle locally installed TypeScript + Bootstrap 5 and run unit tests (npm used strictly inside dashboard/)
cd dashboard && npm run typecheck && npm run build && npm test

# Launch local Python server (invokes compiled Rust `orbit` binary on POST /api/simulate)
../.venv/bin/python server.py --port 8765

# Run server tests and Playwright Firefox headless UI smoke test
../.venv/bin/python test_server.py && ../.venv/bin/python smoke_test.py
```

---

## 3. Reproducibility & Known-Schedule Edit Log

1. **Deterministic Workloads**: Request arrival slots, read/write flags, cacheability, and Zipf-like object keys are generated with a self-contained SplitMix64 PRNG keyed by `scenario.seed`.
2. **Reproducible Scenario & Known-Schedule Edits**: Bodies and stations must have distinct IDs because both views look up trajectories by ID. Every dashboard edit (`add_body`, `add_station`, `add_link`, `update_body_orbit`, `update_station_orbit`, `add_population`, `inject_outage`) is recorded verbatim as an ordered event in `scenario.edits`. In the dashboard, topology and outage edits are explicitly labeled as **known schedule** updates visible to CGR contact planning. Re-running `orbit simulate` on an exported scenario JSON replays `scenario.edits` deterministically via `Scenario::apply_edits_validated()`.
3. **Geometry Validation Provenance**: Re-run NASA JPL Horizons validation via:
   ```bash
   .venv/bin/python lab/validate_horizons.py
   ```
   This writes [results/geometry.json](../results/geometry.json) including the exact command, Python/Rust/Cargo versions, Horizons API URLs and signatures, and SHA-256 digests of every raw Horizons response and Rust ephemeris output.

---

## 4. Validation & Verification Results

### 4.1 NASA JPL Horizons Geometry Validation ([results/geometry.json](../results/geometry.json))
- **Osculating Elements Epoch**: `2026-Jan-01 00:00 TDB` (`JD 2461041.5`)
- **Reference Frame / Plane**: `ICRF` / `Ecliptic J2000` (not elements at J2000)
- **Bodies & Windows Tested** (28 samples total):
  - `Earth@Sun`, `Mars@Sun` and their derived baseline span days 0–180 in 30-day steps. The maximum sampled Earth–Mars range error is below 0.2%. Horizons reports DE441 for Earth, Sun and Moon, and mar099 for Mars.
  - `Moon@Earth` spans days 0–24 in four-day steps. Position error peaks at 3.9762% on day 12 and falls to 1.7326% by day 24. Each orbit uses the Keplerian GM supplied with its Horizons elements, including both masses for relative Earth–Moon motion. These samples do not isolate the effect of solar perturbations.

### 4.2 Exhaustive Small Routing Verification & 1-Tick Analytic Checks (`orbit verify`)
- `analytic_single_hop_1tick`: exact match ($0\,\mu\text{s}$ error) against `nearnet::arrival_us`.
- `analytic_finite_rate_queue_1tick`: back-to-back bundles on an $80\,\text{kbps}$, $1.000000\,\text{s}$ light-time link match analytic arrival times and queue wait to exact $1\,\mu\text{s}$ tick.
- `exhaustive_small_routing_direct_vs_bruteforce` checks 240 queries with a live contact required at each arrival. The two policies total 480 comparisons.
- `exhaustive_small_routing_cgr_vs_bruteforce`: 60 randomized multi-contact directed graphs (3–5 nodes, 240 queries, heterogeneous bitrates & light times, pre-existing queue occupancy) verified against exhaustive DFS over all simple paths and contact sequences with **0 mismatches**. (During development, this test caught and led to fixing a non-FIFO earliest-contact assumption when later higher-rate contacts overtake earlier low-rate contacts.)

---

## 5. Limitations & Modeling Assumptions

1. **Two-Body Keplerian Dynamics**: Planetary and satellite motion omits N-body gravitational perturbations, Earth/Mars $J_2$ oblateness nodal precession, atmospheric drag, and relativistic light-time bending.
2. **Known Contact Schedule Assumption**: Dashboard topology and outage edits enter the known contact schedule consumed by CGR; modeling unannounced/surprise link failures with reactive custody re-routing is outside this contact-plan scope.
3. **Bundle-Level Link Layer**: Links use finite-rate FIFO serialization queues and linear light-time interpolation across contact windows via `nearnet::arrival_us`, without modeling packet-level TCP/QUIC congestion control, ARQ retransmissions, or dynamic link-budget atmospheric attenuation.
4. **Visual Scale Compression in 3D/2D Views**: Because solar-system distances ($\sim 10^8\,\text{km}$) and surface/LEO altitudes ($\sim 10^3\,\text{km}$) span five orders of magnitude, the default 3D/2D visual projection uses hierarchical logarithmic compression (toggleable to True Linear Scale in 3D); all simulation physics, occlusion checks, and light times always use exact unscaled 3D kilometers in Rust.

## 6. Live Orbital Simulation vs. Pre-Recorded Benchmark Views

The [local dashboard](../dashboard/) opens on the Earth–Mars scenario. Choose a routing policy, then use **Play**, **Back** and **Forward** to follow the simulation clock. Switch to **2D schedule** to inspect contact windows and the reason a link is unavailable.

### Reading the orbit view

Drag to rotate. Shift-drag or drag with two fingers to pan. Scroll or pinch to zoom around the pointer or the midpoint between your fingers. Double-click a marker or choose a focus target to follow it. **Top view** looks down the positive ecliptic Z axis. With the map focused, the arrow keys rotate, Shift plus arrows pans, + and − zoom, and Home resets the camera.

The orbit lines show one revolution computed from the scenario's orbital elements, centered on the parent at the current time. A line can extend beyond the period covered by the experiment. The globes have illustrative textures and enlarged radii. Station markers remain visible on both sides. **Linear km** removes distance compression but keeps the markers enlarged. Bundle markers indicate progress from transmission start to arrival.

### Does the link cross the Sun?

Near conjunction the Earth–Mars link can overlap the enlarged Sun in projection. Both maps leave a gap around its symbol. The small cross section below the 3D map compares the nearest link (blue line) with the solar exclusion radius (dashed circle) and the Sun (solid disk) on one linear scale. It uses the shortest distance from the Sun's center to the segment between the two stations, estimated from interpolated 3D positions in kilometers. For example, at the start of the default scenario, Jezero to Goldstone passes about 5.91 million km from the center. The exclusion radius is 4.80 million km. Mars still blocks the link at the horizon. The Rust contact schedule determines whether a link can carry traffic.

Select **Inspect solar clearance** to pause at the current time and see the gap. At T+13:31:40 the Jezero–Goldstone line clears the solar exclusion boundary by about 779,000 km, but Earth still blocks the link at Goldstone. The link opens at T+17:00:00 after the scheduled outage ends.

![Jezero–Goldstone link above the solar exclusion boundary at T+13:31:40](../output/dashboard/solar.png)

### Comparing requests

Select a policy row to change playback and the request list together. Selecting a request pauses at its creation time. Its timeline breaks each hop into queue wait, serialization and signal travel. The event stream orders events by simulation time, breaking ties by simulator sequence.

The dashboard shows two sources of results.

1. **Live four-policy `orbit` simulator:** Editing celestial bodies, stations, links, or scheduled outages sends the active scenario to `dashboard/server.py` (`POST /api/simulate`), which invokes the compiled Rust `orbit` binary live to evaluate the four time-dependent routing policies (**Direct Live**, **Static DTN**, **Contact Routing**, **Cache + Contact Routing**) over the computed Keplerian contact plan.
2. **Pre-recorded `study` & `trunk` benchmark viewer (Task completion tab):** The **Task completion** (`Saved`) tab does **not** run live simulations. Instead, it renders static, pre-recorded benchmark artifacts served from disk:
   - **Regional 12-policy `study` table (`/api/study` -> [results/case_policy_metrics.csv](../results/case_policy_metrics.csv)):** Compares the local reference (`local`), forwarding (`direct`), durable carriage (`durable`), ordinary HTTP caching (`cache`), endpoint prediction (`predict`), static popularity (`popular`), adaptive replication (`near`), and five ablations across 13 paired scenarios and two independent 8-user regional cells (`Mars` and `Station`), with deadline selectors for `1 s`, `60 s`, `3,600 s`, and `86,400 s`.
   - **2B-user shared-FIFO `trunk` table (`/api/trunk` -> [results/trunk.json](../results/trunk.json)):** Summarizes the six `scale_2b_*` shared-bottleneck cases (`shared_fifo` vs. `matched_independent`) up to 2,000,000,000 represented users.
   Changing the live orbital scenario does not modify these recorded `study` or `trunk` tables; regenerate them offline via `make experiments` (`lab/batch.py` + `lab/analyze.py` and `lab/trunk.py`).

**Export JSON** saves the base orbital scenario and schedule edits, and **Import JSON** reproduces the sequence deterministically. A rejected edit leaves the last successful scenario intact. Imports are limited to plain text labels and hex colors. The local viewer caps input at 2 MB, with at most 128 nodes, 256 links, 256 edits, 2,000 requests, 10,000 objects per catalog, 2,000 requested trajectory samples (the engine renders 16 to 720), and 250,000 directed link sampling intervals. Each direction counts separately, including the last partial interval. The default contact step is 60 seconds. Edits that replace an existing ID count only the final version toward the workload limits. Use the `orbit` CLI directly for larger trusted inputs. The local server binds only to loopback addresses (`127.0.0.1`, `localhost`, `::1`; non-loopback `--host` values fail early at startup), is intended for one user with trusted scenarios, and has no authentication or hard process memory sandbox.

See the [glossary](glossary.md) for routing terms and the [documentation index](README.md) for the other experiments.
