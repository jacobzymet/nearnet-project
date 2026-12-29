"""Validate the experimental design independently of the analysis code."""

import argparse
import csv
import hashlib
import json
import math
from collections.abc import Iterable
from itertools import product
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
GROUPS = {"read", "search", "private", "write", "async", "service"}
PROFILE_KEYS = ("flow", "packet", "aggregate")


def check_profiles_provenance(profiles: dict[str, Any]) -> None:
    """Require all three study profiles to record clean inputs with matching input digests."""
    recorded_inputs: dict[str, object] = {}
    for fidelity in PROFILE_KEYS:
        entry = profiles.get(fidelity)
        if not isinstance(entry, dict):
            raise ValueError(f"profiles.json missing {fidelity} entry")
        if entry.get("git_dirty") is not False:
            raise ValueError(f"{fidelity}: git_dirty must be false (got {entry.get('git_dirty')!r})")
        inputs = entry.get("inputs")
        if not isinstance(inputs, dict) or not inputs:
            raise ValueError(f"{fidelity}: missing recorded input hashes")
        recorded_inputs[fidelity] = inputs
    if len({json.dumps(inputs, sort_keys=True) for inputs in recorded_inputs.values()}) != 1:
        detail = ", ".join(
            f"{k}={len(inputs) if isinstance(inputs, dict) else 'invalid'}" for k, inputs in recorded_inputs.items()
        )
        raise ValueError(f"profiles.json recorded inputs disagree across fidelities ({detail})")


def check_trace(rows: Iterable[dict[str, Any]], config: dict[str, Any], profile: dict[str, Any], fidelity: str) -> None:
    seeds = config["seeds"][: 10 if fidelity == "flow" else 2]
    users = int(config["users"])
    if users <= 0 or (fidelity == "aggregate" and 1_000_000_000 % users != 0):
        raise ValueError(f"{fidelity}: unsupported users count {users} for aggregate weight")
    for case_name, overrides in config["cases"].items():
        if "users" in overrides and int(overrides["users"]) != users:
            raise ValueError(f"{fidelity}: case {case_name} overrides users={overrides['users']} != {users}")
    weight = 1_000_000_000 // users if fidelity == "aggregate" else 1
    if profile["seeds"] != seeds or profile["weight"] != weight:
        raise ValueError(f"{fidelity}: inconsistent profile seeds or weight")
    axes = (config["cases"], seeds, config["regions"], config["policies"])
    if any(not axis or len(set(axis)) != len(axis) for axis in axes):
        raise ValueError("Empty or repeated experimental design levels")
    pending = set(product(*axes))
    for line, row in enumerate(rows, 1):
        key = (row["case"], row["seed"], row["region"], row["mode"])
        label = f"{fidelity} line {line} {key}"
        if key not in pending:
            raise ValueError(f"{label}: duplicate or unexpected cell")
        pending.remove(key)
        groups = row["groups"]
        tasks = config["cases"][key[0]].get("tasks", config["tasks"])
        if groups.keys() - GROUPS or sum(map(len, groups.values())) != tasks:
            raise ValueError(f"{label}: incorrect task groups or count")
        if row["weight"] != weight:
            raise ValueError(f"{label}: inconsistent task weight")
        for group in groups.values():
            for wait, local, age in group:
                if type(local) is not bool or any(x is not None and (type(x) is not int or x < 0) for x in (wait, age)):
                    raise ValueError(f"{label}: invalid task observation")
        res = row.get("resources")
        if isinstance(res, dict) and "updates_installed" in res:
            upd = res["updates"]
            att = res["updates_attempted"]
            rec = res["updates_received"]
            ins = res["updates_installed"]
            rej = res["updates_rejected"]
            if not (upd == ins and ins + rej == rec and rec <= att):
                raise ValueError(f"{label}: update counter conservation failed")
    if pending:
        raise ValueError(f"{fidelity}: missing {len(pending)} cells, including {min(pending)}")


def check_summary(root: Path, config: dict[str, Any]) -> None:
    profiles_path = root / "results/profiles.json"
    if profiles_path.is_file():
        check_profiles_provenance(json.loads(profiles_path.read_text()))
    summary = json.loads((root / "results/summary.json").read_text())
    provenance = summary["provenance"]
    for section in ("inputs", "outputs"):
        if not provenance[section]:
            raise ValueError(f"Missing analysis {section}")
        for rel, expected in provenance[section].items():
            path = (root / rel).resolve()
            if not path.is_relative_to(root) or hashlib.sha256(path.read_bytes()).hexdigest() != expected:
                raise ValueError(f"Stale analysis {section}: {rel}")
    pending = set(product(config["cases"], config["policies"]))
    with (root / "results/case_policy_metrics.csv").open(newline="") as stream:
        for row in csv.DictReader(stream):
            key = case, policy = row.pop("case"), row.pop("mode")
            if key not in pending:
                raise ValueError(f"Duplicate or unexpected summary row {key}")
            pending.remove(key)
            metrics = summary["case_policy"][case][policy]
            if row.keys() != metrics.keys():
                raise ValueError(f"Metric columns differ for {key}")
            for field, raw in row.items():
                if (None if raw == "" else float(raw)) != metrics[field]:
                    raise ValueError(f"CSV and summary disagree for {key} {field}")
            rates = [metrics[k] for k in ("c1", "c60", "c3600", "c86400")]
            if not all(math.isfinite(x) and 0 <= x <= 1 for x in rates) or sorted(rates) != rates:
                raise ValueError(f"Invalid cumulative deadline rates for {key}")
            count = config["cases"][case].get("tasks", config["tasks"])
            if metrics["n_tasks"] != count * len(config["regions"]) * len(config["seeds"]):
                raise ValueError(f"Incorrect task denominator for {key}")
    if pending:
        raise ValueError(f"Missing summary rows including {min(pending)}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--raw", action="store_true")
    args = parser.parse_args()
    config = json.loads((ROOT / "scenarios/study.json").read_text())
    if args.raw:
        profiles = json.loads((ROOT / "results/profiles.json").read_text())
        check_profiles_provenance(profiles)
        for fidelity in PROFILE_KEYS:
            with (ROOT / f"tmp/{fidelity}.jsonl").open() as stream:
                check_trace(map(json.loads, stream), config, profiles[fidelity], fidelity)
    else:
        check_summary(ROOT, config)
    print("Study traces verified" if args.raw else "Study summary and artifacts verified")


if __name__ == "__main__":
    main()
