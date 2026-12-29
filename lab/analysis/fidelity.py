"""Packet-vs-flow, weighted-aggregate, browser pilot, and resource profile summaries."""

from __future__ import annotations

import json
from collections import defaultdict
from collections.abc import Callable
from pathlib import Path
from typing import Any

import numpy as np

from _shared import require
from evidence import classify_probe

from .constants import CASE_ORDER, POLICY_ORDER


def summarize_err_list(rows: list[dict[str, Any]], field: str) -> dict[str, Any]:
    vals = np.asarray([abs(r[field]) for r in rows], dtype=np.float64)
    worst = max(rows, key=lambda r: abs(r[field]))
    return {
        "n": len(rows),
        "mean_abs": float(np.mean(vals)),
        "p95_abs": float(np.quantile(vals, 0.95)),
        "max_abs": float(np.max(vals)),
        "gt_5pp_count": int(np.sum(vals > 5.0)),
        "worst": {k: worst[k] for k in ("case", "seed", "region", "mode") if k in worst}
        | {"signed": float(worst[field])},
    }


def analyze_packet_trace(
    root: Path,
    profiles: dict[str, Any],
    flow_cells: dict[tuple[str, int, str, str], dict[str, Any]],
    extract_fn: Callable[[dict[str, Any]], dict[str, Any]],
) -> tuple[dict[str, Any], int, int]:
    """Stream tmp/packet.jsonl for paired packet-vs-flow approximation error."""
    pkt_errors: list[dict[str, Any]] = []
    pkt_by_case: dict[str, list[dict[str, Any]]] = defaultdict(list)
    packet_records = 0
    packet_violations = 0
    with (root / "tmp/packet.jsonl").open() as f:
        for line in f:
            rec = json.loads(line)
            packet_records += 1
            s_pkt = extract_fn(rec)
            packet_violations += s_pkt["violations"]
            require(s_pkt["violations"] == 0, "packet trace reported violations")
            key = (rec["case"], int(rec["seed"]), rec["region"], rec["mode"])
            s_flw = flow_cells[key]
            require(
                s_pkt["task_stream_sha256"] == s_flw["task_stream_sha256"], f"Packet task stream mismatch for {key}"
            )
            err = {
                "case": rec["case"],
                "seed": int(rec["seed"]),
                "region": rec["region"],
                "mode": rec["mode"],
                "c1_pp": (s_pkt["c1"] - s_flw["c1"]) * 100.0,
                "c60_pp": (s_pkt["c60"] - s_flw["c60"]) * 100.0,
                "c3600_pp": (s_pkt["c3600"] - s_flw["c3600"]) * 100.0,
                "c86400_pp": (s_pkt["c86400"] - s_flw["c86400"]) * 100.0,
                "bytes_pct": (s_pkt["bytes"] - s_flw["bytes"]) / max(s_flw["bytes"], 1) * 100.0,
            }
            pkt_errors.append(err)
            pkt_by_case[rec["case"]].append(err)

    packet_vs_flow = {
        "n_cells": packet_records,
        "seeds": profiles["packet"]["seeds"],
        "violations_total": packet_violations,
        "metrics": {
            m: summarize_err_list(pkt_errors, m) for m in ("c1_pp", "c60_pp", "c3600_pp", "c86400_pp", "bytes_pct")
        },
        "by_case": {
            case: {
                "c1_max_abs_pp": float(max(abs(r["c1_pp"]) for r in pkt_by_case[case])),
                "c3600_max_abs_pp": float(max(abs(r["c3600_pp"]) for r in pkt_by_case[case])),
                "c3600_mean_abs_pp": float(np.mean([abs(r["c3600_pp"]) for r in pkt_by_case[case]])),
                "bytes_max_abs_pct": float(max(abs(r["bytes_pct"]) for r in pkt_by_case[case])),
            }
            for case in CASE_ORDER
        },
        "abs_c3600_hist_bins": [0.0, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0],
        "abs_c3600_samples": [round(abs(r["c3600_pp"]), 4) for r in pkt_errors],
    }
    return packet_vs_flow, packet_records, packet_violations


def analyze_aggregate_trace(
    root: Path,
    cfg: dict[str, Any],
    profiles: dict[str, Any],
    flow_cells: dict[tuple[str, int, str, str], dict[str, Any]],
    seeds: list[int],
    regions: list[str],
    extract_fn: Callable[[dict[str, Any]], dict[str, Any]],
) -> tuple[dict[str, Any], int, int]:
    """Stream tmp/aggregate.jsonl (2 seeds, weight=125M) and compare against full 10-seed flow."""
    agg_cells: dict[tuple[str, int, str, str], dict[str, Any]] = {}
    agg_records = 0
    agg_violations = 0
    agg_weight = None
    with (root / "tmp/aggregate.jsonl").open() as f:
        for line in f:
            rec = json.loads(line)
            agg_records += 1
            s_agg = extract_fn(rec)
            agg_violations += s_agg["violations"]
            require(s_agg["violations"] == 0, "aggregate trace reported violations")
            agg_weight = s_agg["weight"]
            agg_cells[(rec["case"], int(rec["seed"]), rec["region"], rec["mode"])] = s_agg

    agg_seeds = [int(s) for s in profiles["aggregate"]["seeds"]]
    agg_vs_flow_same2_max = 0.0
    for k, sa in agg_cells.items():
        sf = flow_cells[k]
        require(sa["task_stream_sha256"] == sf["task_stream_sha256"], f"Aggregate task stream mismatch for {k}")
        agg_vs_flow_same2_max = max(agg_vs_flow_same2_max, abs(sa["c1"] - sf["c1"]), abs(sa["c3600"] - sf["c3600"]))

    agg_pooled_rows: list[dict[str, Any]] = []
    agg_region_rows: list[dict[str, Any]] = []
    for case in CASE_ORDER:
        for mode in POLICY_ORDER:
            a_sub = [agg_cells[(case, s, reg, mode)] for s in agg_seeds for reg in regions]
            f_sub = [flow_cells[(case, s, reg, mode)] for s in seeds for reg in regions]
            agg_pooled_rows.append(
                {
                    "case": case,
                    "mode": mode,
                    "c1_pp": (np.mean([x["c1"] for x in a_sub]) - np.mean([x["c1"] for x in f_sub])) * 100.0,
                    "c60_pp": (np.mean([x["c60"] for x in a_sub]) - np.mean([x["c60"] for x in f_sub])) * 100.0,
                    "c3600_pp": (np.mean([x["c3600"] for x in a_sub]) - np.mean([x["c3600"] for x in f_sub])) * 100.0,
                    "c86400_pp": (np.mean([x["c86400"] for x in a_sub]) - np.mean([x["c86400"] for x in f_sub]))
                    * 100.0,
                    "bytes_pct": (np.mean([x["bytes"] for x in a_sub]) - np.mean([x["bytes"] for x in f_sub]))
                    / max(np.mean([x["bytes"] for x in f_sub]), 1.0)
                    * 100.0,
                }
            )
            for reg in regions:
                ar = [agg_cells[(case, s, reg, mode)] for s in agg_seeds]
                fr = [flow_cells[(case, s, reg, mode)] for s in seeds]
                agg_region_rows.append(
                    {
                        "case": case,
                        "region": reg,
                        "mode": mode,
                        "c1_pp": (np.mean([x["c1"] for x in ar]) - np.mean([x["c1"] for x in fr])) * 100.0,
                        "c60_pp": (np.mean([x["c60"] for x in ar]) - np.mean([x["c60"] for x in fr])) * 100.0,
                        "c3600_pp": (np.mean([x["c3600"] for x in ar]) - np.mean([x["c3600"] for x in fr])) * 100.0,
                        "c86400_pp": (np.mean([x["c86400"] for x in ar]) - np.mean([x["c86400"] for x in fr])) * 100.0,
                        "bytes_pct": (np.mean([x["bytes"] for x in ar]) - np.mean([x["bytes"] for x in fr]))
                        / max(np.mean([x["bytes"] for x in fr]), 1.0)
                        * 100.0,
                    }
                )

    flagged_region_gt5 = [
        r for r in agg_region_rows if abs(r["c1_pp"]) > 5.0 or abs(r["c3600_pp"]) > 5.0 or abs(r["c86400_pp"]) > 5.0
    ]
    flagged_region_gt5.sort(key=lambda r: -max(abs(r["c1_pp"]), abs(r["c3600_pp"])))
    top_pooled_worst = sorted(agg_pooled_rows, key=lambda r: -max(abs(r["c1_pp"]), abs(r["c3600_pp"])))[:10]
    top_region_worst = sorted(agg_region_rows, key=lambda r: -max(abs(r["c1_pp"]), abs(r["c3600_pp"])))[:10]

    aggregate_vs_flow = {
        "n_cells": agg_records,
        "seeds": agg_seeds,
        "weight_per_cell": agg_weight,
        "users_per_cell": int(cfg["users"]),
        "extrapolated_users_per_region": int(agg_weight * cfg["users"]),
        "extrapolated_users_two_regions": int(agg_weight * cfg["users"] * len(regions)),
        "note": (
            "Weights extrapolate independent 8-user regional cells without shared-link "
            "contention or 2 billion independent interacting clients."
        ),
        "same_2_seed_max_diff": agg_vs_flow_same2_max,
        "violations_total": agg_violations,
        "pooled": {
            m: summarize_err_list(agg_pooled_rows, m) for m in ("c1_pp", "c60_pp", "c3600_pp", "c86400_pp", "bytes_pct")
        },
        "per_region": {
            m: summarize_err_list(agg_region_rows, m) for m in ("c1_pp", "c60_pp", "c3600_pp", "c86400_pp", "bytes_pct")
        },
        "flagged_region_gt5pp": flagged_region_gt5,
        "top_pooled_worst": top_pooled_worst,
        "top_region_worst": top_region_worst,
        "all_region_rows": agg_region_rows,
        "all_pooled_rows": agg_pooled_rows,
    }
    return aggregate_vs_flow, agg_records, agg_violations


def build_browser_pilot(pilot: dict[str, Any], physical: dict[str, Any]) -> dict[str, Any]:
    pd = pilot["data"]
    phd = physical["data"]
    tol_s = max(0.25, 0.25 * pd["virtual_s"])
    return {
        "scaled": {
            "light_ms": pd["light_us"] / 1000.0,
            "rate_mbps": pd["rate_bps"] / 1e6,
            "firefox": pd["firefox"],
            "bytes": pd["bytes"],
            "chunks": pd["chunks"],
            "causal_model_3rtt_s": pd["virtual_s"],
            "serialized_model_9chunk_s": pd["serialized_s"],
            "actual_cold_s": pd["cold_s"],
            "cold_minus_causal_s": pd["cold_s"] - pd["virtual_s"],
            "cold_minus_serialized_s": pd["cold_s"] - pd["serialized_s"],
            "cold_vs_serialized_rel_pct": (pd["cold_s"] - pd["serialized_s"]) / pd["serialized_s"] * 100.0,
            "tolerance_band_s": tol_s,
            "within_causal_and_tolerance": bool(pd["virtual_s"] - 0.005 <= pd["cold_s"] <= pd["virtual_s"] + tol_s),
            "cache_hit_s": pd["cache_s"],
            "cache_hit_bytes": pd["cache_bytes"],
            "outage_fresh_blocked": bool(pd["blocked"]),
            "reconnect_s": pd["reconnect_s"],
            "reconnect_min_1rtt_s": 2.0 * pd["light_us"] / 1e6,
            "wrong_host_error": pd["identity"],
            "elapsed_s": pilot["elapsed_s"],
            "max_child_rss_bytes": pilot["max_child_rss"],
        },
        "physical": {
            "light_s": phd["light_us"] / 1e6,
            "causal_min_3rtt_s": 6.0 * phd["light_us"] / 1e6,
            "rate_mbps": phd["rate_bps"] / 1e6,
            "firefox": phd["firefox"],
            "outcome": phd["outcome"],
            "termination": classify_probe(phd),
            "observed_s": phd["seconds"],
            "completed": bool(phd["completed"]),
            "elapsed_s": physical["elapsed_s"],
            "max_child_rss_bytes": physical["max_child_rss"],
        },
    }


def build_resource_profiles(
    profiles: dict[str, Any],
    pilot: dict[str, Any],
    physical: dict[str, Any],
    flow_records: int,
    packet_records: int,
    agg_records: int,
) -> dict[str, Any]:
    return {
        "platform": profiles["flow"]["platform"],
        "cpu": profiles["flow"]["cpu"],
        "python": profiles["flow"]["python"],
        "rust": profiles["flow"]["rust"],
        "runs": {
            "flow": {
                "records": flow_records,
                "seeds": profiles["flow"]["seeds"],
                "weight": profiles["flow"]["weight"],
                "wall_s": profiles["flow"]["seconds"],
                "cpu_s": profiles["flow"]["cpu_s"],
                "rss_bytes": profiles["flow"]["rss"],
                "raw_sha256": profiles["flow"]["raw_sha256"],
            },
            "packet": {
                "records": packet_records,
                "seeds": profiles["packet"]["seeds"],
                "weight": profiles["packet"]["weight"],
                "wall_s": profiles["packet"]["seconds"],
                "cpu_s": profiles["packet"]["cpu_s"],
                "rss_bytes": profiles["packet"]["rss"],
                "raw_sha256": profiles["packet"]["raw_sha256"],
            },
            "aggregate": {
                "records": agg_records,
                "seeds": profiles["aggregate"]["seeds"],
                "weight": profiles["aggregate"]["weight"],
                "wall_s": profiles["aggregate"]["seconds"],
                "cpu_s": profiles["aggregate"]["cpu_s"],
                "rss_bytes": profiles["aggregate"]["rss"],
                "raw_sha256": profiles["aggregate"]["raw_sha256"],
            },
            "pilot_scaled": {"wall_s": pilot["elapsed_s"], "rss_bytes": pilot["max_child_rss"]},
            "pilot_physical": {"wall_s": physical["elapsed_s"], "rss_bytes": physical["max_child_rss"]},
        },
    }
