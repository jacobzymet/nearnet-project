# Experiment history

The times below describe individual runs. For current commands, see [verification](verification.md). The run manifest table in the [paper](../output/pdf/nearnet.pdf) lists the result manifests included at run time.

## Reproducing the December 2026 runs

<!-- BEGIN active provenance -->
The nine active manifests in [results](../results/README.md) record clean inputs (`git_dirty: false`), and all three study profiles share identical recorded inputs. The [Horizons comparison](../results/geometry.json) and [censored browser probe](../results/censored.json) are retained as historical reference runs.
<!-- END active provenance -->

To reproduce the active dataset and rebuild the PDF, run `make experiments && make paper` after setup (or `bash scripts/verify.sh --full` in a clean clone). To verify the recorded artifacts, run `make check`. The recording targets check for staged, unstaged and untracked input changes. Generated results and figures can change during a run. Direct Python commands bypass this preflight, so run `make check-recording` first if invoking them manually.

## Reference runs

These entries describe earlier development snapshots; check counts refer to those snapshots.

| Run | Observation |
|---|---|
| Archived browser probe | At 182 seconds of one-way delay, [Playwright stopped the test](../results/censored.json) at 75 seconds. In a [later run](../results/physical.json), Firefox itself timed out. Neither request completed. |
| Checkpoint replay | A fresh checkout reproduced the [three recorded SHA-256 hashes](../results/profiles.json) for flow, packet and aggregate output. Resuming from a CBOR checkpoint produced identical bytes. |
| Historical baseline | Baseline for browser demo, federation, signed delivery, and replay results (`demo.json`, `federation.json`, `carriage.json`, `replay.json`); see `results/*.json` for current values. |
| macOS verification | All 18 checks passed on macOS in 130.76 s after setup. Firefox timed out at 30.33 s. The three simulation hashes matched and all three Ubuntu jobs passed. |
| Setup and verification timing | Setup took 43.4 s and the 18 checks took 134.3 s. The hashes matched and Firefox timed out at 30.27 s. The 12 steps in `make check` took 66.2 s and left the results unchanged. |
| Apple M4 Pro verification | On an Apple M4 Pro, setup took 44.7 s and the 18 checks took 136.9 s, including 74 Rust test executions. The hashes and resumed output matched. Firefox timed out at 30.35 s. Changing one byte in a figure caused `lab/analyze.py --check` to fail. |

## Test coverage

| Question | How to check | Limit |
|---|---|---|
| How do forwarding, prediction and local copies compare? | `lab/demo.py --test`, `lab/batch.py`, `lab/analyze.py --check` | The tasks are synthetic. No people took part in the study. |
| Can Mars and Station exchange records when Earth is offline? | `lab/federation.py`, `lab/carriage.py`, `lab/replay.py` | These runs use Nearnet peers. Interoperability with NASA ION and BPv7 remains untested. |
| Can a new tunnel use a backup after a relay fails? | `lab/failover.py`, `cargo test --locked --lib gate` | Only configured relays qualify. A policy denial ends the attempt. Interrupted writes are never replayed. |
| Can Firefox read a page after delivery and lose access after withdrawal? | Check 13 in `lab/demo.py --test` follows `/docs/orbital-relay` from 404 to 200 to 410. | The three processes use loopback connections, test sites and shortened delays. |
| Do access checks survive stale clocks, restarts and lost replies? | `cargo test --locked`, `lab/demo.py --test`, `lab/vectors.py --verify`, `lab/evidence.py` | Marker scans cannot exclude leaks through memory, the OS or timing. Immediate revocation requires contact. |
| What happens at 182 seconds of one-way delay? | `lab/record.py pilot`, `lab/record.py physical`, `lab/test_evidence.py` | Software delays local traffic. It does not model radio coding or LTP. |
| How close are the simulations to their reference cases? | `lab/batch.py`, `lab/trunk.py`, `./target/debug/orbit verify`, `lab/validate_horizons.py` | The largest sampled lunar position error is 3.98% on day 12. The shared queue uses five-second intervals and whole messages without TCP or QUIC congestion control. |
| Do the dashboard controls work on small and large screens? | `npm --prefix dashboard run typecheck`, `npm --prefix dashboard run build`, `dashboard/smoke_test.py` | The browser checks use headless Firefox. |
| Can a fresh checkout reproduce the paper? | `bash scripts/verify.sh --full`, `bash paper/build.sh` | CI runs on Ubuntu 24.04. Recorded timings come from a single host (see each manifest in `results/`). |

Run `.venv/bin/python lab/licenses.py --verify` to check the dependency notices.
