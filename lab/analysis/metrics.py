"""Flow-trace streaming, case/policy aggregation, paired CIs, and regional fairness."""

from __future__ import annotations

import json
import math
from collections import defaultdict
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import numpy as np

from _shared import require

from .constants import (
    ABLATION_POLICIES,
    CASE_ORDER,
    CORE_POLICIES,
    GROUP_ORDER,
    MIRROR_POLICIES,
    POLICY_ORDER,
    REPO_ROOT,
    TRACKED_INPUTS,
)
from .fidelity import analyze_aggregate_trace, analyze_packet_trace, build_browser_pilot, build_resource_profiles
from .stats import compute_oracle, emp_quantile_inf, make_cdf_grid, paired_t_ci, sha256_file

DETAIL_CASES = ("nominal", "outage", "browser", "relay", "asymmetric", "short", "shift", "tight")
CDF_CASES = ("nominal", "outage", "browser", "asymmetric", "short", "shift")

PAIRWISE_COMPARISONS = [
    ("near", "direct"),
    ("near", "durable"),
    ("near", "cache"),
    ("near", "predict"),
    ("near", "popular"),
    ("near", "no_delta"),
    ("near", "no_index"),
    ("near", "no_dedup"),
    ("near", "no_refresh"),
    ("near", "no_adapt"),
    ("popular", "direct"),
    ("cache", "direct"),
]


DEADLINES = (1, 60, 3600, 86400)
RESOURCE_COUNTS = (
    "bytes",
    "up",
    "background",
    "seed_bytes",
    "used_background",
    "updates",
    "updates_attempted",
    "updates_received",
    "updates_installed",
    "updates_rejected",
    "queue_peak",
    "storage_peak",
    "drops",
    "timeouts",
    "expired",
    "violations",
    "packets",
    "compute_us",
)


def completion_rates(waits: np.ndarray) -> dict[str, float]:
    return {f"c{seconds}": float(np.mean(waits <= seconds)) if waits.size else 0.0 for seconds in DEADLINES}


@dataclass
class Samples:
    """Timing samples for one case and policy, pooled over seeds and regions."""

    waits: list[np.ndarray] = field(default_factory=list)
    local_ages: list[float] = field(default_factory=list)
    remote_ages: list[float] = field(default_factory=list)
    by_group: dict[str, list[float]] = field(default_factory=lambda: defaultdict(list))


def extract_cell_summary(rec: dict[str, Any], samples: Samples | None = None) -> dict[str, Any]:
    """Summarize a cell in one pass. Only flow traces retain pooled samples."""
    waits: list[float] = []
    n_local = n_pub = n_pub_local = 0
    group_stats: dict[str, dict[str, float]] = {}
    detail = samples is not None and rec["mode"] in CORE_POLICIES and rec["case"] in DETAIL_CASES
    for group in GROUP_ORDER:
        items = rec["groups"].get(group, [])
        local = 0
        start = len(waits)
        for wait, is_local, age in items:
            waits.append(math.inf if wait is None else wait / 1e6)
            if is_local:
                local += 1
            if samples is not None and age is not None:
                ages = samples.local_ages if is_local else samples.remote_ages
                ages.append(age / 1e6)
        n_local += local
        if group in ("read", "search"):
            n_pub += len(items)
            n_pub_local += local
        group_waits = np.asarray(waits[start:], dtype=np.float64)
        group_stats[group] = {
            "n": len(items),
            **{f"c{seconds}": int(np.count_nonzero(group_waits <= seconds)) for seconds in DEADLINES},
            "local": local,
        }
        if samples is not None and detail:
            samples.by_group[group].extend(group_waits.astype(np.float32).tolist())

    # Preserve the recorded float32 pooling convention and float64 cell metrics.
    w_arr = np.asarray(waits, dtype=np.float64)
    if samples is not None:
        samples.waits.append(w_arr.astype(np.float32))
    res = rec["resources"]
    return {
        "task_stream_sha256": rec["task_stream_sha256"],
        "n_total": len(waits),
        **completion_rates(w_arr),
        "fail": float(np.mean(np.isinf(w_arr))),
        "local": n_local / len(waits),
        "pub_local": n_pub_local / n_pub if n_pub else 0.0,
        "n_pub": n_pub,
        **{key: int(res[key]) for key in RESOURCE_COUNTS},
        "energy_j": float(res["energy_j"]),
        "weight": int(rec["weight"]),
        "groups": group_stats,
    }


Cells = dict[tuple[str, int, str, str], dict[str, Any]]
Pools = dict[tuple[str, str], Samples]
Streams = dict[tuple[str, int, str], tuple[str, dict[str, int]]]


def _stream_flow_trace(root: Path, cfg: dict[str, Any]) -> tuple[Cells, Pools, Streams, int]:
    flow_cells: Cells = {}
    pools: Pools = defaultdict(Samples)
    observed_streams: Streams = {}
    flow_records = 0

    with (root / "tmp/flow.jsonl").open() as f:
        for line in f:
            rec = json.loads(line)
            flow_records += 1
            case = rec["case"]
            seed = int(rec["seed"])
            reg = rec["region"]
            mode = rec["mode"]
            summary = extract_cell_summary(rec, pools[case, mode])
            require(summary["n_total"] == cfg["tasks"], f"Task count mismatch in {case}/{seed}/{reg}/{mode}")
            require(summary["violations"] == 0, f"Freshness violation in {case}/{seed}/{reg}/{mode}")
            require(
                summary["updates"] == summary["updates_installed"]
                and summary["updates_installed"] + summary["updates_rejected"] == summary["updates_received"]
                and summary["updates_received"] <= summary["updates_attempted"],
                f"Update counter conservation failed in {case}/{seed}/{reg}/{mode}",
            )
            flow_cells[(case, seed, reg, mode)] = summary

            key = (case, seed, reg)
            stream = (summary["task_stream_sha256"], {g: int(summary["groups"][g]["n"]) for g in GROUP_ORDER})
            require(observed_streams.setdefault(key, stream) == stream, f"Policy task streams differ for {key}/{mode}")

    return flow_cells, pools, observed_streams, flow_records


def _aggregate_case_policy(
    cfg: dict[str, Any], seeds: list[int], regions: list[str], cdf_grid: np.ndarray, flow_cells: Cells, pools: Pools
) -> tuple[dict[str, dict[str, list[float]]], dict[str, dict[str, Any]], dict[str, dict[str, dict[str, Any]]]]:
    cdf_curves: dict[str, dict[str, list[float]]] = {}
    case_policy: dict[str, dict[str, Any]] = {c: {} for c in CASE_ORDER}
    task_groups: dict[str, dict[str, dict[str, Any]]] = {}

    for case in CASE_ORDER:
        if case in CDF_CASES:
            cdf_curves[case] = {}
        for mode in POLICY_ORDER:
            cells = [flow_cells[(case, s, reg, mode)] for s in seeds for reg in regions]
            samples = pools[case, mode]
            all_w = np.sort(np.concatenate(samples.waits).astype(np.float64))
            fin_w = all_w[np.isfinite(all_w)]

            if case in cdf_curves and mode in CORE_POLICIES + ["no_adapt", "no_refresh"]:
                cdf_vals = np.searchsorted(all_w, cdf_grid, side="right") / float(len(all_w))
                cdf_curves[case][mode] = [round(float(x), 6) for x in cdf_vals]

            aloc = np.sort(np.asarray(samples.local_ages, dtype=np.float64))
            arem = np.sort(np.asarray(samples.remote_ages, dtype=np.float64))

            bytes_mean = float(np.mean([x["bytes"] for x in cells]))
            up_mean = float(np.mean([x["up"] for x in cells]))
            bg_mean = float(np.mean([x["background"] for x in cells]))
            seed_mean = float(np.mean([x["seed_bytes"] for x in cells]))
            used_bg_mean = float(np.mean([x["used_background"] for x in cells]))
            wasted_bg_mean = max(0.0, bg_mean - used_bg_mean)

            case_policy[case][mode] = {
                "n_cells": len(cells),
                "n_tasks": int(len(all_w)),
                **completion_rates(all_w),
                "fail_rate": float(np.mean(np.isinf(all_w))),
                "local_frac": float(np.mean([x["local"] for x in cells])),
                "public_local_frac": float(
                    sum(x["pub_local"] * x["n_pub"] for x in cells) / max(sum(x["n_pub"] for x in cells), 1)
                ),
                "median_s": emp_quantile_inf(all_w, 0.50),
                "p95_s": emp_quantile_inf(all_w, 0.95),
                "cond_median_s": emp_quantile_inf(fin_w, 0.50),
                "cond_p95_s": emp_quantile_inf(fin_w, 0.95),
                "age_local_median_s": emp_quantile_inf(aloc, 0.50),
                "age_local_p95_s": emp_quantile_inf(aloc, 0.95),
                "age_remote_median_s": emp_quantile_inf(arem, 0.50),
                "age_remote_p95_s": emp_quantile_inf(arem, 0.95),
                "bytes_mean": bytes_mean,
                "up_bytes_mean": up_mean,
                "down_bytes_mean": bytes_mean - up_mean,
                "background_bytes_mean": bg_mean,
                "seed_bytes_mean": seed_mean,
                "steady_bytes_mean": bytes_mean - seed_mean,
                "steady_bg_bytes_mean": max(0.0, bg_mean - seed_mean),
                "demand_bytes_mean": max(0.0, bytes_mean - bg_mean),
                "used_background_bytes_mean": used_bg_mean,
                "wasted_background_bytes_mean": wasted_bg_mean,
                "wasted_background_frac": (wasted_bg_mean / bg_mean) if bg_mean > 0 else 0.0,
                "updates_mean": float(np.mean([x["updates"] for x in cells])),
                "updates_attempted_mean": float(np.mean([x["updates_attempted"] for x in cells])),
                "updates_received_mean": float(np.mean([x["updates_received"] for x in cells])),
                "updates_installed_mean": float(np.mean([x["updates_installed"] for x in cells])),
                "updates_rejected_mean": float(np.mean([x["updates_rejected"] for x in cells])),
                "queue_peak_mean": float(np.mean([x["queue_peak"] for x in cells])),
                "queue_peak_max": int(max(x["queue_peak"] for x in cells)),
                "storage_peak_mean": float(np.mean([x["storage_peak"] for x in cells])),
                "storage_peak_max": int(max(x["storage_peak"] for x in cells)),
                "drops_mean": float(np.mean([x["drops"] for x in cells])),
                "timeouts_mean": float(np.mean([x["timeouts"] for x in cells])),
                "expired_mean": float(np.mean([x["expired"] for x in cells])),
                "violations_total": int(sum(x["violations"] for x in cells)),
                "compute_s_mean": float(np.mean([x["compute_us"] for x in cells]) / 1e6),
                "energy_j_mean": float(np.mean([x["energy_j"] for x in cells])),
            }

            if mode in CORE_POLICIES and case in DETAIL_CASES:
                task_groups.setdefault(case, {})[mode] = {}
                for g in GROUP_ORDER:
                    gw = np.sort(np.asarray(samples.by_group[g], dtype=np.float64))
                    n_g = int(len(gw))
                    loc_g = sum(int(x["groups"][g]["local"]) for x in cells)
                    task_groups[case][mode][g] = {
                        "n": n_g,
                        "share": n_g / float(len(all_w)),
                        **completion_rates(gw),
                        "fail_rate": float(np.mean(np.isinf(gw))) if n_g else 0.0,
                        "local_frac": loc_g / float(n_g) if n_g else 0.0,
                        "median_s": emp_quantile_inf(gw, 0.50),
                        "p95_s": emp_quantile_inf(gw, 0.95),
                    }

        baseline = case_policy[case]["direct"]
        direct_per_task = baseline["steady_bytes_mean"] / cfg["tasks"]
        for mode in POLICY_ORDER:
            mp = case_policy[case][mode]
            mp["demand_saved_vs_direct_bytes"] = baseline["demand_bytes_mean"] - mp["demand_bytes_mean"]
            for comparison in ("direct", "cache"):
                saved = case_policy[case][comparison]["demand_bytes_mean"] - mp["demand_bytes_mean"]
                for period, field_name in (("total", "background_bytes_mean"), ("steady", "steady_bg_bytes_mean")):
                    cost = mp[field_name]
                    mp[f"breakeven_{period}_mult_vs_{comparison}"] = (
                        cost / saved if mode in MIRROR_POLICIES and cost > 0 and saved > 0 else None
                    )
            policy_per_task = mp["steady_bytes_mean"] / cfg["tasks"]
            mp["seed_payback_tasks_vs_direct"] = (
                mp["seed_bytes_mean"] / (direct_per_task - policy_per_task)
                if mp["seed_bytes_mean"] > 0 and direct_per_task > policy_per_task
                else None
            )

    return cdf_curves, case_policy, task_groups


def _compute_pairwise_ci(seeds: list[int], regions: list[str], flow_cells: Cells) -> dict[str, dict[str, Any]]:
    pairwise_ci: dict[str, dict[str, Any]] = {c: {} for c in CASE_ORDER}
    for case in CASE_ORDER:
        for a, b in PAIRWISE_COMPARISONS:
            differences: dict[str, list[float]] = defaultdict(list)
            for seed in seeds:
                left = [flow_cells[case, seed, reg, a] for reg in regions]
                right = [flow_cells[case, seed, reg, b] for reg in regions]
                for metric in ("c1", "c3600", "c86400", "pub_local", "bytes"):
                    delta = np.mean([x[metric] for x in left]) - np.mean([x[metric] for x in right])
                    if metric == "bytes":
                        differences["bytes_mb"].append(delta / 1e6)
                    else:
                        differences[f"{metric}_pp"].append(delta * 100.0)
            pairwise_ci[case][f"{a}_vs_{b}"] = {
                "a": a,
                "b": b,
                **{key: paired_t_ci(values) for key, values in differences.items()},
            }
    return pairwise_ci


def _compute_fairness_region(seeds: list[int], flow_cells: Cells) -> dict[str, Any]:
    fairness_region: dict[str, dict[str, Any]] = {c: {} for c in CASE_ORDER}
    max_gap_c1: dict[str, Any] = {"abs_pp": 0.0}
    max_gap_c3600: dict[str, Any] = {"abs_pp": 0.0}
    for case in CASE_ORDER:
        for mode in POLICY_ORDER:
            d1, d36, d86, dmb, mars_c1, sta_c1, mars_c36, sta_c36 = [], [], [], [], [], [], [], []
            for s in seeds:
                m = flow_cells[(case, s, "Mars", mode)]
                st = flow_cells[(case, s, "Station", mode)]
                mars_c1.append(m["c1"] * 100.0)
                sta_c1.append(st["c1"] * 100.0)
                mars_c36.append(m["c3600"] * 100.0)
                sta_c36.append(st["c3600"] * 100.0)
                d1.append((m["c1"] - st["c1"]) * 100.0)
                d36.append((m["c3600"] - st["c3600"]) * 100.0)
                d86.append((m["c86400"] - st["c86400"]) * 100.0)
                dmb.append((m["bytes"] - st["bytes"]) / 1e6)
            ci1 = paired_t_ci(d1)
            ci36 = paired_t_ci(d36)
            fairness_region[case][mode] = {
                "mars_c1_pct": float(np.mean(mars_c1)),
                "station_c1_pct": float(np.mean(sta_c1)),
                "mars_c3600_pct": float(np.mean(mars_c36)),
                "station_c3600_pct": float(np.mean(sta_c36)),
                "diff_c1_pp": ci1,
                "diff_c3600_pp": ci36,
                "diff_c86400_pp": paired_t_ci(d86),
                "diff_bytes_mb": paired_t_ci(dmb),
            }
            if abs(ci1["mean"]) > max_gap_c1["abs_pp"]:
                max_gap_c1 = {"case": case, "mode": mode, "signed_pp": ci1["mean"], "abs_pp": abs(ci1["mean"])}
            if abs(ci36["mean"]) > max_gap_c3600["abs_pp"]:
                max_gap_c3600 = {"case": case, "mode": mode, "signed_pp": ci36["mean"], "abs_pp": abs(ci36["mean"])}
    return {"by_case": fairness_region, "max_gap_c1": max_gap_c1, "max_gap_c3600": max_gap_c3600}


def analyze_raw() -> dict[str, Any]:
    """Stream raw tmp/{flow,packet,aggregate}.jsonl and build full summary dict."""
    cfg = json.loads((REPO_ROOT / "scenarios/study.json").read_text())
    ranks = json.loads((REPO_ROOT / "data/ranks.json").read_text())
    profiles = json.loads((REPO_ROOT / "results/profiles.json").read_text())
    pilot = json.loads((REPO_ROOT / "results/pilot.json").read_text())
    physical = json.loads((REPO_ROOT / "results/physical.json").read_text())

    raw_digests: dict[str, str] = {}
    for fid in ("flow", "packet", "aggregate"):
        p = REPO_ROOT / "tmp" / f"{fid}.jsonl"
        if not p.exists():
            raise FileNotFoundError(f"Missing raw trace {p}; run lab/batch.py first.")
        digest = sha256_file(p)
        expected = profiles[fid]["raw_sha256"]
        if digest != expected:
            raise ValueError(f"Raw digest mismatch for {p}: {digest} != {expected}")
        raw_digests[fid] = digest

    flow_cells, pools, observed_streams, flow_records = _stream_flow_trace(REPO_ROOT, cfg)
    oracle = compute_oracle(cfg, ranks, observed_streams)
    cdf_grid = make_cdf_grid()
    seeds = [int(s) for s in cfg["seeds"]]
    regions = list(cfg["regions"])

    cdf_curves, case_policy, task_groups = _aggregate_case_policy(cfg, seeds, regions, cdf_grid, flow_cells, pools)
    pairwise_ci = _compute_pairwise_ci(seeds, regions, flow_cells)
    fairness = _compute_fairness_region(seeds, flow_cells)
    packet_vs_flow, packet_records, packet_violations = analyze_packet_trace(
        REPO_ROOT, profiles, flow_cells, extract_cell_summary
    )
    aggregate_vs_flow, agg_records, agg_violations = analyze_aggregate_trace(
        REPO_ROOT, cfg, profiles, flow_cells, seeds, regions, extract_cell_summary
    )
    browser_pilot = build_browser_pilot(pilot, physical)
    resource_profiles = build_resource_profiles(profiles, pilot, physical, flow_records, packet_records, agg_records)
    provenance = {
        "inputs": {rel: sha256_file(REPO_ROOT / rel) for rel in TRACKED_INPUTS},
        "raw_sha256": raw_digests,
        "outputs": {},
    }

    return {
        "meta": {
            "cases": CASE_ORDER,
            "policies": POLICY_ORDER,
            "core_policies": CORE_POLICIES,
            "ablation_policies": ABLATION_POLICIES,
            "groups": GROUP_ORDER,
            "regions": regions,
            "seeds": seeds,
            "tasks_per_cell": int(cfg["tasks"]),
            "users_per_cell": int(cfg["users"]),
            "total_flow_cells": flow_records,
            "total_flow_tasks": flow_records * int(cfg["tasks"]),
            "total_violations_all_fidelities": int(
                sum(case_policy[c][m]["violations_total"] for c in CASE_ORDER for m in POLICY_ORDER)
                + packet_violations
                + agg_violations
            ),
            "config_defaults": {
                k: cfg[k]
                for k in (
                    "patience_s",
                    "tasks",
                    "interval_s",
                    "light_s",
                    "up_bps",
                    "down_bps",
                    "cache_bytes",
                    "queue_bytes",
                    "energy_j",
                    "joules_byte",
                    "ttl_s",
                    "version_s",
                    "local_ms",
                    "packet",
                    "loss_ppm",
                    "training_s",
                    "users",
                )
            },
            "case_overrides": cfg["cases"],
        },
        "provenance": provenance,
        "cdf_grid_s": [round(float(x), 6) for x in cdf_grid],
        "cdf_curves": cdf_curves,
        "case_policy": case_policy,
        "task_groups": task_groups,
        "pairwise_ci": pairwise_ci,
        "fairness_region": fairness,
        "oracle": oracle,
        "packet_vs_flow": packet_vs_flow,
        "aggregate_vs_flow": aggregate_vs_flow,
        "browser_pilot": browser_pilot,
        "resource_profiles": resource_profiles,
    }
