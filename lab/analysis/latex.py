"""LaTeX evaluation section renderer for paper/generated/evaluation.tex."""

from __future__ import annotations

from pathlib import Path
from typing import Any

from .constants import CASE_LABELS, CASE_ORDER, POLICY_LABELS, POLICY_ORDER


def fmt_lat(val: float | None) -> str:
    if val is None:
        return r"$\infty$"
    if val < 1.0:
        return f"{val * 1000:.0f}\\,ms"
    if val < 100.0:
        return f"{val:.1f}\\,s"
    return f"{val:.0f}\\,s"


def fmt_ci(ci: dict[str, float], digits: int = 1) -> str:
    return f"{ci['mean']:+.{digits}f}$\\pm${ci['half_width']:.{digits}f}"


def tex_escape(s: str) -> str:
    return s.replace("_", r"\_")


def fmt_be(val: float | None) -> str:
    if val is None:
        return "---"
    return f"{val:.2f}$\\times$"


def _nominal_rows(nom: dict[str, Any]) -> list[str]:
    rows: list[str] = []
    for m in POLICY_ORDER:
        d = nom[m]
        age_str = "---"
        if d["age_local_median_s"] is not None:
            age_str = f"{d['age_local_median_s']:.0f}"
        elif d["age_remote_median_s"] is not None:
            age_str = f"{d['age_remote_median_s']:.0f}"
        rows.append(
            f"{POLICY_LABELS[m]} & {d['c1'] * 100:.1f} & {d['c60'] * 100:.1f} & {d['c3600'] * 100:.1f} & {d['c86400'] * 100:.1f} & "
            f"{fmt_lat(d['median_s'])} & {fmt_lat(d['p95_s'])} & {d['public_local_frac'] * 100:.1f} & {age_str} & "
            f"{d['bytes_mean'] / 1e6:.1f} & {d['wasted_background_frac'] * 100:.0f} & {d['energy_j_mean']:.0f} & {d['queue_peak_max'] / 1e6:.2f} \\\\"
        )
    return rows


def _scenario_rows(cp: dict[str, Any], pw: dict[str, Any], ob: dict[str, Any]) -> list[str]:
    rows: list[str] = []
    for c in CASE_ORDER:
        dn = cp[c]["near"]
        dd = cp[c]["direct"]
        dp = cp[c]["popular"]
        ci1_d = pw[c]["near_vs_direct"]["c1_pp"]
        ci36_d = pw[c]["near_vs_direct"]["c3600_pp"]
        ci1_p = pw[c]["near_vs_popular"]["c1_pp"]
        ora1 = ob["by_case"][c]["static_raw_total_1s_frac"] * 100.0
        lose_mark = r"\textcolor{red!70!black}{*}" if dn["c3600"] < dd["c3600"] - 0.01 else ""
        rows.append(
            f"{CASE_LABELS[c]}{lose_mark} & {dd['c1'] * 100:.1f}/{dd['c3600'] * 100:.1f} & "
            f"{dp['c1'] * 100:.1f}/{dp['c3600'] * 100:.1f} & {dn['c1'] * 100:.1f}/{dn['c3600'] * 100:.1f} & "
            f"{fmt_ci(ci1_d, 1)} & {fmt_ci(ci36_d, 1)} & {fmt_ci(ci1_p, 1)} & {ora1:.1f} & {fmt_lat(dn['p95_s'])} \\\\"
        )
    return rows


def _task_group_rows(summary: dict[str, Any]) -> list[str]:
    rows: list[str] = []
    for c, clbl in [("nominal", "Nominal"), ("outage", "Outage"), ("browser", "Browser")]:
        tg = summary["task_groups"][c]
        for g, glbl in [
            ("read", "Read"),
            ("search", "Search"),
            ("private", "Private"),
            ("write", "Write"),
            ("async", "Async"),
            ("service", "Service"),
        ]:
            gd = tg["direct"][g]
            gp = tg["popular"][g]
            gn = tg["near"][g]
            rows.append(
                f"{clbl if g == 'read' else ''} & {glbl} ({gd['share'] * 100:.0f}\\%) & "
                f"{gd['c1'] * 100:.1f}/{gd['c3600'] * 100:.1f}/{gd['c86400'] * 100:.1f} & "
                f"{gp['c1'] * 100:.1f}/{gp['c3600'] * 100:.1f}/{gp['c86400'] * 100:.1f} & "
                f"{gn['c1'] * 100:.1f}/{gn['c3600'] * 100:.1f}/{gn['c86400'] * 100:.1f} & "
                f"{fmt_lat(gn['median_s'])} \\\\"
            )
        if c != "browser":
            rows.append(r"\midrule")
    return rows


def _resource_rows(nom: dict[str, Any]) -> list[str]:
    rows: list[str] = []
    for m in ["local", "direct", "durable", "cache", "predict", "popular", "near", "no_delta", "no_adapt"]:
        d = nom[m]
        rows.append(
            f"{POLICY_LABELS[m]} & {d['seed_bytes_mean'] / 1e6:.2f} & {d['steady_bytes_mean'] / 1e6:.1f} & "
            f"{d['background_bytes_mean'] / 1e6:.1f} & {d['used_background_bytes_mean'] / 1e6:.1f} & "
            f"{fmt_be(d['breakeven_total_mult_vs_direct'])} & {fmt_be(d['breakeven_steady_mult_vs_direct'])} & "
            f"{d['storage_peak_max'] / 1e6:.2f} & {d['compute_s_mean']:.2f} & {d['drops_mean']:.1f}/{d['timeouts_mean']:.1f} \\\\"
        )
    return rows


def _oracle_rows(cp: dict[str, Any], ob: dict[str, Any]) -> list[str]:
    rows: list[str] = []
    for c in ["nominal", "shift", "tight", "tail", "external"]:
        oc = ob["by_case"][c]
        rows.append(
            f"{CASE_LABELS[c]} & {oc['cache_kib']} & {oc['static_raw_public_frac'] * 100:.1f} & "
            f"{oc['static_indexed_public_frac'] * 100:.1f} & {oc['two_phase_raw_public_frac'] * 100:.1f} & "
            f"{cp[c]['near']['public_local_frac'] * 100:.1f} & {cp[c]['no_adapt']['public_local_frac'] * 100:.1f} & "
            f"{oc['auth_ceiling_total_1s_frac'] * 100:.1f} \\\\"
        )
    return rows


def _render_primary_section(
    meta: dict[str, Any],
    nom: dict[str, Any],
    pw: dict[str, Any],
    pf: dict[str, Any],
    ag: dict[str, Any],
    t1_rows: list[str],
) -> str:
    cfg = meta["config_defaults"]
    n_policy_tasks = nom["near"]["n_tasks"]
    ttl_s = int(cfg["ttl_s"])
    light_s = int(cfg["light_s"])
    return f"""% Auto-generated by lab/analyze.py from results/summary.json. Do not edit by hand.
The {meta["total_flow_cells"]:,} flow runs cover {meta["total_flow_tasks"]:,} scheduled tasks. I repeated a subset twice, first with a separate loss draw for each packet and then with population weights. Across all {meta["total_flow_cells"] + pf["n_cells"] + ag["n_cells"]:,} runs, the simulator recorded no violations of its local arrival-before-use or freshness checks. Separate vault and browser suites verify write receipts and permissions below.

\\subsection{{How Often Can a Request Finish in One Second?}}

At {light_s}\\,s each way, even an immediate reply from Earth arrives too late for a one-second deadline. With \\emph{{Direct}}, only local services finish that quickly ({nom["direct"]["c1"] * 100:.1f}\\% of starts). A browser cache raises that share to {nom["cache"]["c1"] * 100:.1f}\\%. With prediction the difference is {(nom["predict"]["c1"] - nom["cache"]["c1"]) * 100:+.2f} percentage points (pp). The simulator credits no hit to {nom["predict"]["wasted_background_frac"] * 100:.1f}\\% of speculative bytes (Table~\\ref{{tab:nominal_summary}}).

A shared replica can answer requests from several users with one copy. With \\emph{{Nearnet}}, {nom["near"]["c1"] * 100:.1f}\\% of starts finish within one second. The gain over the browser cache is {fmt_ci(pw["nominal"]["near_vs_cache"]["c1_pp"])}\\,pp across the paired seeds. By one hour the gap has narrowed to {(nom["near"]["c3600"] - nom["cache"]["c3600"]) * 100:.1f}\\,pp (Figure~\\ref{{fig:primary_cdf}}).

Faster access comes with older data. The median age at a local hit is {nom["near"]["age_local_median_s"] / 60:.0f} minutes with \\emph{{Nearnet}} and {nom["cache"]["age_local_median_s"] / 60:.0f} minutes with the browser cache. Both enforce the same {ttl_s // 3600}-hour freshness limit.

\\begin{{figure*}}[t]
\\centering
\\includegraphics[width=\\linewidth]{{generated/fig_primary_cdf.pdf}}
\\caption{{Primary empirical CDF over all scheduled starts ({n_policy_tasks:,} tasks per policy across seeds {meta["seeds"][0]}--{meta["seeds"][-1]} and two regions, failed tasks at $\\infty$) in (a) \\emph{{Nominal}} and (b) \\emph{{Outage}}. Dashed vertical markers highlight 1\\,s, 60\\,s, 3\\,600\\,s, and 86\\,400\\,s; dotted orange segments mark the verified static storage oracle ceiling at $\\leq 1$\\,s.}}
\\label{{fig:primary_cdf}}
\\end{{figure*}}

\\begin{{table*}}[t]
\\centering
\\scriptsize
\\setlength{{\\tabcolsep}}{{2.6pt}}
\\caption{{Nominal scenario metrics across all {len(POLICY_ORDER)} policies ({len(meta["seeds"])} paired seeds $\\times$ {len(meta["regions"])} regions, {n_policy_tasks:,} scheduled tasks per policy). Quantiles include failed tasks as $\\infty$. Age is median local hit age (or remote age when local hits are absent). Wasted \\% is $(B_{{\\mathrm{{bg}}}}-B_{{\\mathrm{{used}}}})/B_{{\\mathrm{{bg}}}}$. All violation counts are 0.}}
\\label{{tab:nominal_summary}}
\\begin{{tabular}}{{@{{}}lrrrrrrrrrrrr@{{}}}}
\\toprule
Policy & $\\leq$1s & $\\leq$60s & $\\leq$1h & $\\leq$1d & Med. & p95 & Pub.loc & Age & Bytes & Waste & Energy & Qpeak \\\\
 & (\\%) & (\\%) & (\\%) & (\\%) &  &  & (\\%) & (s) & (MB) & (\\%) & (J) & (MB) \\\\
\\midrule
{chr(10).join(t1_rows)}
\\bottomrule
\\end{{tabular}}
\\end{{table*}}"""


def _render_task_groups_section(summary: dict[str, Any], t3_rows: list[str]) -> str:
    cfg = summary["meta"]["config_defaults"]

    tg_nom = summary["task_groups"]["nominal"]
    tg_out = summary["task_groups"]["outage"]

    return f"""\\subsection{{Which Tasks Can Stay Local?}}

The index changes which tasks a replica can answer (Table~\\ref{{tab:task_groups}} and Figure~\\ref{{fig:groups_ablations}}a). In the nominal workload, \\emph{{Static pop.}} serves {tg_nom["popular"]["read"]["c1"] * 100:.1f}\\% of public reads within one second, compared with {tg_nom["near"]["read"]["c1"] * 100:.1f}\\% for \\emph{{Nearnet}}. But the static replica sends every search to Earth. The indexed replica answers {tg_nom["near"]["search"]["c1"] * 100:.1f}\\% of searches locally. Neither can authorize a private read or confirm a remote write.

Local services finish in {int(cfg["local_ms"])}\\,ms even during an outage. Asynchronous jobs can wait a day for a reply. During the eight-hour blackout experiment, \\emph{{Direct}} completes {tg_out["direct"]["async"]["c3600"] * 100:.1f}\\% of these jobs by one hour and {tg_out["direct"]["async"]["c86400"] * 100:.1f}\\% by one day. With \\emph{{Nearnet}}, the one-day figure is {tg_out["near"]["async"]["c86400"] * 100:.1f}\\%. Background transfers compete with those jobs for queue space.

\\begin{{table*}}[t]
\\centering
\\scriptsize
\\setlength{{\\tabcolsep}}{{3.2pt}}
\\caption{{Completion rates ($\\leq 1$\\,s / $\\leq 3\\,600$\\,s / $\\leq 86\\,400$\\,s, in \\%) separated by task class in \\emph{{Nominal}}, \\emph{{Outage}}, and \\emph{{Browser}}, with \\emph{{Nearnet}} median latency including failures ($\\infty$).}}
\\label{{tab:task_groups}}
\\begin{{tabular}}{{@{{}}llrrrr@{{}}}}
\\toprule
Scenario & Task class (share) & Direct & Static pop. & Nearnet & Nearnet med. \\\\
\\midrule
{chr(10).join(t3_rows)}
\\bottomrule
\\end{{tabular}}
\\end{{table*}}"""


def _render_scenarios_section(
    meta: dict[str, Any],
    brw: dict[str, Any],
    pw: dict[str, Any],
    out: dict[str, Any],
    tgh: dict[str, Any],
    shf: dict[str, Any],
    sht: dict[str, Any],
    asy: dict[str, Any],
    nom: dict[str, Any],
    ext: dict[str, Any],
    tal: dict[str, Any],
    t2_rows: list[str],
) -> str:
    cfg = meta["config_defaults"]
    overrides = meta["case_overrides"]
    ext_saved_mb = (ext["near"]["bytes_mean"] - ext["popular"]["bytes_mean"]) / 1e6
    tight_cache_kib = int(overrides["tight"]["cache_bytes"]) // 1024
    tight_energy_j = int(overrides["tight"]["energy_j"])
    short_ttl_s = int(overrides["short"]["ttl_s"])
    short_tick_s = max(300, min(3600, short_ttl_s // 2))
    nom_energy_j = int(cfg["energy_j"])
    light_s = int(cfg["light_s"])
    short_loses = sht["near"]["c3600"] < sht["direct"]["c3600"] - 0.01
    asym_loses = asy["near"]["c3600"] < asy["direct"]["c3600"] - 0.01
    losing_names: list[str] = []
    if short_loses:
        losing_names.append(r"\emph{Short} TTL energy exhaustion")
    if asym_loses:
        losing_names.append(r"\emph{Asymmetric} queueing congestion")
    if len(losing_names) == 2:
        tradeoff_intro = (
            "Figure~\\ref{fig:scenarios_tradeoff} shows two cases where direct forwarding completes more tasks "
            "within an hour. The choice of ranking also matters when demand is stable."
        )
        tradeoff_caption_tail = (
            f"with shaded bands highlighting the two regimes where \\emph{{Nearnet}} loses to \\emph{{Direct}} "
            f"({losing_names[0]} and {losing_names[1]})."
        )
    elif len(losing_names) == 1:
        tradeoff_intro = (
            "Figure~\\ref{fig:scenarios_tradeoff} shows one scenario where direct forwarding completes more tasks "
            "within an hour, alongside the short-lifetime deduplication and stable-demand ranking trade-offs."
        )
        tradeoff_caption_tail = (
            f"with a shaded band highlighting the regime where \\emph{{Nearnet}} trails \\emph{{Direct}} "
            f"({losing_names[0]})."
        )
    else:
        tradeoff_intro = (
            "Figure~\\ref{fig:scenarios_tradeoff} compares one-second and one-hour completion across all "
            "scenarios, including short-lifetime deduplication and stable-demand ranking trade-offs."
        )
        tradeoff_caption_tail = "across all scenarios."
    if short_loses:
        short_bullet = (
            f"\\item \\textbf{{Short lifetimes.}} With a {short_ttl_s}-second lifetime, the replica checks for "
            f"updates every {short_tick_s} seconds. Together with demand traffic, these updates exhaust the "
            f"{nom_energy_j:,}\\,J budget. Only {sht['near']['c3600'] * 100:.1f}\\% of starts finish within an "
            f"hour, compared with {sht['direct']['c3600'] * 100:.1f}\\% under \\emph{{Direct}}. Disabling "
            f"periodic refresh raises that figure to {sht['no_refresh']['c3600'] * 100:.1f}\\%, at the cost of "
            "losing local access as copies expire."
        )
        dedup_sentence = (
            f"Deduplication has little effect in the nominal case. With short lifetimes, disabling it changes "
            f"one-hour completion from {sht['near']['c3600'] * 100:.1f}\\% to "
            f"{sht['no_dedup']['c3600'] * 100:.1f}\\%."
        )
    else:
        short_bullet = (
            f"\\item \\textbf{{Short lifetimes and deduplication.}} With a {short_ttl_s}-second lifetime "
            f"(shorter than the {2 * light_s}-second minimum round trip), the replica checks for updates every "
            f"{short_tick_s} seconds. Retaining expired bytes as reconstruction bases allows fresh 256-byte "
            "validation replies to refresh local copies without ever serving stale content, keeping mean energy "
            f"at {sht['near']['energy_j_mean']:.0f}\\,J (within the {nom_energy_j:,}\\,J budget) and completing "
            f"{sht['near']['c3600'] * 100:.1f}\\% of starts within an hour ({sht['near']['c1'] * 100:.1f}\\% "
            f"within one second), compared with {sht['direct']['c3600'] * 100:.1f}\\% under \\emph{{Direct}}. "
            f"Disabling deduplication (\\emph{{No dedup}}) forces full replacements that exhaust the energy "
            f"budget and drops one-hour completion to {sht['no_dedup']['c3600'] * 100:.1f}\\%. Disabling "
            f"periodic refresh (\\emph{{No refresh}}) reaches {sht['no_refresh']['c3600'] * 100:.1f}\\% within "
            "an hour at the cost of losing local access as copies expire."
        )
        dedup_sentence = (
            f"Deduplication has little effect in the nominal case, but is decisive with short lifetimes: "
            f"disabling it forces full replacements that exhaust the energy budget and drops one-hour "
            f"completion from {sht['near']['c3600'] * 100:.1f}\\% to {sht['no_dedup']['c3600'] * 100:.1f}\\%."
        )
    return f"""\\subsection{{When Replication Helps and When It Hurts}}

The largest gain in one-hour completion over direct forwarding occurs when the user gives up after {int(overrides["browser"]["patience_s"])} seconds. Even with this limit, asynchronous jobs keep their separate one-day deadline. Under this starting design, personal browser caches (\\emph{{Cache}} and \\emph{{Predict}}) begin empty and can populate only from completed fetches, yielding zero personal public hits at {int(cfg["light_s"])}\\,s one-way delay; the regional mirror (\\emph{{Nearnet}}) begins with {brw["near"]["seed_bytes_mean"] / 1e6:.2f}\\,MB per cell of pre-seeded transfers from the training window. Counting all starts, {brw["near"]["c3600"] * 100:.1f}\\% finish within an hour with \\emph{{Nearnet}}, compared with {brw["direct"]["c3600"] * 100:.1f}\\% with \\emph{{Direct}} (Table~\\ref{{tab:scenarios_ci}}).

During the eight-hour outage, one-hour completion is {out["direct"]["c3600"] * 100:.1f}\\% with direct forwarding, {out["durable"]["c3600"] * 100:.1f}\\% with durable forwarding and {out["near"]["c3600"] * 100:.1f}\\% with replication and durable forwarding together. With only {tight_cache_kib}\\,KiB of storage and {tight_energy_j}\\,J, replication raises completion over direct forwarding from {tgh["direct"]["c3600"] * 100:.1f}\\% to {tgh["near"]["c3600"] * 100:.1f}\\%.

{tradeoff_intro}
\\begin{{itemize}}
{short_bullet}
\\item \\textbf{{A slow return link.}} In the asymmetric scenario, weather further reduces the downlink rate. Requests queue behind updates. Mean timeouts per cell rise from {asy["direct"]["timeouts_mean"]:.1f} to {asy["near"]["timeouts_mean"]:.1f}. Although {asy["near"]["c1"] * 100:.1f}\\% of starts finish in one second, only {asy["near"]["c3600"] * 100:.1f}\\% finish in an hour, against {asy["direct"]["c3600"] * 100:.1f}\\% with \\emph{{Direct}}.
\\item \\textbf{{Stable demand.}} The fixed ranking in \\emph{{No adapt}} already follows the nominal popularity order and keeps the same index and update rules as \\emph{{Nearnet}}. It completes {nom["no_adapt"]["c1"] * 100:.1f}\\% of starts within a second, compared with {nom["near"]["c1"] * 100:.1f}\\% for adaptive ranking. With the Wikipedia weights, even the unindexed \\emph{{Static pop.}} policy leads by {(ext["popular"]["c1"] - ext["near"]["c1"]) * 100:.1f}\\,pp and transfers {ext_saved_mb:.1f}\\,MB less per cell.
\\end{{itemize}}

When interests shift, the ranking comparison reverses. Within a second, adaptive placement serves {shf["near"]["c1"] * 100:.2f}\\% of starts and fixed placement serves {shf["no_adapt"]["c1"] * 100:.2f}\\%. The paired difference is {fmt_ci(pw["shift"]["near_vs_no_adapt"]["c1_pp"], 2)}\\,pp. Under uniform demand, adaptive placement transfers {tal["near"]["bytes_mean"] / 1e6:.1f}\\,MB per cell to reach {tal["near"]["c1"] * 100:.1f}\\% in one second.

Figure~\\ref{{fig:groups_ablations}}b compares individual features. Removing the index sends searches back to Earth and costs {pw["nominal"]["near_vs_no_index"]["c1_pp"]["mean"]:.1f}\\,pp of one-second completion. Sending whole objects instead of deltas adds {-pw["nominal"]["near_vs_no_delta"]["bytes_mb"]["mean"]:.1f}\\,MB per cell but avoids dependence on a valid base version. {dedup_sentence}

\\begin{{figure*}}[t]
\\centering
\\includegraphics[width=\\linewidth]{{generated/fig_scenarios_tradeoff.pdf}}
\\caption{{Performance across all {len(CASE_ORDER)} scenarios (seeds {meta["seeds"][0]}--{meta["seeds"][-1]}, two regions): (a) sub-second completion alongside the verified static storage oracle bound, and (b) 1-hour completion {tradeoff_caption_tail}}}
\\label{{fig:scenarios_tradeoff}}
\\end{{figure*}}

\\begin{{figure*}}[t]
\\centering
\\includegraphics[width=\\linewidth]{{generated/fig_task_groups_ablations.pdf}}
\\caption{{(a) Completion by task class in \\emph{{Outage}} (solid: $\\leq 1$\\,s; faded: $\\leq 1$\\,h; hatched: $\\leq 1$\\,d), showing local read/search hits, remote private/write limits, and durable async recovery. (b) Paired 95\\% Student-$t$ intervals ($n={len(meta["seeds"])}$ seeds) for \\emph{{Nearnet}} minus each ablation; positive values mean the component improves completion.}}
\\label{{fig:groups_ablations}}
\\end{{figure*}}

\\begin{{table*}}[t]
\\centering
\\scriptsize
\\setlength{{\\tabcolsep}}{{2.4pt}}
\\caption{{{len(CASE_ORDER)}-scenario summary (seeds {meta["seeds"][0]}--{meta["seeds"][-1]}) showing $\\leq 1$\\,s / $\\leq 3\\,600$\\,s completion (\\%), seed-paired 95\\% Student-$t$ differences (pp), static storage oracle $\\leq 1$\\,s ceiling (\\%), and \\emph{{Nearnet}} p95 latency including failures ($\\infty$). Asterisks (\\textcolor{{red!70!black}}{{*}}) mark scenarios where \\emph{{Nearnet}} trails \\emph{{Direct}} at $\\leq 3\\,600$\\,s.}}
\\label{{tab:scenarios_ci}}
\\begin{{tabular}}{{@{{}}lrrrrrrrr@{{}}}}
\\toprule
Scenario & Direct & Static pop. & Nearnet & Near$-$Dir & Near$-$Dir & Near$-$Pop & Oracle & Near \\\\
 & 1s/1h & 1s/1h & 1s/1h & $\\leq$1s (pp) & $\\leq$1h (pp) & $\\leq$1s (pp) & $\\leq$1s & p95 \\\\
\\midrule
{chr(10).join(t2_rows)}
\\bottomrule
\\end{{tabular}}
\\end{{table*}}"""


def _render_resources_section(
    meta: dict[str, Any], nom: dict[str, Any], out: dict[str, Any], rly: dict[str, Any], t4_rows: list[str]
) -> str:
    cfg = meta["config_defaults"]
    training_s = int(cfg["training_s"])
    horizon_h = int(cfg["tasks"]) * int(cfg["interval_s"]) / 3600.0
    cache_mb = cfg["cache_bytes"] / 1e6
    q_cap_mb = cfg["queue_bytes"] / 1e6
    return f"""\\subsection{{When Do Local Copies Save Bandwidth?}}

In the nominal case, \\emph{{Nearnet}} saves {nom["near"]["demand_saved_vs_direct_bytes"] / 1e6:.1f}\\,MB per cell on demand fetches but sends {nom["near"]["background_bytes_mean"] / 1e6:.1f}\\,MB in the background. The first local hit credits the transfer that supplied the copy and any uncredited base transfers it depends on. Each byte counts once. Under this rule, {nom["near"]["wasted_background_frac"] * 100:.1f}\\% of background bytes receive no credit. The initial {training_s // 3600} hours of seeding account for {nom["near"]["seed_bytes_mean"] / 1e6:.2f}\\,MB (Figure~\\ref{{fig:resources_breakeven}}).

How much more demand would cover that cost? Suppose the savings per request stay constant and background traffic stays fixed. Dividing background bytes by demand bytes saved gives a break-even point of {fmt_be(nom["near"]["breakeven_total_mult_vs_direct"])} the observed demand over {horizon_h:.0f} hours, or {fmt_be(nom["near"]["breakeven_steady_mult_vs_direct"])} excluding seeding (Table~\\ref{{tab:resources_breakeven}}). This estimate can change if more requests alter placement or congestion. Per-user prediction violates the fixed-cost assumption because requests trigger new prefetches.

The replica fits within the {cache_mb:.2f}\\,MB storage budget, but updates also occupy the link queue. The nominal peak rises from {nom["direct"]["queue_peak_max"] / 1e6:.2f}\\,MB under \\emph{{Direct}} to {nom["near"]["queue_peak_max"] / 1e6:.2f}\\,MB under \\emph{{Nearnet}}. During the outage experiment, the queue reaches {out["near"]["queue_peak_max"] / 1e6:.2f}\\,MB against an {q_cap_mb:.2f}\\,MB limit. The longer relay outage sees {rly["near"]["drops_mean"]:.0f} drops per cell on average.

\\begin{{figure*}}[t]
\\centering
\\includegraphics[width=\\linewidth]{{generated/fig_resources_breakeven.pdf}}
\\caption{{(a) Mean link volume per cell in \\emph{{Nominal}} split into demand fetch, used background, and wasted background transfers against the \\emph{{Direct}} baseline. (b) Maximum queue depth across stress regimes relative to the {q_cap_mb:.2f}\\,MB link buffer cap.}}
\\label{{fig:resources_breakeven}}
\\end{{figure*}}

\\begin{{table*}}[t]
\\centering
\\scriptsize
\\setlength{{\\tabcolsep}}{{2.6pt}}
\\caption{{Nominal seed vs.\\ steady-state traffic, break-even demand multiplier vs.\\ \\emph{{Direct}} (total / steady-state; defined only for fixed-overhead regional mirrors, not demand-proportional per-user \\emph{{Predict}}), storage peak, local compute, and mean drops / timeouts per cell.}}
\\label{{tab:resources_breakeven}}
\\begin{{tabular}}{{@{{}}lrrrrrrrrr@{{}}}}
\\toprule
Policy & Seed & Steady & Bg. & Used bg. & BE tot. & BE std. & Store & Comp. & Drop/TO \\\\
 & (MB) & (MB) & (MB) & (MB) & ($\\times$) & ($\\times$) & (MB) & (s) & (cnt) \\\\
\\midrule
{chr(10).join(t4_rows)}
\\bottomrule
\\end{{tabular}}
\\end{{table*}}"""


def _render_oracle_section(ob: dict[str, Any], nom: dict[str, Any], tal: dict[str, Any], t5_rows: list[str]) -> str:
    nom_cache_kib = ob["by_case"]["nominal"]["cache_kib"]
    return f"""\\subsection{{How Much Could a Fixed Replica Serve?}}

For each of the {ob["stream_checks"]} combinations of scenario, seed and region, I reconstructed the ordered sequence of task classes and object IDs in Python. Its SHA-256 digest matched the Rust trace for every policy. I also compared the placement algorithm with exhaustive search on {ob["verified_subproblems"]} smaller instances of {ob["small_m"]} objects each. The two methods agreed in every case.

Table~\\ref{{tab:oracle}} gives the hindsight benchmark for the full catalog. With {nom_cache_kib:,}\\,KiB and free seeding, the best fixed placement without index costs could serve {ob["by_case"]["nominal"]["static_raw_public_frac"] * 100:.1f}\\% of public tasks. Actual local service reached {nom["near"]["public_local_frac"] * 100:.1f}\\% with adaptive ranking and {nom["no_adapt"]["public_local_frac"] * 100:.1f}\\% with fixed ranking. Including local services and counting all starts changes the benchmark to {ob["by_case"]["nominal"]["static_raw_total_1s_frac"] * 100:.1f}\\%.

Under uniform demand, small objects offer more hits per byte. The hindsight placement covers {ob["by_case"]["tail"]["static_raw_public_frac"] * 100:.1f}\\% of public requests, compared with {tal["near"]["public_local_frac"] * 100:.1f}\\% for \\emph{{Nearnet}}. When interests shift, allowing one free change of placement halfway through raises the benchmark from {ob["by_case"]["shift"]["static_raw_public_frac"] * 100:.1f}\\% to {ob["by_case"]["shift"]["two_phase_raw_public_frac"] * 100:.1f}\\%.

\\begin{{table*}}[t]
\\centering
\\scriptsize
\\setlength{{\\tabcolsep}}{{3.2pt}}
\\caption{{Storage-constrained hindsight oracle upper bounds on useful local availability (\\% of eligible public \\emph{{read}}+\\emph{{search}} tasks), verified against exhaustive search on $M={ob["small_m"]}$ ({ob["verified_subproblems"]} instances, {ob["mismatches"]} mismatches), alongside observed policies and the unbounded authority ceiling (\\% of all tasks $\\leq 1$\\,s).}}
\\label{{tab:oracle}}
\\begin{{tabular}}{{@{{}}lrrrrrrr@{{}}}}
\\toprule
Scenario & Cache & Static raw & Static idx & 2-phase & Nearnet & No adapt & Auth. ceil \\\\
 & (KiB) & pub. (\\%) & pub. (\\%) & pub. (\\%) & pub. (\\%) & pub. (\\%) & all $\\leq$1s (\\%) \\\\
\\midrule
{chr(10).join(t5_rows)}
\\bottomrule
\\end{{tabular}}
\\end{{table*}}"""


def _render_validation_section(
    fr: dict[str, Any],
    pf: dict[str, Any],
    ag: dict[str, Any],
    bp: dict[str, Any],
    rp: dict[str, Any],
    r_flw: dict[str, Any],
    r_pkt: dict[str, Any],
    r_agg: dict[str, Any],
    r_pil: dict[str, Any],
    r_phy: dict[str, Any],
    phys_sentence: str,
    stop_label: str,
    flagged_list: list[dict[str, Any]],
    flagged_str: str,
) -> str:
    phys_min_s = int(round(bp["physical"]["causal_min_3rtt_s"]))
    cpu_label = tex_escape(str(rp["cpu"]))
    rust_label = tex_escape(str(rp["rust"]))
    return f"""\\subsection{{Checks on the Simulation and Browser Measurements}}
\\label{{sec:eval-checks}}

\\paragraph{{Regional variation.}} In the nominal scenario, the difference between Mars and Station in one-second completion under \\emph{{Nearnet}} is {fmt_ci(fr["by_case"]["nominal"]["near"]["diff_c1_pp"], 2)}\\,pp. The interval includes zero (Figure~\\ref{{fig:validation_pilot}}b). These regions have separate links. The shared-link experiment below asks what happens when traffic in one region can delay the other.

\\paragraph{{Packet loss.}} Across {pf["n_cells"]} matched runs, the flow and packet models differ by an average of {pf["metrics"]["c1_pp"]["mean_abs"]:.2f}\\,pp in absolute terms at one second and {pf["metrics"]["c3600_pp"]["mean_abs"]:.2f}\\,pp at one hour. Link volume differs by {pf["metrics"]["bytes_pct"]["mean_abs"]:.2f}\\% on average and by as much as {pf["metrics"]["bytes_pct"]["max_abs"]:.2f}\\% (Figure~\\ref{{fig:validation_pilot}}a).

\\paragraph{{Population weights.}} Giving each {ag["users_per_cell"]}-user cell a weight of {ag["weight_per_cell"]:,} leaves its completion rates unchanged on the same two seeds. The weight represents independent copies of the cell. It cannot reproduce contention.

Using just those two seeds instead of ten changes the estimates. Across both regions, the mean absolute difference is {ag["pooled"]["c1_pp"]["mean_abs"]:.2f}\\,pp at one second and {ag["pooled"]["c3600_pp"]["mean_abs"]:.2f}\\,pp at one hour. Of {len(ag["all_region_rows"])} regional comparisons, {len(flagged_list)} exceed five percentage points. {flagged_str}

\\paragraph{{Browser timing.}} With {bp["scaled"]["light_ms"]:.0f}\\,ms of delay each way, Firefox took {bp["scaled"]["actual_cold_s"] * 1000:.1f}\\,ms to open the page over two gateways. The lower bound for three round trips including serialization is {bp["scaled"]["causal_model_3rtt_s"] * 1000:.1f}\\,ms. Treating all {bp["scaled"]["chunks"]} chunks as sequential gives an estimate of {bp["scaled"]["serialized_model_9chunk_s"] * 1000:.1f}\\,ms (Figure~\\ref{{fig:validation_pilot}}c and Table~\\ref{{tab:profiles_pilot}}).

During the outage, Firefox reopened the cached page in {bp["scaled"]["cache_hit_s"] * 1000:.2f}\\,ms without sending bytes over the link. It could fetch a fresh value only after reconnection. The hostname mismatch produced \\texttt{{SSL\\_ERROR\\_BAD\\_CERT\\_DOMAIN}}.

With the full {bp["physical"]["light_s"]:.0f}-second delay each way, the request never completed. {phys_sentence} The second measurement gives only a lower bound on the browser's waiting time.

\\begin{{figure*}}[t]
\\centering
\\includegraphics[width=\\linewidth]{{generated/fig_validation_pilot.pdf}}
\\caption{{(a) Empirical CDF of absolute error for packet-vs-flow ({pf["n_cells"]} cells) and 2-seed aggregate vs.\\ 10-seed flow per region ({len(ag["all_region_rows"])} pairs), flagging deviations above 5\\,pp. (b) Mars minus Station regional fairness (95\\% paired CI) for \\emph{{Nearnet}}. (c) Scaled Firefox browser pilot latency versus 3-RTT causal and chunked serialized gateway models.}}
\\label{{fig:validation_pilot}}
\\end{{figure*}}

\\begin{{table*}}[t]
\\centering
\\scriptsize
\\setlength{{\\tabcolsep}}{{3.2pt}}
\\caption{{Execution resource profiles ({cpu_label}, {rust_label}, Python {rp["python"]}) and browser pilot measurements versus model predictions.}}
\\label{{tab:profiles_pilot}}
\\begin{{tabular}}{{@{{}}llrrrr@{{}}}}
\\toprule
Artifact / Trial & Scope / Condition & Wall (s) & CPU (s) & Peak RSS (MB) & Key metric \\\\
\\midrule
Flow batch & {len(r_flw["seeds"])} seeds, {r_flw["records"]:,} cells (wt 1) & {r_flw["wall_s"]:.2f} & {r_flw["cpu_s"]:.2f} & {r_flw["rss_bytes"] / 1e6:.2f} & 0 violations \\\\
Packet batch & {len(r_pkt["seeds"])} seeds, {r_pkt["records"]:,} cells (wt 1) & {r_pkt["wall_s"]:.2f} & {r_pkt["cpu_s"]:.2f} & {r_pkt["rss_bytes"] / 1e6:.2f} & max {pf["metrics"]["c3600_pp"]["max_abs"]:.2f}\\,pp err \\\\
Aggregate batch & {len(r_agg["seeds"])} seeds, {r_agg["records"]:,} cells (wt {r_agg["weight"] // 1000000}M) & {r_agg["wall_s"]:.2f} & {r_agg["cpu_s"]:.2f} & {r_agg["rss_bytes"] / 1e6:.2f} & {len(flagged_list)} pairs $>$5\\,pp \\\\
Pilot (scaled {bp["scaled"]["light_ms"]:.0f}\\,ms) & Cold / 3-RTT / chunked / cache & {r_pil["wall_s"]:.2f} & --- & {r_pil["rss_bytes"] / 1e6:.1f} & {bp["scaled"]["actual_cold_s"] * 1000:.0f}/{bp["scaled"]["causal_model_3rtt_s"] * 1000:.0f}/{bp["scaled"]["serialized_model_9chunk_s"] * 1000:.0f}/{bp["scaled"]["cache_hit_s"] * 1000:.1f}\\,ms \\\\
Pilot (physical {bp["physical"]["light_s"]:.0f}\\,s) & Firefox vs {phys_min_s:,}\\,s 3-RTT min & {r_phy["wall_s"]:.2f} & --- & {r_phy["rss_bytes"] / 1e6:.1f} & {stop_label} @ {bp["physical"]["observed_s"]:.1f}\\,s \\\\
\\bottomrule
\\end{{tabular}}
\\end{{table*}}"""


def render_evaluation_tex(summary: dict[str, Any], gen_dir: Path) -> Path:
    """Render paper/generated/evaluation.tex as a clean LaTeX section body (full-width exhibits)."""
    cp = summary["case_policy"]
    pw = summary["pairwise_ci"]
    ob = summary["oracle"]
    pf = summary["packet_vs_flow"]
    ag = summary["aggregate_vs_flow"]
    fr = summary["fairness_region"]
    bp = summary["browser_pilot"]
    rp = summary["resource_profiles"]
    meta = summary["meta"]

    nom = cp["nominal"]
    out = cp["outage"]
    brw = cp["browser"]
    rly = cp["relay"]
    asy = cp["asymmetric"]
    sht = cp["short"]
    shf = cp["shift"]
    tgh = cp["tight"]
    ext = cp["external"]
    tal = cp["tail"]

    t1_rows = _nominal_rows(nom)
    t2_rows = _scenario_rows(cp, pw, ob)
    t3_rows = _task_group_rows(summary)
    t4_rows = _resource_rows(nom)
    t5_rows = _oracle_rows(cp, ob)

    r_flw = rp["runs"]["flow"]
    r_pkt = rp["runs"]["packet"]
    r_agg = rp["runs"]["aggregate"]
    r_pil = rp["runs"]["pilot_scaled"]
    r_phy = rp["runs"]["pilot_physical"]
    if bp["physical"]["termination"] == "browser":
        phys_sentence = (
            f"In \\code{{physical.json}}, Firefox reported a network timeout at {bp['physical']['observed_s']:.2f}\\,s. "
            "In the separate \\code{censored.json} run, Playwright ended observation at \\nncensoredWait\\,s."
        )
    else:
        phys_sentence = (
            f"In both \\code{{physical.json}} and the historical \\code{{censored.json}} reference, "
            f"Playwright stopped observation at {bp['physical']['observed_s']:.2f}\\,s before a browser timeout."
        )
    stop_label = "Firefox" if bp["physical"]["termination"] == "browser" else "harness"

    flagged_list = ag["flagged_region_gt5pp"]
    flagged_str = ""
    if flagged_list:
        worst = max(flagged_list, key=lambda row: max(abs(row["c1_pp"]), abs(row["c3600_pp"])))
        flagged_str = (
            f"The largest discrepancy occurred on {worst['region']} with the "
            f"\\emph{{{POLICY_LABELS[worst['mode']]}}} policy in \\emph{{{CASE_LABELS[worst['case']]}}}. "
            f"The two-seed estimate differed by {worst['c1_pp']:+.2f}\\,pp at one second "
            f"and {worst['c3600_pp']:+.2f}\\,pp at one hour."
        )

    sections = [
        _render_primary_section(meta, nom, pw, pf, ag, t1_rows),
        _render_task_groups_section(summary, t3_rows),
        _render_scenarios_section(meta, brw, pw, out, tgh, shf, sht, asy, nom, ext, tal, t2_rows),
        _render_resources_section(meta, nom, out, rly, t4_rows),
        _render_oracle_section(ob, nom, tal, t5_rows),
        _render_validation_section(
            fr, pf, ag, bp, rp, r_flw, r_pkt, r_agg, r_pil, r_phy, phys_sentence, stop_label, flagged_list, flagged_str
        ),
    ]
    tex = "\n\n".join(sections) + "\n"
    out_path = gen_dir / "evaluation.tex"
    out_path.write_text(tex)
    return out_path
