"""Deterministic publication-quality PDF figure generators (179.3 mm full-width)."""

from __future__ import annotations

from pathlib import Path
from typing import Any

import matplotlib.pyplot as plt
import numpy as np
from matplotlib.patches import Patch

from . import constants as _constants  # noqa: F401 - ensures deterministic env/rcParams before pyplot
from .constants import CASE_LABELS, CASE_ORDER, COLORS, GROUP_ORDER, POLICY_LABELS

FIG_WIDTH_IN = 7.06  # 179.3 mm: 8.5 in letter width minus 2 x 0.72 in margins


def save_pdf(fig: plt.Figure, path: Path, title: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fig.savefig(
        path,
        format="pdf",
        metadata={"CreationDate": None, "Creator": "nearnet/lab/analyze.py", "Producer": "matplotlib", "Title": title},
    )
    plt.close(fig)


def _plot_primary_cdf(summary: dict[str, Any], gen_dir: Path) -> Path:
    grid = np.asarray(summary["cdf_grid_s"], dtype=np.float64)
    fig, axes = plt.subplots(1, 2, figsize=(FIG_WIDTH_IN, 2.55), sharey=True)
    panels = [("nominal", "(a) Nominal (360 s light time)"), ("outage", "(b) Outage (8 h blackout)")]
    styles = [
        ("local", "-", 1.3, 0.9),
        ("near", "-", 1.9, 1.0),
        ("popular", "--", 1.5, 0.95),
        ("cache", "-.", 1.4, 0.95),
        ("predict", ":", 1.3, 0.85),
        ("direct", "-", 1.2, 0.85),
        ("durable", "--", 1.1, 0.8),
    ]
    for ax, (case, title) in zip(axes, panels, strict=False):
        for mode, ls, lw, alpha in styles:
            y = np.asarray(summary["cdf_curves"][case][mode]) * 100.0
            ax.step(
                grid,
                y,
                where="post",
                label=POLICY_LABELS[mode],
                color=COLORS[mode],
                linestyle=ls,
                linewidth=lw,
                alpha=alpha,
            )
        ob = summary["oracle"]["by_case"][case]["static_raw_total_1s_frac"] * 100.0
        ax.hlines(
            ob,
            0.02,
            1.0,
            colors=COLORS["oracle"],
            linestyles=":",
            linewidth=1.2,
            label="Storage oracle ($\\leq 1$ s)" if case == "nominal" else None,
        )
        for lm, lbl in [(1.0, "1 s"), (60.0, "60 s"), (3600.0, "1 h"), (86400.0, "1 d")]:
            ax.axvline(lm, color="#888888", linestyle="--", linewidth=0.55, alpha=0.65)
            ax.text(lm, 101.5, lbl, ha="center", va="bottom", fontsize=6.2, color="#555555")
        ax.set_xscale("log")
        ax.set_xlim(0.02, 110000)
        ax.set_ylim(0, 107)
        ax.set_xlabel("Completion latency from start (s, log scale)")
        ax.set_title(title, pad=4)
        ax.grid(True, which="major", axis="y")
        ax.spines["top"].set_visible(False)
        ax.spines["right"].set_visible(False)
    axes[0].set_ylabel("Completed tasks (% of all starts)")
    handles, labels = axes[0].get_legend_handles_labels()
    fig.legend(
        handles,
        labels,
        loc="upper center",
        ncol=4,
        frameon=False,
        bbox_to_anchor=(0.5, 1.02),
        columnspacing=0.9,
        handlelength=1.8,
    )
    fig.tight_layout(rect=(0.0, 0.0, 1.0, 0.86))
    p = gen_dir / "fig_primary_cdf.pdf"
    save_pdf(fig, p, "Primary empirical CDF over all scheduled starts")
    return p


def _plot_scenarios_tradeoff(summary: dict[str, Any], gen_dir: Path) -> Path:
    fig, axes = plt.subplots(1, 2, figsize=(FIG_WIDTH_IN, 3.45), sharey=True)
    y_pos = np.arange(len(CASE_ORDER))
    labels_y = [CASE_LABELS[c] for c in CASE_ORDER]
    cp = summary["case_policy"]
    ob_all = summary["oracle"]["by_case"]

    ax = axes[0]
    for mode, marker, off, sz in [
        ("direct", "o", -0.22, 18),
        ("cache", "s", -0.07, 18),
        ("popular", "^", 0.08, 20),
        ("near", "D", 0.22, 22),
    ]:
        vals = [cp[c][mode]["c1"] * 100.0 for c in CASE_ORDER]
        ax.scatter(vals, y_pos + off, s=sz, marker=marker, color=COLORS[mode], label=POLICY_LABELS[mode], zorder=3)
    oracle_1s = [ob_all[c]["static_raw_total_1s_frac"] * 100.0 for c in CASE_ORDER]
    ax.scatter(
        oracle_1s, y_pos, s=26, marker="|", linewidths=1.5, color=COLORS["oracle"], label="Static oracle", zorder=4
    )
    for i, c in enumerate(CASE_ORDER):
        ax.plot([cp[c]["direct"]["c1"] * 100.0, cp[c]["near"]["c1"] * 100.0], [i, i], color="#CCCCCC", lw=0.8, zorder=1)
    ax.set_yticks(y_pos)
    ax.set_yticklabels(labels_y)
    ax.invert_yaxis()
    ax.set_xlim(0, 68)
    ax.set_xlabel("Completed $\\leq 1$ s (% of all starts)")
    ax.set_title("(a) Sub-second local availability", pad=4)
    ax.grid(True, axis="x")
    ax.spines["top"].set_visible(False)
    ax.spines["right"].set_visible(False)

    ax = axes[1]
    for mode, marker, off, sz in [
        ("direct", "o", -0.22, 18),
        ("cache", "s", -0.07, 18),
        ("popular", "^", 0.08, 20),
        ("near", "D", 0.22, 22),
    ]:
        vals = [cp[c][mode]["c3600"] * 100.0 for c in CASE_ORDER]
        ax.scatter(vals, y_pos + off, s=sz, marker=marker, color=COLORS[mode], zorder=3)
    for idx_c, c in enumerate(CASE_ORDER):
        if cp[c]["near"]["c3600"] < cp[c]["direct"]["c3600"] - 0.01:
            ax.axhspan(idx_c - 0.42, idx_c + 0.42, color="#FCE4E4", alpha=0.65, zorder=0)
    short_near_c3600 = cp["short"]["near"]["c3600"] * 100.0
    asym_near_c3600 = cp["asymmetric"]["near"]["c3600"] * 100.0
    if cp["short"]["near"]["c3600"] < cp["short"]["direct"]["c3600"] - 0.01:
        ax.annotate(
            "Energy cap\nexhausted",
            xy=(short_near_c3600, CASE_ORDER.index("short")),
            xytext=(min(short_near_c3600 + 13.4, 70.0), CASE_ORDER.index("short") + 0.05),
            fontsize=6.6,
            color="#990000",
            ha="left",
            va="center",
            arrowprops={"arrowstyle": "->", "color": "#990000", "lw": 0.7},
        )
    if cp["asymmetric"]["near"]["c3600"] < cp["asymmetric"]["direct"]["c3600"] - 0.01:
        ax.annotate(
            "Queueing\nloss",
            xy=(asym_near_c3600, CASE_ORDER.index("asymmetric")),
            xytext=(max(asym_near_c3600 - 39.0, 20.0), CASE_ORDER.index("asymmetric") - 0.95),
            fontsize=6.6,
            color="#990000",
            arrowprops={"arrowstyle": "->", "color": "#990000", "lw": 0.7},
        )
    ax.set_xlim(0, 105)
    ax.set_xlabel("Completed $\\leq 3600$ s (% of all starts)")
    ax.set_title("(b) 1-hour completion (shaded: losses)", pad=4)
    ax.grid(True, axis="x")
    ax.spines["top"].set_visible(False)
    ax.spines["right"].set_visible(False)

    handles, labels = axes[0].get_legend_handles_labels()
    fig.legend(
        handles,
        labels,
        loc="upper center",
        ncol=5,
        frameon=False,
        bbox_to_anchor=(0.5, 1.01),
        columnspacing=0.9,
        handletextpad=0.3,
    )
    fig.tight_layout(rect=(0.0, 0.0, 1.0, 0.92))
    p = gen_dir / "fig_scenarios_tradeoff.pdf"
    save_pdf(fig, p, "Completion across all 13 scenarios")
    return p


def _plot_task_groups_ablations(summary: dict[str, Any], gen_dir: Path) -> Path:
    fig, axes = plt.subplots(1, 2, figsize=(FIG_WIDTH_IN, 2.75), gridspec_kw={"width_ratios": [1.05, 1.15]})

    ax = axes[0]
    tg = summary["task_groups"]["outage"]
    gx = np.arange(len(GROUP_ORDER))
    bw = 0.25
    for idx_m, (mode, col) in enumerate(
        [("direct", COLORS["direct"]), ("popular", COLORS["popular"]), ("near", COLORS["near"])]
    ):
        v1 = [tg[mode][g]["c1"] * 100.0 for g in GROUP_ORDER]
        v36 = [tg[mode][g]["c3600"] * 100.0 for g in GROUP_ORDER]
        v86 = [tg[mode][g]["c86400"] * 100.0 for g in GROUP_ORDER]
        off = (idx_m - 1) * bw
        ax.bar(gx + off, v1, width=bw * 0.9, color=col, edgecolor="none", label=POLICY_LABELS[mode])
        ax.bar(
            gx + off, np.array(v36) - np.array(v1), bottom=v1, width=bw * 0.9, color=col, alpha=0.38, edgecolor="none"
        )
        ax.bar(
            gx + off,
            np.array(v86) - np.array(v36),
            bottom=v36,
            width=bw * 0.9,
            color=col,
            alpha=0.18,
            edgecolor=col,
            hatch="///",
            linewidth=0.4,
        )
    ax.set_xticks(gx)
    ax.set_xticklabels(
        ["Read", "Search", "Private", "Write", "Async", "Service"], fontsize=6.4, rotation=20, ha="right"
    )
    ax.set_ylim(0, 130)
    ax.set_ylabel("Completion (% within class)")
    ax.set_title("(a) Outage by task class", fontsize=7.8, pad=4)
    policy_legend = ax.legend(
        loc="upper left", frameon=False, ncol=3, fontsize=6.4, columnspacing=0.6, handlelength=1.1
    )
    ax.legend(
        handles=[
            Patch(facecolor="#7F7F7F", edgecolor="none", label="solid: $\\leq 1$ s"),
            Patch(facecolor="#7F7F7F", alpha=0.38, edgecolor="none", label="faded: $\\leq 1$ h"),
            Patch(facecolor="#7F7F7F", alpha=0.18, edgecolor="#7F7F7F", hatch="///", label="hatched: $\\leq 1$ d"),
        ],
        loc="upper left",
        bbox_to_anchor=(0.0, 0.89),
        frameon=False,
        ncol=3,
        fontsize=5.7,
        columnspacing=0.6,
        handlelength=1.0,
    )
    ax.add_artist(policy_legend)
    ax.grid(True, axis="y")
    ax.spines["top"].set_visible(False)
    ax.spines["right"].set_visible(False)

    ax = axes[1]
    abl_items = [
        ("nominal", "no_index", "Nominal: $-$ index"),
        ("nominal", "no_refresh", "Nominal: $-$ refresh"),
        ("nominal", "no_adapt", "Nominal: $-$ adapt"),
        ("shift", "no_adapt", "Shift: $-$ adapt"),
        ("nominal", "no_delta", "Nominal: $-$ delta"),
        ("short", "no_dedup", "Short ($\\leq 1$h): $-$ dedup"),
        ("short", "no_refresh", "Short ($\\leq 1$h): $-$ refresh"),
        ("asymmetric", "no_adapt", "Asym. ($\\leq 1$h): $-$ adapt"),
    ]
    ay = np.arange(len(abl_items))
    for i, (case, abl, lbl) in enumerate(abl_items):
        ci_key = "c3600_pp" if "1$h" in lbl else "c1_pp"
        ci = summary["pairwise_ci"][case][f"near_vs_{abl}"][ci_key]
        col = COLORS["near"] if ci["mean"] >= 0 else "#C0392B"
        ax.errorbar(
            ci["mean"],
            i,
            xerr=ci["half_width"],
            fmt="o",
            markersize=4.0,
            color=col,
            ecolor=col,
            elinewidth=1.1,
            capsize=2.2,
        )
    ax.axvline(0.0, color="#444444", linestyle="--", linewidth=0.7)
    ax.set_yticks(ay)
    ax.set_yticklabels([x[2] for x in abl_items], fontsize=6.8)
    ax.invert_yaxis()
    ax.set_xlabel("Nearnet $-$ ablation (pp, 95% paired CI)")
    ax.set_title("(b) Ablation impact (+ = helps)", fontsize=7.8, pad=4)
    ax.grid(True, axis="x")
    ax.spines["top"].set_visible(False)
    ax.spines["right"].set_visible(False)

    fig.tight_layout()
    p = gen_dir / "fig_task_groups_ablations.pdf"
    save_pdf(fig, p, "Task class breakdown and ablation paired intervals")
    return p


def _plot_resources_breakeven(summary: dict[str, Any], gen_dir: Path) -> Path:
    cp = summary["case_policy"]
    fig, axes = plt.subplots(1, 2, figsize=(FIG_WIDTH_IN, 2.65), gridspec_kw={"width_ratios": [1.15, 1.0]})

    ax = axes[0]
    pols = ["direct", "cache", "predict", "popular", "near", "no_delta", "no_adapt"]
    px = np.arange(len(pols))
    dem = np.array([cp["nominal"][m]["demand_bytes_mean"] / 1e6 for m in pols])
    bg_used = np.array([cp["nominal"][m]["used_background_bytes_mean"] / 1e6 for m in pols])
    bg_wasted = np.array([cp["nominal"][m]["wasted_background_bytes_mean"] / 1e6 for m in pols])
    ax.bar(px, dem, width=0.58, color="#4C78A8", label="Demand fetch")
    ax.bar(px, bg_used, bottom=dem, width=0.58, color="#009E73", label="Used background")
    ax.bar(px, bg_wasted, bottom=dem + bg_used, width=0.58, color="#E45756", alpha=0.85, label="Wasted background")
    ax.axhline(
        cp["nominal"]["direct"]["bytes_mean"] / 1e6,
        color="#333333",
        linestyle="--",
        linewidth=0.8,
        label="Direct total",
    )
    for i in range(len(pols)):
        tot = dem[i] + bg_used[i] + bg_wasted[i]
        ax.text(
            i,
            tot + 2.0,
            f"{tot:.1f}",
            ha="center",
            va="bottom",
            fontsize=6.2,
            color="#1a1a1a",
            bbox={"facecolor": "white", "edgecolor": "none", "pad": 0.8},
        )
    ax.set_xticks(px)
    ax.set_xticklabels([POLICY_LABELS[m].replace(" (ref.)", "") for m in pols], rotation=28, ha="right", fontsize=6.8)
    ax.set_ylim(0, 188)
    ax.set_ylabel("Mean link volume per cell (MB)")
    ax.set_title("(a) Nominal bytes & wasted background", fontsize=7.8, pad=4)
    ax.legend(loc="upper right", frameon=False, fontsize=6.3)
    ax.grid(True, axis="y")
    ax.spines["top"].set_visible(False)
    ax.spines["right"].set_visible(False)

    ax = axes[1]
    q_cases = ["nominal", "asymmetric", "short", "outage", "relay", "tight"]
    qx = np.arange(len(q_cases))
    q_bw = 0.25
    for idx_m, mode in enumerate(["direct", "popular", "near"]):
        qmax = [cp[c][mode]["queue_peak_max"] / 1e6 for c in q_cases]
        ax.bar(qx + (idx_m - 1) * q_bw, qmax, width=q_bw * 0.9, color=COLORS[mode], label=POLICY_LABELS[mode])
    queue_cap_mb = summary["meta"]["config_defaults"]["queue_bytes"] / 1e6
    ax.axhline(queue_cap_mb, color="#B22222", linestyle="--", linewidth=0.9, label=f"Queue cap ({queue_cap_mb:.2f} MB)")
    ax.set_xticks(qx)
    ax.set_xticklabels([CASE_LABELS[c].split(" ")[0] for c in q_cases], rotation=28, ha="right", fontsize=6.8)
    ax.set_ylim(0, 11.4)
    ax.set_ylabel("Max queue peak (MB)")
    ax.set_title("(b) Link queue growth vs buffer cap", fontsize=7.8, pad=4)
    ax.legend(loc="upper left", frameon=False, fontsize=6.2, ncol=2)
    ax.grid(True, axis="y")
    ax.spines["top"].set_visible(False)
    ax.spines["right"].set_visible(False)

    fig.tight_layout()
    p = gen_dir / "fig_resources_breakeven.pdf"
    save_pdf(fig, p, "Link bytes, wasted background, and queue growth")
    return p


def empirical_cdf_xy(samples: Any) -> tuple[np.ndarray, np.ndarray]:
    """Return sorted empirical CDF (x, y_pct) using ranks 1..n / n * 100, guarding empty inputs."""
    xs = np.sort(np.asarray(samples, dtype=np.float64))
    n = xs.size
    if n == 0:
        return np.empty(0, dtype=np.float64), np.empty(0, dtype=np.float64)
    ys = np.arange(1, n + 1, dtype=np.float64) / float(n) * 100.0
    return xs, ys


def _plot_validation_pilot(summary: dict[str, Any], gen_dir: Path) -> Path:
    fig, axes = plt.subplots(1, 3, figsize=(FIG_WIDTH_IN, 2.45), gridspec_kw={"width_ratios": [1.05, 1.0, 1.05]})

    ax = axes[0]
    pf_x, pf_y = empirical_cdf_xy(summary["packet_vs_flow"]["abs_c3600_samples"])
    ag_c1_x, ag_c1_y = empirical_cdf_xy([abs(r["c1_pp"]) for r in summary["aggregate_vs_flow"]["all_region_rows"]])
    ag_c36_x, ag_c36_y = empirical_cdf_xy([abs(r["c3600_pp"]) for r in summary["aggregate_vs_flow"]["all_region_rows"]])
    if pf_x.size > 0:
        ax.step(pf_x, pf_y, where="post", color=COLORS["near"], label="Packet vs flow ($\\leq 1$h)")
    if ag_c1_x.size > 0:
        ax.step(ag_c1_x, ag_c1_y, where="post", color="#D55E00", linestyle="--", label="Agg. 2-seed ($\\leq 1$s)")
    if ag_c36_x.size > 0:
        ax.step(ag_c36_x, ag_c36_y, where="post", color="#009E73", linestyle="-.", label="Agg. 2-seed ($\\leq 1$h)")
    ax.axvline(5.0, color="#B22222", linestyle=":", linewidth=1.0, label="5 pp flag")
    ax.set_xlim(0, 6.2)
    ax.set_ylim(0, 103)
    ax.set_xlabel("Abs. error (pp)")
    ax.set_ylabel("Empirical CDF (%)")
    ax.set_title("(a) Fidelity & 2-seed error", fontsize=7.6, pad=4)
    ax.legend(loc="lower right", frameon=True, facecolor="white", framealpha=0.88, edgecolor="none", fontsize=5.6)
    ax.grid(True)
    ax.spines["top"].set_visible(False)
    ax.spines["right"].set_visible(False)

    ax = axes[1]
    f_cases = ["nominal", "shift", "outage", "asymmetric", "tight", "short", "external"]
    fy = np.arange(len(f_cases))
    for i, c in enumerate(f_cases):
        ci = summary["fairness_region"]["by_case"][c]["near"]["diff_c1_pp"]
        ax.errorbar(
            ci["mean"],
            i,
            xerr=ci["half_width"],
            fmt="D",
            markersize=3.4,
            color=COLORS["near"],
            ecolor=COLORS["near"],
            elinewidth=1.0,
            capsize=2.0,
        )
    ax.axvline(0.0, color="#444444", linestyle="--", linewidth=0.7)
    ax.set_yticks(fy)
    fairness_labels = {
        "nominal": "Nominal",
        "shift": "Shift",
        "outage": "Outage",
        "asymmetric": "Asym.",
        "tight": "Tight",
        "short": "Short",
        "external": "External",
    }
    ax.set_yticklabels([fairness_labels[c] for c in f_cases], fontsize=6.6)
    ax.invert_yaxis()
    ax.set_xlim(-6.2, 6.2)
    ax.set_xlabel("Mars $-$ Station $\\leq 1$s (pp)")
    ax.set_title("(b) Regional fairness (Nearnet)", fontsize=7.6, pad=4)
    ax.grid(True, axis="x")
    ax.spines["top"].set_visible(False)
    ax.spines["right"].set_visible(False)

    ax = axes[2]
    bp = summary["browser_pilot"]["scaled"]
    p_labels = ["3-RTT", "Chunked", "Actual", "Reconn.", "Cache"]
    p_vals = [
        bp["causal_model_3rtt_s"] * 1000.0,
        bp["serialized_model_9chunk_s"] * 1000.0,
        bp["actual_cold_s"] * 1000.0,
        bp["reconnect_s"] * 1000.0,
        bp["cache_hit_s"] * 1000.0,
    ]
    p_cols = ["#7F7F7F", "#56B4E9", "#0072B2", "#E69F00", "#009E73"]
    bx = np.arange(len(p_labels))
    ax.bar(bx, p_vals, width=0.60, color=p_cols)
    ax.axhline(
        (bp["causal_model_3rtt_s"] + bp["tolerance_band_s"]) * 1000.0,
        color="#B22222",
        linestyle=":",
        linewidth=0.9,
        label="Tol. (+250 ms)",
    )
    for i, v in enumerate(p_vals):
        ax.text(
            i,
            v + 12,
            f"{v:.0f}",
            ha="center",
            va="bottom",
            fontsize=6.0,
            bbox={"facecolor": "white", "edgecolor": "none", "pad": 0.4, "alpha": 0.9},
        )
    ax.set_xticks(bx)
    ax.set_xticklabels(p_labels, fontsize=6.0, rotation=24, ha="right")
    ax.set_ylim(0, 610)
    ax.set_ylabel("Elapsed time (ms)")
    ax.set_title("(c) Browser pilot (40 ms link)", fontsize=7.6, pad=4)
    ax.legend(loc="upper right", frameon=False, fontsize=5.8)
    ax.grid(True, axis="y")
    ax.spines["top"].set_visible(False)
    ax.spines["right"].set_visible(False)

    fig.tight_layout()
    p = gen_dir / "fig_validation_pilot.pdf"
    save_pdf(fig, p, "Fidelity approximation error, regional fairness, and browser pilot validation")
    return p


def render_figures(summary: dict[str, Any], gen_dir: Path) -> list[Path]:
    """Generate publication-quality full-width (179.3mm = 7.06 in) deterministic PDFs."""
    gen_dir.mkdir(parents=True, exist_ok=True)
    return [
        _plot_primary_cdf(summary, gen_dir),
        _plot_scenarios_tradeoff(summary, gen_dir),
        _plot_task_groups_ablations(summary, gen_dir),
        _plot_resources_breakeven(summary, gen_dir),
        _plot_validation_pilot(summary, gen_dir),
    ]
