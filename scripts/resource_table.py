"""Refresh recorded resource table and physical-probe doc lines from recorded manifests."""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]

START = "<!-- BEGIN recorded resources -->"
END = "<!-- END recorded resources -->"
PHYS_START = "<!-- BEGIN physical probe -->"
PHYS_END = "<!-- END physical probe -->"
OVERLAP_START = "<!-- BEGIN trunk overlap -->"
OVERLAP_END = "<!-- END trunk overlap -->"
SCALE_2B_START = "<!-- BEGIN trunk scale_2b -->"
SCALE_2B_END = "<!-- END trunk scale_2b -->"
PROV_START = "<!-- BEGIN active provenance -->"
PROV_END = "<!-- END active provenance -->"


def _classify_probe(data: dict[str, Any]) -> str:
    lab_dir = str(ROOT / "lab")
    if lab_dir not in sys.path:
        sys.path.insert(0, lab_dir)
    from evidence import classify_probe

    return classify_probe(data)


def load(root: Path, name: str) -> dict[str, Any]:
    return json.loads((root / "results" / f"{name}.json").read_text(encoding="utf-8"))


def describe_host(manifest: dict[str, Any]) -> str:
    """Return a concise host label derived from manifest platform and CPU fields."""
    plat = str(manifest.get("platform", "")).strip()
    cpu = str(manifest.get("cpu", "")).strip()
    if plat.startswith("macOS"):
        return f"macOS {cpu}".strip()
    if plat.startswith("Linux"):
        return f"Linux {cpu}".strip()
    return f"{plat} {cpu}".strip() or "recorded host"


def render_resource_table(root: Path = ROOT) -> str:
    profiles = load(root, "profiles")
    lines = [START, "| Workload | Wall time | CPU time | Peak RSS | Source |", "|---|---:|---:|---:|---|"]

    def add(label: str, source: str, wall: float, cpu: float | None = None, rss: int | None = None) -> None:
        cpu_text = "-" if cpu is None else f"{cpu:.2f} s"
        memory = "-" if rss is None else f"{rss / 1_000_000:.2f} MB"
        link = f"[`{source}.json`](../results/{source}.json)"
        lines.append(f"| {label} | {wall:.2f} s | {cpu_text} | {memory} | {link} |")

    for fidelity in ("flow", "packet", "aggregate"):
        run = profiles[fidelity]
        label = f"Study ({fidelity}, {len(run['seeds'])} seeds)"
        add(label, "profiles", run["seconds"], run["cpu_s"], run["rss"])
    trunk = load(root, "trunk")["execution"]
    add(f"Trunk ({trunk['total_runs']} runs)", "trunk", trunk["wall_s"], trunk["cpu_s"], trunk["rss_bytes"])
    carriage = load(root, "carriage")
    add("Archive delivery", "carriage", carriage["elapsed_s"], rss=carriage["max_child_rss"])
    add("Relay failover", "failover", load(root, "failover")["elapsed_s"])
    add("Federation", "federation", load(root, "federation")["summary"]["duration_s"])
    for name in ("pilot", "physical"):
        run = load(root, name)
        add(f"Firefox ({name})", name, run["elapsed_s"], rss=run["max_child_rss"])
    return "\n".join([*lines, END])


def render_physical_readme(root: Path = ROOT) -> str:
    phys = load(root, "physical")
    cens = load(root, "censored")
    kind = _classify_probe(phys["data"])
    host = describe_host(phys)
    wait = f"{phys['data']['seconds']:.2f}"
    cens_wait = f"{cens['data']['seconds']:.2f}"
    outcome = (
        f"Firefox reported a network timeout (`NS_ERROR_NET_TIMEOUT`) after {wait} seconds"
        if kind == "browser"
        else f"Playwright stopped waiting after {wait} seconds before Firefox reported an outcome"
    )
    body = (
        f"**How long did Firefox wait?** With 182 seconds of one-way delay, neither request completed. "
        f"In [the current {host} run](results/physical.json), {outcome}. "
        f"In [the archived run](results/censored.json), Playwright stopped waiting after {cens_wait} seconds. "
        f"Neither measurement establishes a universal browser timeout. See the [run history](docs/provenance.md)."
    )
    return f"{PHYS_START}\n{body}\n{PHYS_END}"


def render_physical_verification_cell(root: Path = ROOT) -> str:
    phys = load(root, "physical")
    cens = load(root, "censored")
    kind = _classify_probe(phys["data"])
    host = describe_host(phys)
    wait = f"{phys['data']['seconds']:.2f}"
    cens_wait = f"{cens['data']['seconds']:.2f}"
    outcome = "Firefox reported `NS_ERROR_NET_TIMEOUT`" if kind == "browser" else "Playwright stopped waiting"
    body = (
        f"Neither request completed. On {host}, {outcome} at {wait} s. "
        f"In `results/censored.json`, Playwright stopped waiting at {cens_wait} s."
    )
    return f"{PHYS_START}{body}{PHYS_END}"


def render_physical_results_cell(root: Path = ROOT) -> str:
    phys = load(root, "physical")
    kind = _classify_probe(phys["data"])
    host = describe_host(phys)
    wait = f"{phys['data']['seconds']:.2f}"
    detail = f"`NS_ERROR_NET_TIMEOUT` at {wait} s" if kind == "browser" else f"Playwright timeout at {wait} s"
    body = f"Current {host} unscaled 182 s one-way Earth-Mars timeout probe ({detail})."
    return f"{PHYS_START}{body}{PHYS_END}"


def render_trunk_overlap(root: Path) -> str:
    trunk = load(root, "trunk")
    summary = trunk["overlap_summary"]
    rows = [
        OVERLAP_START,
        f"Across {summary['pairs_evaluated']} pairs, the largest difference in scheduled task counts was "
        f"{summary['max_task_start_diff']}. The two engines can assign different arrival times. "
        f"The mean absolute gap in completion was **{summary['overall_mae_comp_pp']:.2f} pp** overall, "
        f"{summary['overall_mae_1s_pp']:.2f} pp at one second and {summary['overall_mae_3600s_pp']:.2f} pp at one hour. "
        f"The largest gaps were **{summary['overall_max_comp_pp']:.2f} pp** overall and "
        f"**{summary['overall_max_3600s_pp']:.2f} pp** at one hour. "
        f"Mean absolute errors were {summary['overall_mae_bytes_pct']:.2f}% for wire bytes and "
        f"{summary['overall_mae_jain']:.4f} for Jain's fairness index.",
        "",
        "| Case | Users | Policy | Mode | Detailed (%) | Cohort (%) | Bias (pp) | MAE (pp) | Max Err (pp) | Bytes MAE (%) |",
        "|---|---:|---|---|---:|---:|---:|---:|---:|---:|",
    ]
    for r in trunk["overlap_errors"]:
        rows.append(
            f"| `{r['case']}` | {r['represented_users']:,} | `{r['policy']}` | `{r['mode']}` | "
            f"{r['detailed_completion_pct']:.2f} | {r['cohort_completion_pct']:.2f} | "
            f"{r['signed_bias_comp_pp']:+.2f} | {r['mae_comp_pp']:.2f} | {r['max_comp_pp']:.2f} | "
            f"{r['mae_bytes_pct']:.2f} |"
        )
    return "\n".join([*rows, OVERLAP_END])


def render_trunk_scale_2b(root: Path) -> str:
    """Render the 2B-user shared FIFO vs matched independent table from results/trunk.json."""
    trunk = load(root, "trunk")
    svi_index = {(r["case"], r["policy"]): r for r in trunk["shared_vs_independent"]}
    cs_shared = {(r["case"], r["policy"]): r for r in trunk.get("case_summaries", []) if r.get("mode") == "shared_fifo"}
    order = (
        ("scale_2b_balanced", "direct"),
        ("scale_2b_balanced", "near"),
        ("scale_2b_asymmetric_burst", "direct"),
        ("scale_2b_asymmetric_burst", "near"),
        ("scale_2b_staggered", "direct"),
        ("scale_2b_staggered", "near"),
        ("scale_2b_mixed_policy", "mixed"),
        ("scale_2b_outage_tight", "direct"),
        ("scale_2b_outage_tight", "near"),
        ("scale_2b_tri_region", "direct"),
        ("scale_2b_tri_region", "near"),
    )
    lines = [
        SCALE_2B_START,
        "| Case (2B Users) | Policy | Shared Comp (%) | Indep. Comp (%) | $\\Delta$ (pp) | Shared $\\le 1\\,\\text{s}$ (%) | Shared Jain $J$ | Per-Region Shared vs. Indep. (%) |",
        "|---|---|---:|---:|---:|---:|---:|---|",
    ]
    for case_key, pol in order:
        row = svi_index[(case_key, pol)]
        cs = cs_shared[(case_key, pol)]
        sh_c = row["shared_completion_pct"]
        in_c = row["independent_completion_pct"]
        dc = row["delta_completion_pp"]
        sh_1s = float(cs["frac_1s_mean"]) * 100.0
        jain = row["shared_jain"]
        regs = {r["name"]: r for r in row["regions"]}
        if case_key == "scale_2b_outage_tight" and pol == "direct":
            out_p = float(cs["drop_outage_frac_mean"]) * 100.0
            to_p = float(cs["timeout_frac_mean"]) * 100.0
            loss_p = float(cs["drop_loss_frac_mean"]) * 100.0
            async_vals = [float(r["classes"]["async"]["completion_frac_mean"]) * 100.0 for r in cs["regions"]]
            async_p = sum(async_vals) / len(async_vals)
            note = (
                f"{out_p:.1f}% outage drops, {to_p:.1f}% timeouts, {loss_p:.1f}% loss; durable `async` {async_p:.1f}%"
            )
        elif case_key == "scale_2b_outage_tight" and pol == "near":
            out_p = float(cs["drop_outage_frac_mean"]) * 100.0
            q_p = float(cs["drop_queue_frac_mean"]) * 100.0
            to_p = float(cs["timeout_frac_mean"]) * 100.0
            loss_p = float(cs["drop_loss_frac_mean"]) * 100.0
            note = f"{out_p:.1f}% outage drops, {q_p:.1f}% queue drops, {to_p:.1f}% timeouts, {loss_p:.1f}% loss"
        elif case_key == "scale_2b_asymmetric_burst" and pol == "direct":
            m, s = regs["Mars"], regs["Station"]
            note = (
                f"Mars {m['shared_completion_pct']:.1f} vs {m['independent_completion_pct']:.1f} ({m['delta_shared_minus_ind_pp']:+.1f} pp); "
                f"**Station {s['shared_completion_pct']:.1f} vs {s['independent_completion_pct']:.1f} ({s['delta_shared_minus_ind_pp']:+.1f} pp)**"
            )
        elif case_key == "scale_2b_asymmetric_burst" and pol == "near":
            m, s = regs["Mars"], regs["Station"]
            note = (
                f"Mars {m['shared_completion_pct']:.1f} vs {m['independent_completion_pct']:.1f} ({m['delta_shared_minus_ind_pp']:+.1f} pp); "
                f"Station {s['shared_completion_pct']:.1f} vs {s['independent_completion_pct']:.1f} ({s['delta_shared_minus_ind_pp']:+.1f} pp)"
            )
        elif case_key == "scale_2b_staggered" and pol == "direct":
            m, s = regs["Mars"], regs["Station"]
            note = (
                f"Mars {m['shared_completion_pct']:.1f} vs {m['independent_completion_pct']:.1f} ({m['delta_shared_minus_ind_pp']:+.1f} pp); "
                f"Station {s['shared_completion_pct']:.1f} vs {s['independent_completion_pct']:.1f} ({s['delta_shared_minus_ind_pp']:+.1f} pp)"
            )
        elif case_key == "scale_2b_mixed_policy":
            m, s = regs["Mars"], regs["Station"]
            note = (
                f"Mars (`direct`) {m['shared_completion_pct']:.1f} vs {m['independent_completion_pct']:.1f}; "
                f"Station (`near`) **{s['shared_completion_pct']:.1f} vs {s['independent_completion_pct']:.1f} ({s['delta_shared_minus_ind_pp']:+.1f} pp)**, "
                f"{s['shared_1s_pct']:.1f}% $\\le 1\\,\\text{{s}}$"
            )
        elif case_key == "scale_2b_tri_region" and pol == "direct":
            m, s, luna = regs["Mars"], regs["Station"], regs["Luna"]
            note = (
                f"Mars (360 s) {m['shared_completion_pct']:.1f} vs {m['independent_completion_pct']:.1f}; "
                f"Station (180 s) {s['shared_completion_pct']:.1f} vs {s['independent_completion_pct']:.1f}; "
                f"**Luna (2 s) {luna['shared_completion_pct']:.1f} vs {luna['independent_completion_pct']:.1f}**"
            )
        elif case_key == "scale_2b_tri_region" and pol == "near":
            note = f"All 3 regions {sh_c:.1f}% ({sh_1s:.1f}% $\\le 1\\,\\text{{s}}$)"
        else:
            m, s = regs["Mars"], regs["Station"]
            note = (
                f"Mars {m['shared_completion_pct']:.1f} vs {m['independent_completion_pct']:.1f}; "
                f"Station {s['shared_completion_pct']:.1f} vs {s['independent_completion_pct']:.1f}"
            )
        dc_cell = f"**{dc:+.1f}**" if case_key == "scale_2b_staggered" and pol == "direct" else f"{dc:+.1f}"
        lines.append(
            f"| `{case_key}` | `{pol}` | {sh_c:.1f} | {in_c:.1f} | {dc_cell} | {sh_1s:.1f} | {jain:.4f} | {note} |"
        )
    return "\n".join([*lines, SCALE_2B_END])


def render_provenance_readme(root: Path) -> str:
    body = (
        "**Reproducing the recorded runs.** All nine active manifests record clean inputs "
        "(`git_dirty: false`). To repeat the runs and rebuild the PDF, run `make experiments && make paper` "
        "after setup (or `bash scripts/verify.sh --full` in a clean clone). "
        "See the [experiment history](docs/provenance.md) for the separate Horizons check and archived browser probe."
    )
    return f"{PROV_START}\n{body}\n{PROV_END}"


def render_provenance_doc(root: Path) -> str:
    body = (
        "The nine active manifests in [results](../results/README.md) record clean inputs (`git_dirty: false`), "
        "and all three study profiles share identical recorded inputs. "
        "The [Horizons comparison](../results/geometry.json) and [censored browser probe](../results/censored.json) "
        "are retained as historical reference runs."
    )
    return f"{PROV_START}\n{body}\n{PROV_END}"


def _replace_block(text: str, start: str, end: str, replacement: str, label: str) -> str:
    if start not in text or end not in text:
        raise SystemExit(f"Missing sync markers {start} .. {end} in {label}")
    prefix, rest = text.split(start, 1)
    _, suffix = rest.split(end, 1)
    return prefix + replacement + suffix


def sync_docs(root: Path = ROOT, *, write: bool = False) -> list[str]:
    """Check or rewrite all manifest-derived doc sections. Returns stale repo-relative paths."""
    targets: tuple[tuple[str, list[tuple[str, str, str]]], ...] = (
        (
            "docs/verification.md",
            [
                (START, END, render_resource_table(root)),
                (PHYS_START, PHYS_END, render_physical_verification_cell(root)),
            ],
        ),
        (
            "docs/trunk.md",
            [
                (OVERLAP_START, OVERLAP_END, render_trunk_overlap(root)),
                (SCALE_2B_START, SCALE_2B_END, render_trunk_scale_2b(root)),
            ],
        ),
        (
            "README.md",
            [
                (PHYS_START, PHYS_END, render_physical_readme(root)),
                (PROV_START, PROV_END, render_provenance_readme(root)),
            ],
        ),
        ("docs/provenance.md", [(PROV_START, PROV_END, render_provenance_doc(root))]),
        ("results/README.md", [(PHYS_START, PHYS_END, render_physical_results_cell(root))]),
    )
    stale: list[str] = []
    for rel, blocks in targets:
        path = root / rel
        original = path.read_text(encoding="utf-8")
        updated = original
        for start, end, replacement in blocks:
            updated = _replace_block(updated, start, end, replacement, rel)
        if updated != original:
            stale.append(rel)
            if write:
                path.write_text(updated, encoding="utf-8")
    return stale


def render() -> str:
    return render_resource_table(ROOT)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    stale = sync_docs(ROOT, write=args.write)
    if not args.write and stale:
        raise SystemExit(
            f"Stale recorded doc summaries in {', '.join(stale)}. Run python3 scripts/resource_table.py --write"
        )
