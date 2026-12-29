"""Run the multi-fidelity study batch and write results/profiles.json."""

from __future__ import annotations

import json
import time

from _shared import PROBE_TIMEOUT_S, REPO_ROOT, require, run_captured, sha256_file
from _shared.inputs import rust_inputs
from record import manifest

FIDELITIES = [("flow", 10), ("packet", 2), ("aggregate", 2)]


def run_batch() -> dict[str, dict]:
    """Execute each fidelity run, verify exit status, and return profile manifests."""
    tmp_dir = REPO_ROOT / "tmp"
    tmp_dir.mkdir(exist_ok=True)
    scenario = "scenarios/study.json"
    cfg = json.loads((REPO_ROOT / scenario).read_text())
    users = int(cfg["users"])
    require(users > 0 and 1_000_000_000 % users == 0, f"unsupported study users count for aggregate scaling: {users}")
    for case_name, overrides in cfg["cases"].items():
        if "users" in overrides and int(overrides["users"]) != users:
            raise ValueError(f"case {case_name!r} overrides users={overrides['users']} != base users={users}")
    aggregate_weight = 1_000_000_000 // users
    profiles: dict[str, dict] = {}
    for fidelity, count in FIDELITIES:
        cmd = ["target/release/study", scenario, fidelity, str(count)]
        inputs = [scenario, *rust_inputs("study"), "data/ranks.json", "lab/batch.py", "lab/record.py"]
        run = manifest(cmd, inputs)
        run.update(seeds=cfg["seeds"][:count], weight=aggregate_weight if fidelity == "aggregate" else 1)
        raw_path = tmp_dir / f"{fidelity}.jsonl"
        started = time.perf_counter()
        with raw_path.open("wb") as stream:
            result = run_captured(cmd, cwd=REPO_ROOT, timeout=PROBE_TIMEOUT_S, stdout_file=stream)
        detail = result.stderr.decode(errors="replace").strip()
        require(result.returncode == 0, f"{fidelity} study exited with status {result.returncode}: {detail}")
        run.update(
            seconds=time.perf_counter() - started,
            cpu_s=result.cpu_s,
            rss=result.rss_bytes,
            raw_sha256=sha256_file(raw_path),
        )
        profiles[fidelity] = run
        print(fidelity, run["seconds"], run["rss"], flush=True)
    return profiles


def main() -> int:
    """Run the batch and write results/profiles.json."""
    profiles = run_batch()
    out_path = REPO_ROOT / "results" / "profiles.json"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(profiles, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
