"""Nearnet reproducible analysis and artifact generation package."""

from .constants import (
    ABLATION_POLICIES,
    CASE_LABELS,
    CASE_ORDER,
    COLORS,
    CORE_POLICIES,
    GROUP_ORDER,
    MASK64,
    POLICY_LABELS,
    POLICY_ORDER,
    REPO_ROOT,
    T_CRIT_95,
    TRACKED_INPUTS,
)
from .csv_export import render_csvs, write_csv
from .figures import render_figures, save_pdf
from .latex import fmt_be, fmt_ci, fmt_lat, render_evaluation_tex, tex_escape
from .metrics import analyze_raw, extract_cell_summary
from .runner import main, render_all, run_check, run_default
from .stats import (
    compute_oracle,
    emp_quantile_inf,
    generate_tasks,
    knapsack_dp,
    knapsack_exhaustive,
    make_cdf_grid,
    mix64,
    obj_size,
    paired_t_ci,
    sha256_file,
)

__all__ = [
    "ABLATION_POLICIES",
    "CASE_LABELS",
    "CASE_ORDER",
    "COLORS",
    "CORE_POLICIES",
    "GROUP_ORDER",
    "MASK64",
    "POLICY_LABELS",
    "POLICY_ORDER",
    "REPO_ROOT",
    "T_CRIT_95",
    "TRACKED_INPUTS",
    "analyze_raw",
    "compute_oracle",
    "emp_quantile_inf",
    "extract_cell_summary",
    "fmt_be",
    "fmt_ci",
    "fmt_lat",
    "generate_tasks",
    "knapsack_dp",
    "knapsack_exhaustive",
    "main",
    "make_cdf_grid",
    "mix64",
    "obj_size",
    "paired_t_ci",
    "render_all",
    "render_csvs",
    "render_evaluation_tex",
    "render_figures",
    "run_check",
    "run_default",
    "save_pdf",
    "sha256_file",
    "tex_escape",
    "write_csv",
]
