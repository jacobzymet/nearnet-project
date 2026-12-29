"""Reproducible runner and acceptance verifier for Nearnet shared-link trunk contention."""

from __future__ import annotations

import argparse
import json
import math
import platform
import statistics
import sys
import time
from pathlib import Path
from typing import Any

from _shared import (
    BUILD_TIMEOUT_S,
    DEFAULT_CMD_TIMEOUT_S,
    PROBE_TIMEOUT_S,
    REPO_ROOT,
    display_path,
    require,
    run_captured,
    run_cmd,
    sanitize_command,
    sanitize_metadata,
    sha256_bytes,
    sha256_file,
    shared_lab_inputs,
    source_dirty,
)
from _shared.inputs import rust_inputs

SCENARIO_PATH = REPO_ROOT / "scenarios" / "trunk.json"
BIN_PATH = REPO_ROOT / "target" / "release" / "trunk"
DEFAULT_OUT = REPO_ROOT / "results" / "trunk.json"

# Acceptance thresholds for the shared-trunk manifest checks.
MAX_RSS_BYTES = 64_000_000
MAX_EVENT_QUEUE_LEN = 50_000
MAX_PENDING_SEGMENTS = 50_000
MAX_REPRESENTED_USERS = 2_000_000_000
OVERLAP_MAX_TASK_START_DIFF = 0
OVERLAP_MAX_OVERALL_MAE_COMP_PP = 1.0
OVERLAP_MAX_GROUP_MAE_COMP_PP = 3.0
OVERLAP_MAX_1024_COMP_PP = 1.0
STATION_INTERFERENCE_MAX_PP = -10.0
STAGGERED_GAIN_MIN_PP = 5.0
NEAR_1S_GAIN_MIN_PP = 40.0
NEAR_COMP_GAIN_MIN_PP = 20.0
NEAR_BYTE_REDUCTION_MIN_PCT = 40.0
NEAR_BPC_REDUCTION_MIN_PCT = 55.0
MIXED_STATION_1S_MIN_PCT = 50.0

INPUT_FILES = [*rust_inputs("trunk"), "data/ranks.json", "scenarios/trunk.json", "lab/trunk.py", *shared_lab_inputs()]


def cmd_output(*cmd: str) -> str:
    """Run a command from the repository root and return stripped stdout."""
    return run_cmd(cmd, cwd=REPO_ROOT, timeout=DEFAULT_CMD_TIMEOUT_S)


def mean(xs: list[float]) -> float:
    return sum(xs) / len(xs) if xs else 0.0


def build_release() -> list[str]:
    cmd = ["cargo", "build", "--locked", "--release", "--bin", "trunk"]
    run_cmd(cmd, cwd=REPO_ROOT, timeout=BUILD_TIMEOUT_S)
    if not BIN_PATH.exists():
        raise RuntimeError(f"missing built binary: {BIN_PATH}")
    return cmd


def run_trunk(cmd: list[str]) -> tuple[bytes, dict[str, Any]]:
    """Run trunk binary and capture stdout bytes + wall/CPU/RSS safely."""
    result = run_captured(cmd, cwd=REPO_ROOT, timeout=PROBE_TIMEOUT_S)
    if result.returncode != 0:
        detail = result.stderr.decode("utf-8", errors="replace")
        raise RuntimeError(f"trunk exited with {result.returncode}: {detail}")
    raw = result.stdout
    perf = {
        "wall_s": result.wall_s,
        "cpu_s": result.cpu_s,
        "rss_bytes": result.rss_bytes,
        "raw_sha256": sha256_bytes(raw),
    }
    return raw, perf


def verify_record_conservation(rec: dict) -> None:
    tot = rec["totals"]
    res = rec["resources"]
    bud = rec["budgets"]
    cons = rec["conservation"]
    require(cons["all_ok"] is True, f"Rust reported conservation failure: {rec['case']}")
    accounted = (
        tot["completed_local"]
        + tot["completed_remote"]
        + tot["dropped_queue"]
        + tot["dropped_energy"]
        + tot["dropped_outage"]
        + tot["dropped_loss"]
        + tot["timed_out"]
    )
    require(
        accounted == tot["tasks_started"],
        (f"task conservation mismatch in {rec['case']}: {accounted} != {tot['tasks_started']}"),
    )
    require(
        tot["within_1s"] <= tot["within_60s"] <= tot["within_3600s"] <= tot["within_86400s"] == tot["completed_total"]
    )
    require(res["up_bytes"] + res["down_bytes"] == res["total_bytes"])
    require(res["demand_bytes"] + res["background_bytes"] == res["total_bytes"])
    require(res["used_background_bytes"] <= res["background_bytes"])
    require(res["seed_bytes"] <= res["background_bytes"])
    require(res["queue_peak_bytes"] <= bud["queue_bytes"])
    require(res["energy_j"] <= bud["energy_j"] + 1e-06)
    require(res["violations"] == 0)

    reg_bytes = 0
    reg_tasks = 0
    for reg in rec["regions"]:
        require(reg["conserved"] is True)
        r_acc = (
            reg["completed_local"]
            + reg["completed_remote"]
            + reg["dropped_queue"]
            + reg["dropped_energy"]
            + reg["dropped_outage"]
            + reg["dropped_loss"]
            + reg["timed_out"]
        )
        require(r_acc == reg["tasks_started"])
        require(reg["storage_peak_bytes"] <= bud["cache_bytes_per_region"])
        require(reg["violations"] == 0)
        require(sum(c["started"] for c in reg["classes"].values()) == reg["tasks_started"])
        require(sum(c["completed"] for c in reg["classes"].values()) == reg["completed_total"])
        reg_bytes += reg["total_bytes"]
        reg_tasks += reg["tasks_started"]
    require(reg_bytes == res["total_bytes"])
    require(reg_tasks == tot["tasks_started"])


def opt_mean(vals: list[int | None]) -> float | None:
    present = [v for v in vals if v is not None]
    if len(present) != len(vals) or not present:
        return None
    return mean([float(v) for v in present])


def completion_metrics(rows: list[dict]) -> dict[str, float]:
    metrics = {
        f"{key}_mean": mean([r[key] for r in rows])
        for key in ("completion_frac", "frac_1s", "frac_60s", "frac_3600s", "frac_86400s")
    }
    for cause in ("queue", "energy", "outage", "loss"):
        metrics[f"drop_{cause}_frac_mean"] = mean([r[f"dropped_{cause}"] / max(1, r["tasks_started"]) for r in rows])
    return metrics


def summarize_group(rows: list[dict]) -> dict:
    r0 = rows[0]
    n = len(rows)
    regions_out = []
    for i, reg0 in enumerate(r0["regions"]):
        regs = [r["regions"][i] for r in rows]
        classes_out = {}
        for cname in reg0["classes"]:
            classes_out[cname] = {
                "started_mean": mean([g["classes"][cname]["started"] for g in regs]),
                "completed_mean": mean([g["classes"][cname]["completed"] for g in regs]),
                "completion_frac_mean": mean([g["classes"][cname]["completion_frac"] for g in regs]),
            }
        regions_out.append(
            {
                "name": reg0["name"],
                "policy": reg0["policy"],
                "represented_users": reg0["represented_users"],
                "light_s": reg0["light_s"],
                "tasks_started": reg0["tasks_started"],
                **completion_metrics(regs),
                "completion_frac_min": min(g["completion_frac"] for g in regs),
                "completion_frac_max": max(g["completion_frac"] for g in regs),
                "public_local_frac_mean": mean([g["public_local_frac"] for g in regs]),
                **{
                    f"{key}_mean": opt_mean([g[key] for g in regs])
                    for key in ("p50_us", "p95_us", "cond_p50_us", "cond_p95_us")
                },
                "timeout_frac_mean": mean([g["timed_out"] / max(1, g["tasks_started"]) for g in regs]),
                "total_bytes_mean": mean([g["total_bytes"] for g in regs]),
                "energy_j_mean": mean([g["energy_j"] for g in regs]),
                "storage_peak_bytes_max": max(g["storage_peak_bytes"] for g in regs),
                "classes": classes_out,
            }
        )

    return {
        "case": r0["case"],
        "policy": r0["policy"],
        "mode": r0["mode"],
        "engine": r0["engine"],
        "seeds_count": n,
        "represented_users": r0["represented_users"],
        "budgets": r0["budgets"],
        "tasks_started": r0["totals"]["tasks_started"],
        **completion_metrics([r["totals"] for r in rows]),
        "completion_frac_sd": (statistics.stdev([r["totals"]["completion_frac"] for r in rows]) if n > 1 else 0.0),
        "timeout_frac_mean": mean([r["totals"]["timeout_frac"] for r in rows]),
        "total_bytes_mean": mean([r["resources"]["total_bytes"] for r in rows]),
        "demand_bytes_mean": mean([r["resources"]["demand_bytes"] for r in rows]),
        "background_bytes_mean": mean([r["resources"]["background_bytes"] for r in rows]),
        "wasted_background_frac_mean": mean([r["resources"]["wasted_background_frac"] for r in rows]),
        "queue_peak_bytes_max": max(r["resources"]["queue_peak_bytes"] for r in rows),
        "queue_utilization_max": max(r["resources"]["queue_utilization"] for r in rows),
        "mean_queue_wait_us_mean": mean([r["resources"]["mean_queue_wait_us"] for r in rows]),
        "max_queue_wait_us_max": max(r["resources"]["max_queue_wait_us"] for r in rows),
        "energy_j_mean": mean([r["resources"]["energy_j"] for r in rows]),
        "energy_utilization_mean": mean([r["resources"]["energy_utilization"] for r in rows]),
        "jain_completion_mean": mean([r["fairness"]["jain_completion"] for r in rows]),
        "jain_3600s_mean": mean([r["fairness"]["jain_3600s"] for r in rows]),
        "min_max_completion_ratio_mean": mean([r["fairness"]["min_max_completion_ratio"] for r in rows]),
        "max_min_completion_gap_pp_mean": mean([r["fairness"]["max_min_completion_gap_pp"] for r in rows]),
        "region0_minus_region1_pp_mean": mean([r["fairness"]["region0_minus_region1_pp"] for r in rows])
        if r0["fairness"]["region0_minus_region1_pp"] is not None
        else None,
        "max_event_queue_len": max(r["memory_bounds"]["max_event_queue_len"] for r in rows),
        "max_pending_segments": max(r["memory_bounds"]["max_pending_segments"] for r in rows),
        "all_conserved": all(r["conservation"]["all_ok"] for r in rows),
        "regions": regions_out,
    }


def compute_overlap_errors(by_key: dict, cfg: dict) -> tuple[list[dict], dict]:
    table = []
    all_comp_abs = []
    all_3600_abs = []
    all_1s_abs = []
    all_byte_rel = []
    all_jain_abs = []
    max_task_diff = 0

    for case_name, cdef in cfg["cases"].items():
        if not cdef.get("overlap_detailed", False):
            continue
        policies = cdef.get("policies", cfg["policies"])
        modes = cdef.get("modes", cfg["modes"])
        for pol in policies:
            for mode in modes:
                det_rows = sorted(by_key[(case_name, pol, mode, "detailed")], key=lambda r: r["seed"])
                coh_rows = sorted(by_key[(case_name, pol, mode, "cohort")], key=lambda r: r["seed"])
                require(len(det_rows) == len(coh_rows) > 0)
                comp_signed = []
                comp_abs = []
                f1_abs = []
                f36_abs = []
                byte_rel = []
                jain_abs = []
                for d, c in zip(det_rows, coh_rows, strict=False):
                    require(d["seed"] == c["seed"])
                    tdiff = abs(c["totals"]["tasks_started"] - d["totals"]["tasks_started"])
                    max_task_diff = max(max_task_diff, tdiff)
                    dc = (c["totals"]["completion_frac"] - d["totals"]["completion_frac"]) * 100.0
                    comp_signed.append(dc)
                    comp_abs.append(abs(dc))
                    f1_abs.append(abs(c["totals"]["frac_1s"] - d["totals"]["frac_1s"]) * 100.0)
                    f36_abs.append(abs(c["totals"]["frac_3600s"] - d["totals"]["frac_3600s"]) * 100.0)
                    byte_rel.append(
                        abs(c["resources"]["total_bytes"] - d["resources"]["total_bytes"])
                        / max(1, d["resources"]["total_bytes"])
                        * 100.0
                    )
                    jain_abs.append(abs(c["fairness"]["jain_completion"] - d["fairness"]["jain_completion"]))
                all_comp_abs.extend(comp_abs)
                all_1s_abs.extend(f1_abs)
                all_3600_abs.extend(f36_abs)
                all_byte_rel.extend(byte_rel)
                all_jain_abs.extend(jain_abs)
                table.append(
                    {
                        "case": case_name,
                        "represented_users": det_rows[0]["represented_users"],
                        "policy": pol,
                        "mode": mode,
                        "detailed_completion_pct": mean([d["totals"]["completion_frac"] * 100.0 for d in det_rows]),
                        "cohort_completion_pct": mean([c["totals"]["completion_frac"] * 100.0 for c in coh_rows]),
                        "signed_bias_comp_pp": mean(comp_signed),
                        "mae_comp_pp": mean(comp_abs),
                        "max_comp_pp": max(comp_abs),
                        "mae_1s_pp": mean(f1_abs),
                        "max_1s_pp": max(f1_abs),
                        "mae_3600s_pp": mean(f36_abs),
                        "max_3600s_pp": max(f36_abs),
                        "mae_bytes_pct": mean(byte_rel),
                        "max_bytes_pct": max(byte_rel),
                        "mae_jain": mean(jain_abs),
                        "max_jain": max(jain_abs),
                    }
                )

    summary = {
        "pairs_evaluated": len(all_comp_abs),
        "max_task_start_diff": max_task_diff,
        "start_parity_scope": "total_scheduled_task_counts_only_not_individual_arrival_times",
        "overall_mae_comp_pp": mean(all_comp_abs),
        "overall_max_comp_pp": max(all_comp_abs),
        "overall_mae_1s_pp": mean(all_1s_abs),
        "overall_max_1s_pp": max(all_1s_abs),
        "overall_mae_3600s_pp": mean(all_3600_abs),
        "overall_max_3600s_pp": max(all_3600_abs),
        "overall_mae_bytes_pct": mean(all_byte_rel),
        "overall_max_bytes_pct": max(all_byte_rel),
        "overall_mae_jain": mean(all_jain_abs),
        "overall_max_jain": max(all_jain_abs),
        "max_group_mae_comp_pp": max(r["mae_comp_pp"] for r in table),
        "overlap_1024_max_comp_pp": max(r["max_comp_pp"] for r in table if r["case"] == "overlap_1024"),
    }
    return table, summary


def compute_shared_vs_independent(summaries: dict, cfg: dict) -> list[dict]:
    out = []
    for case_name, cdef in cfg["cases"].items():
        policies = cdef.get("policies", cfg["policies"])
        for pol in policies:
            sh = summaries[(case_name, pol, "shared_fifo", "cohort")]
            ind = summaries[(case_name, pol, "matched_independent", "cohort")]
            reg_deltas = []
            for rs, ri in zip(sh["regions"], ind["regions"], strict=False):
                reg_deltas.append(
                    {
                        "name": rs["name"],
                        "shared_completion_pct": rs["completion_frac_mean"] * 100.0,
                        "independent_completion_pct": ri["completion_frac_mean"] * 100.0,
                        "delta_shared_minus_ind_pp": (rs["completion_frac_mean"] - ri["completion_frac_mean"]) * 100.0,
                        "shared_1s_pct": rs["frac_1s_mean"] * 100.0,
                        "independent_1s_pct": ri["frac_1s_mean"] * 100.0,
                    }
                )
            out.append(
                {
                    "case": case_name,
                    "represented_users": sh["represented_users"],
                    "policy": pol,
                    "shared_completion_pct": sh["completion_frac_mean"] * 100.0,
                    "independent_completion_pct": ind["completion_frac_mean"] * 100.0,
                    "delta_completion_pp": (sh["completion_frac_mean"] - ind["completion_frac_mean"]) * 100.0,
                    "shared_3600s_pct": sh["frac_3600s_mean"] * 100.0,
                    "independent_3600s_pct": ind["frac_3600s_mean"] * 100.0,
                    "shared_jain": sh["jain_completion_mean"],
                    "independent_jain": ind["jain_completion_mean"],
                    "delta_jain": sh["jain_completion_mean"] - ind["jain_completion_mean"],
                    "shared_max_min_gap_pp": sh["max_min_completion_gap_pp_mean"],
                    "independent_max_min_gap_pp": ind["max_min_completion_gap_pp_mean"],
                    "shared_bytes_mean": sh["total_bytes_mean"],
                    "independent_bytes_mean": ind["total_bytes_mean"],
                    "regions": reg_deltas,
                }
            )
    return out


def _evaluate_checks(
    *,
    rows: list[dict[str, Any]],
    summaries: dict[tuple[str, str, str, str], dict[str, Any]],
    overlap_summary: dict[str, Any],
    perf: dict[str, Any],
    det_raw: bytes,
    det_match: bool,
    first_seed: int,
    max_q_len: int,
    max_p_seg: int,
    max_users: int,
    two_b_cases: list[str],
    two_b_ok: bool,
) -> dict[str, dict[str, Any]]:
    asym_sh = summaries[("scale_2b_asymmetric_burst", "direct", "shared_fifo", "cohort")]
    asym_ind = summaries[("scale_2b_asymmetric_burst", "direct", "matched_independent", "cohort")]
    station_interference_pp = (
        asym_sh["regions"][1]["completion_frac_mean"] - asym_ind["regions"][1]["completion_frac_mean"]
    ) * 100.0

    stag_sh = summaries[("scale_2b_staggered", "direct", "shared_fifo", "cohort")]
    stag_ind = summaries[("scale_2b_staggered", "direct", "matched_independent", "cohort")]
    staggered_gain_pp = (stag_sh["completion_frac_mean"] - stag_ind["completion_frac_mean"]) * 100.0

    bal_dir = summaries[("scale_2b_balanced", "direct", "shared_fifo", "cohort")]
    bal_near = summaries[("scale_2b_balanced", "near", "shared_fifo", "cohort")]
    near_1s_gain_pp = (bal_near["frac_1s_mean"] - bal_dir["frac_1s_mean"]) * 100.0
    near_comp_gain_pp = (bal_near["completion_frac_mean"] - bal_dir["completion_frac_mean"]) * 100.0
    near_byte_reduction_pct = (1.0 - bal_near["total_bytes_mean"] / bal_dir["total_bytes_mean"]) * 100.0
    dir_bpc = bal_dir["total_bytes_mean"] / max(1.0, bal_dir["tasks_started"] * bal_dir["completion_frac_mean"])
    near_bpc = bal_near["total_bytes_mean"] / max(1.0, bal_near["tasks_started"] * bal_near["completion_frac_mean"])
    near_bpc_reduction_pct = (1.0 - near_bpc / dir_bpc) * 100.0

    mixed_sh = summaries[("scale_2b_mixed_policy", "mixed", "shared_fifo", "cohort")]
    mixed_station_1s_pct = mixed_sh["regions"][1]["frac_1s_mean"] * 100.0

    return {
        "all_conservation_passed": {"pass": all(r["conservation"]["all_ok"] for r in rows), "runs_verified": len(rows)},
        "determinism_verified": {"pass": det_match, "seed_checked": first_seed, "sha256": sha256_bytes(det_raw)},
        "memory_bounded_2b": {
            "pass": perf["rss_bytes"] < MAX_RSS_BYTES
            and max_q_len < MAX_EVENT_QUEUE_LEN
            and max_p_seg < MAX_PENDING_SEGMENTS,
            "rss_bytes": perf["rss_bytes"],
            "max_event_queue_len": max_q_len,
            "max_pending_segments": max_p_seg,
        },
        "two_billion_scale_verified": {
            "pass": two_b_ok and max_users == MAX_REPRESENTED_USERS,
            "max_represented_users": max_users,
            "two_billion_cases": two_b_cases,
        },
        "overlap_fidelity_verified": {
            "pass": (
                overlap_summary["max_task_start_diff"] == OVERLAP_MAX_TASK_START_DIFF
                and overlap_summary["overall_mae_comp_pp"] < OVERLAP_MAX_OVERALL_MAE_COMP_PP
                and overlap_summary["max_group_mae_comp_pp"] < OVERLAP_MAX_GROUP_MAE_COMP_PP
                and overlap_summary["overlap_1024_max_comp_pp"] < OVERLAP_MAX_1024_COMP_PP
            ),
            "overall_mae_comp_pp": overlap_summary["overall_mae_comp_pp"],
            "max_group_mae_comp_pp": overlap_summary["max_group_mae_comp_pp"],
            "overlap_1024_max_comp_pp": overlap_summary["overlap_1024_max_comp_pp"],
            "overall_mae_bytes_pct": overlap_summary["overall_mae_bytes_pct"],
        },
        "shared_vs_independent_effects_verified": {
            "pass": (
                station_interference_pp < STATION_INTERFERENCE_MAX_PP
                and staggered_gain_pp > STAGGERED_GAIN_MIN_PP
                and near_1s_gain_pp > NEAR_1S_GAIN_MIN_PP
                and near_comp_gain_pp > NEAR_COMP_GAIN_MIN_PP
                and near_byte_reduction_pct > NEAR_BYTE_REDUCTION_MIN_PCT
                and near_bpc_reduction_pct > NEAR_BPC_REDUCTION_MIN_PCT
                and mixed_station_1s_pct >= MIXED_STATION_1S_MIN_PCT
            ),
            "asymmetric_station_interference_pp": station_interference_pp,
            "staggered_multiplexing_gain_pp": staggered_gain_pp,
            "balanced_2b_near_1s_gain_pp": near_1s_gain_pp,
            "balanced_2b_near_comp_gain_pp": near_comp_gain_pp,
            "balanced_2b_near_byte_reduction_pct": near_byte_reduction_pct,
            "balanced_2b_near_bytes_per_completed_reduction_pct": near_bpc_reduction_pct,
            "mixed_policy_station_1s_pct": mixed_station_1s_pct,
        },
    }


def _build_manifest(
    *,
    args: argparse.Namespace,
    cfg: dict[str, Any],
    build_cmd: list[str] | None,
    run_command: list[str],
    rows: list[dict[str, Any]],
    perf: dict[str, Any],
    det_perf: dict[str, Any],
    det_raw: bytes,
    det_match: bool,
    max_q_len: int,
    max_p_seg: int,
    max_users: int,
    overlap_table: list[dict[str, Any]],
    overlap_summary: dict[str, Any],
    svi_table: list[dict[str, Any]],
    summaries: dict[tuple[str, str, str, str], dict[str, Any]],
    checks: dict[str, dict[str, Any]],
    checks_passed: int,
    all_passed: bool,
) -> dict[str, Any]:
    cpu = cmd_output("sysctl", "-n", "machdep.cpu.brand_string") if sys.platform == "darwin" else platform.machine()
    used_seeds = sorted({r["seed"] for r in rows})
    return {
        "command": sanitize_command([sys.executable, "lab/trunk.py", *sys.argv[1:]], REPO_ROOT),
        "environment": {
            "platform": platform.platform(),
            "cpu": cpu,
            "python": platform.python_version(),
            "rust": cmd_output("rustc", "-V"),
            "git_dirty": source_dirty(),
        },
        "inputs": {rel: sha256_file(REPO_ROOT / rel) for rel in INPUT_FILES},
        "binary": {
            "build_command": build_cmd,
            "path": str(BIN_PATH.relative_to(REPO_ROOT)),
            "sha256": sha256_file(BIN_PATH),
        },
        "utc": time.strftime("%FT%TZ", time.gmtime()),
        "units": "SI s, us, bytes, bit/s, J, pp unless suffixed; RSS bytes",
        "seeds": used_seeds,
        "config": cfg,
        "execution": {
            "command": run_command,
            "total_runs": len(rows),
            "wall_s": perf["wall_s"],
            "cpu_s": perf["cpu_s"],
            "rss_bytes": perf["rss_bytes"],
            "raw_sha256": perf["raw_sha256"],
            "determinism_check_wall_s": det_perf["wall_s"],
            "determinism_check_sha256": sha256_bytes(det_raw),
            "determinism_match": det_match,
            "max_event_queue_len": max_q_len,
            "max_pending_segments": max_p_seg,
        },
        "summary": {
            "all_passed": all_passed,
            "checks_passed": checks_passed,
            "checks_total": len(checks),
            "total_runs": len(rows),
            "max_represented_users": max_users,
            "overlap_overall_mae_comp_pp": overlap_summary["overall_mae_comp_pp"],
            "overlap_1024_max_comp_pp": overlap_summary["overlap_1024_max_comp_pp"],
        },
        "checks": checks,
        "overlap_summary": overlap_summary,
        "overlap_errors": overlap_table,
        "shared_vs_independent": svi_table,
        "case_summaries": list(summaries.values()),
    }


def verify_expected_grid(rows: list[dict[str, Any]], cfg: dict[str, Any], seed_limit: int | None) -> None:
    """Verify the complete (case, seed, policy, mode, engine) grid and independent expected task counts."""
    seeds = cfg["seeds"][:seed_limit] if seed_limit is not None else cfg["seeds"]
    expected: dict[tuple[str, int, str, str, str], tuple[int, int]] = {}
    for case_name, cdef in cfg["cases"].items():
        policies = cdef.get("policies", cfg["policies"])
        modes = cdef.get("modes", cfg["modes"])
        engines = ["detailed", "cohort"] if cdef.get("overlap_detailed", False) else ["cohort"]
        tasks_per_user = int(cdef.get("tasks_per_user", cfg.get("tasks_per_user", 1)))
        regions = cdef["regions"]
        expected_users = sum(int(r["users"]) for r in regions)
        expected_tasks = sum(
            math.floor(int(r["users"]) * tasks_per_user * float(r.get("demand_mult", 1.0)) + 0.5) for r in regions
        )
        for seed in seeds:
            for policy in policies:
                for mode in modes:
                    for engine in engines:
                        expected[(case_name, int(seed), policy, mode, engine)] = (expected_users, expected_tasks)

    seen: set[tuple[str, int, str, str, str]] = set()
    for rec in rows:
        key = (rec["case"], int(rec["seed"]), rec["policy"], rec["mode"], rec["engine"])
        require(key in expected, f"unexpected trunk row: {key}")
        require(key not in seen, f"duplicate trunk row: {key}")
        seen.add(key)
        exp_users, exp_tasks = expected[key]
        require(
            rec["represented_users"] == exp_users,
            f"trunk represented_users mismatch for {key}: got {rec['represented_users']}, expected {exp_users}",
        )
        require(
            rec["totals"]["tasks_started"] == exp_tasks,
            f"trunk tasks_started mismatch for {key}: got {rec['totals']['tasks_started']}, expected {exp_tasks}",
        )

    missing = set(expected.keys()) - seen
    if missing:
        require(False, f"missing {len(missing)} trunk rows, including {min(missing)}")


def main() -> None:
    ap = argparse.ArgumentParser(description="Run Nearnet shared-link trunk contention suite.")
    ap.add_argument("--no-write", action="store_true", help="Do not write results/trunk.json")
    ap.add_argument("--out", type=Path, default=DEFAULT_OUT, help="Output JSON manifest path")
    ap.add_argument("--skip-build", action="store_true", help="Skip cargo release build")
    ap.add_argument("--seeds", type=int, default=None, help="Optional limit on seeds")
    args = ap.parse_args()

    cfg = json.loads(SCENARIO_PATH.read_text())
    build_cmd = None if args.skip_build else build_release()
    if not BIN_PATH.exists():
        raise RuntimeError(f"missing release binary {BIN_PATH}; omit --skip-build")

    run_command = [str(BIN_PATH.relative_to(REPO_ROOT)), str(SCENARIO_PATH.relative_to(REPO_ROOT))]
    if args.seeds is not None:
        run_command += ["--seeds", str(args.seeds)]

    raw, perf = run_trunk(run_command)
    lines = [line for line in raw.splitlines() if line.strip()]
    rows = [json.loads(line) for line in lines]
    require(len(rows) > 0, "trunk produced no records")

    for rec in rows:
        verify_record_conservation(rec)
    verify_expected_grid(rows, cfg, args.seeds)

    # Determinism verification: re-run first seed across all cases and verify byte-exact SHA-256.
    first_seed = cfg["seeds"][0]
    det_cmd = [str(BIN_PATH.relative_to(REPO_ROOT)), str(SCENARIO_PATH.relative_to(REPO_ROOT)), "--seeds", "1"]
    det_raw, det_perf = run_trunk(det_cmd)
    primary_seed0_raw = (
        b"\n".join(line for line, rec in zip(lines, rows, strict=False) if rec["seed"] == first_seed) + b"\n"
    )
    det_match = sha256_bytes(det_raw) == sha256_bytes(primary_seed0_raw)

    by_key: dict[tuple[str, str, str, str], list[dict[str, Any]]] = {}
    for rec in rows:
        k = (rec["case"], rec["policy"], rec["mode"], rec["engine"])
        by_key.setdefault(k, []).append(rec)

    summaries = {k: summarize_group(v) for k, v in by_key.items()}
    overlap_table, overlap_summary = compute_overlap_errors(by_key, cfg)
    svi_table = compute_shared_vs_independent(summaries, cfg)

    max_q_len = max(r["memory_bounds"]["max_event_queue_len"] for r in rows)
    max_p_seg = max(r["memory_bounds"]["max_pending_segments"] for r in rows)
    max_users = max(r["represented_users"] for r in rows)
    two_b_cases = [c for c in cfg["cases"] if c.startswith("scale_2b_")]
    two_b_ok = bool(two_b_cases) and all(
        summaries[(c, pol, mode, "cohort")]["represented_users"] == MAX_REPRESENTED_USERS
        for c in two_b_cases
        for pol in cfg["cases"][c].get("policies", cfg["policies"])
        for mode in cfg["cases"][c].get("modes", cfg["modes"])
    )

    checks = _evaluate_checks(
        rows=rows,
        summaries=summaries,
        overlap_summary=overlap_summary,
        perf=perf,
        det_raw=det_raw,
        det_match=det_match,
        first_seed=first_seed,
        max_q_len=max_q_len,
        max_p_seg=max_p_seg,
        max_users=max_users,
        two_b_cases=two_b_cases,
        two_b_ok=two_b_ok,
    )

    checks_passed = sum(1 for c in checks.values() if c["pass"])
    all_passed = checks_passed == len(checks)

    manifest = _build_manifest(
        args=args,
        cfg=cfg,
        build_cmd=build_cmd,
        run_command=run_command,
        rows=rows,
        perf=perf,
        det_perf=det_perf,
        det_raw=det_raw,
        det_match=det_match,
        max_q_len=max_q_len,
        max_p_seg=max_p_seg,
        max_users=max_users,
        overlap_table=overlap_table,
        overlap_summary=overlap_summary,
        svi_table=svi_table,
        summaries=summaries,
        checks=checks,
        checks_passed=checks_passed,
        all_passed=all_passed,
    )

    manifest = sanitize_metadata(manifest, REPO_ROOT)
    if not args.no_write:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps(manifest, indent=2) + "\n")

    print(
        json.dumps(
            {
                "wrote": None if args.no_write else display_path(args.out, REPO_ROOT),
                "summary": manifest["summary"],
                "execution": manifest["execution"],
                "checks": checks,
            },
            indent=2,
        )
    )
    if not all_passed:
        sys.exit(1)


if __name__ == "__main__":
    main()
