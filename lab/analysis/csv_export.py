"""CSV export helpers for Nearnet study summary tables."""

from __future__ import annotations

import csv
from pathlib import Path
from typing import Any

from .constants import CASE_ORDER, CORE_POLICIES, GROUP_ORDER, POLICY_ORDER


def write_csv(path: Path, fieldnames: list[str], rows: list[dict[str, Any]]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=fieldnames, lineterminator="\n")
        w.writeheader()
        w.writerows(rows)


def render_csvs(summary: dict[str, Any], results_dir: Path) -> list[Path]:
    written: list[Path] = []

    def export(name: str, rows: list[dict[str, Any]], labels: tuple[str, ...] = ()) -> None:
        fields = list(rows[0])
        if labels:
            fields = [*labels, *sorted(set(fields).difference(labels))]
        path = results_dir / f"{name}.csv"
        write_csv(path, fields, rows)
        written.append(path)

    export(
        "case_policy_metrics",
        [
            {"case": case, "mode": mode, **summary["case_policy"][case][mode]}
            for case in CASE_ORDER
            for mode in POLICY_ORDER
        ],
        ("case", "mode"),
    )
    export(
        "task_groups",
        [
            {"case": case, "mode": mode, "group": g, **summary["task_groups"][case][mode][g]}
            for case in CASE_ORDER
            if case in summary["task_groups"]
            for mode in CORE_POLICIES
            for g in GROUP_ORDER
        ],
        ("case", "mode", "group"),
    )

    def interval(data: dict[str, Any], metric: str, unit: str = "pp") -> dict[str, float]:
        values = data[f"{metric}_{unit}"]
        return {f"{metric}_{stat}_{unit}": values[stat] for stat in ("mean", "lo", "hi")}

    pairwise = []
    fairness = []
    for case in CASE_ORDER:
        for pair, d in sorted(summary["pairwise_ci"][case].items()):
            pairwise.append(
                {
                    "case": case,
                    "comparison": pair,
                    "a": d["a"],
                    "b": d["b"],
                    "n_seeds": d["c1_pp"]["n"],
                    **interval(d, "c1"),
                    **interval(d, "c3600"),
                    **interval(d, "c86400"),
                    "pub_local_mean_pp": d["pub_local_pp"]["mean"],
                    **interval(d, "bytes", "mb"),
                }
            )
        for mode in POLICY_ORDER:
            d = summary["fairness_region"]["by_case"][case][mode]
            row: dict[str, Any] = {"case": case, "mode": mode}
            for metric in ("c1", "c3600"):
                for region in ("mars", "station"):
                    key = f"{region}_{metric}_pct"
                    row[key] = d[key]
                row.update(interval(d, f"diff_{metric}"))
            row["diff_bytes_mean_mb"] = d["diff_bytes_mb"]["mean"]
            fairness.append(row)
    export("pairwise_ci", pairwise)
    export("fairness_region", fairness)

    fidelity = []
    for scope in ("region", "pooled"):
        for r in summary["aggregate_vs_flow"][f"all_{scope}_rows"]:
            gt5 = any(abs(r[k]) > 5.0 for k in ("c1_pp", "c3600_pp", "c86400_pp"))
            fidelity.append(
                {
                    "comparison": f"aggregate_2seed_vs_flow_10seed_{scope}",
                    "case": r["case"],
                    "region": r["region"] if scope == "region" else "ALL",
                    **{key: r[key] for key in ("mode", "c1_pp", "c60_pp", "c3600_pp", "c86400_pp", "bytes_pct")},
                    "flag_gt_5pp": int(gt5),
                }
            )
    export("fidelity_errors", fidelity)

    bounds = []
    for case in CASE_ORDER:
        ob = summary["oracle"]["by_case"][case]
        cp = summary["case_policy"][case]
        bounds.append(
            {
                "case": case,
                "cache_kib": ob["cache_kib"],
                "small_m": ob["small_m"],
                "small_cap_kib": ob["small_cap_kib"],
                "small_mean_hits": ob["small_mean_hits"],
                "oracle_static_raw_public_pct": ob["static_raw_public_frac"] * 100.0,
                "oracle_static_raw_total_1s_pct": ob["static_raw_total_1s_frac"] * 100.0,
                "oracle_static_indexed_public_pct": ob["static_indexed_public_frac"] * 100.0,
                "oracle_static_indexed_total_1s_pct": ob["static_indexed_total_1s_frac"] * 100.0,
                "oracle_two_phase_public_pct": ob["two_phase_raw_public_frac"] * 100.0,
                "oracle_auth_ceiling_1s_pct": ob["auth_ceiling_total_1s_frac"] * 100.0,
                "near_public_local_pct": cp["near"]["public_local_frac"] * 100.0,
                "near_total_1s_pct": cp["near"]["c1"] * 100.0,
                "popular_public_local_pct": cp["popular"]["public_local_frac"] * 100.0,
                "no_adapt_public_local_pct": cp["no_adapt"]["public_local_frac"] * 100.0,
                "cache_public_local_pct": cp["cache"]["public_local_frac"] * 100.0,
            }
        )
    export("oracle_bounds", bounds)
    return written
