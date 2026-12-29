"""Constants, palettes, tracked provenance inputs, and matplotlib setup."""

from __future__ import annotations

import os

from _shared import REPO_ROOT, shared_lab_inputs

# Deterministic PDF generation across runs and environments.
os.environ.setdefault("SOURCE_DATE_EPOCH", "1704067200")
os.environ.setdefault("MPLBACKEND", "Agg")

import matplotlib as mpl

mpl.rcParams.update(
    {
        "font.family": "DejaVu Sans",
        "font.size": 8.0,
        "axes.titlesize": 8.5,
        "axes.labelsize": 8.0,
        "xtick.labelsize": 7.2,
        "ytick.labelsize": 7.2,
        "legend.fontsize": 7.0,
        "axes.linewidth": 0.7,
        "grid.linewidth": 0.45,
        "grid.alpha": 0.35,
        "lines.linewidth": 1.4,
        "pdf.fonttype": 42,
        "ps.fonttype": 42,
        "svg.hashsalt": "nearnet",
        "figure.dpi": 300,
        "savefig.dpi": 300,
    }
)


CASE_ORDER = [
    "nominal",
    "browser",
    "close",
    "cold",
    "shift",
    "outage",
    "relay",
    "asymmetric",
    "short",
    "tail",
    "tight",
    "rare",
    "external",
]

CASE_LABELS = {
    "nominal": "Nominal",
    "browser": "Browser (30 s)",
    "close": "Close (182 s)",
    "cold": "Cold start",
    "shift": "Interest shift",
    "outage": "Outage (8 h)",
    "relay": "Relay (16.7 h)",
    "asymmetric": "Asym. + weather",
    "short": "Short TTL (10 m)",
    "tail": "Uniform tail",
    "tight": "Tight cap",
    "rare": "High loss",
    "external": "External ranks",
}

POLICY_ORDER = [
    "local",
    "direct",
    "durable",
    "cache",
    "predict",
    "popular",
    "near",
    "no_delta",
    "no_index",
    "no_dedup",
    "no_refresh",
    "no_adapt",
]

CORE_POLICIES = ["local", "direct", "durable", "cache", "predict", "popular", "near"]
ABLATION_POLICIES = ["no_delta", "no_index", "no_dedup", "no_refresh", "no_adapt"]
MIRROR_POLICIES = frozenset({"popular", "near", "no_delta", "no_index", "no_dedup", "no_refresh", "no_adapt"})

POLICY_LABELS = {
    "local": "Local (ref.)",
    "direct": "Direct",
    "durable": "Durable",
    "cache": "HTTP cache",
    "predict": "Predict",
    "popular": "Static pop.",
    "near": "Nearnet",
    "no_delta": "No delta",
    "no_index": "No index",
    "no_dedup": "No dedup",
    "no_refresh": "No refresh",
    "no_adapt": "No adapt",
}

# Okabe-Ito colorblind-safe palette.
COLORS = {
    "local": "#333333",
    "direct": "#7F7F7F",
    "durable": "#56B4E9",
    "cache": "#E69F00",
    "predict": "#CC79A7",
    "popular": "#009E73",
    "near": "#0072B2",
    "no_delta": "#D55E00",
    "no_index": "#8C564B",
    "no_dedup": "#999999",
    "no_refresh": "#B22222",
    "no_adapt": "#4B0082",
    "oracle": "#D55E00",
}

GROUP_ORDER = ["read", "search", "private", "write", "async", "service"]

# Exact two-sided 95% Student-t critical values by degrees of freedom.
T_CRIT_95 = {
    1: 12.706204736432095,
    2: 4.302652729911275,
    3: 3.182446305284263,
    4: 2.7764451051977987,
    5: 2.5705818366147395,
    6: 2.4469118487916806,
    7: 2.3646242510102993,
    8: 2.3060041350333704,
    9: 2.2621571627409915,
    19: 2.093024054408263,
}

TRACKED_INPUTS = [
    "scenarios/study.json",
    "data/ranks.json",
    "results/profiles.json",
    "results/pilot.json",
    "results/physical.json",
    "results/censored.json",
    "lab/analyze.py",
    "lab/analysis/__init__.py",
    "lab/analysis/constants.py",
    "lab/analysis/csv_export.py",
    "lab/analysis/fidelity.py",
    "lab/analysis/figures.py",
    "lab/analysis/latex.py",
    "lab/analysis/metrics.py",
    "lab/analysis/runner.py",
    "lab/analysis/stats.py",
    "lab/evidence.py",
    *shared_lab_inputs(REPO_ROOT),
    "results/demo.json",
    "results/replay.json",
    "results/federation.json",
    "results/carriage.json",
    "results/failover.json",
    "results/trunk.json",
    "results/geometry.json",
]

MASK64 = (1 << 64) - 1
