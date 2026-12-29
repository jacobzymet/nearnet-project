"""CLI runner for analysis generation and deterministic --check verification."""

from __future__ import annotations

import argparse
import json
import sys
import tempfile
from pathlib import Path
from typing import Any

from evidence import (
    DEFAULT_MANIFEST_NAMES,
    check_manifest_provenance,
    check_paper_and_doc_sync,
    check_recorded_inputs,
    render_evidence,
)

from .constants import REPO_ROOT, TRACKED_INPUTS
from .csv_export import render_csvs
from .figures import render_figures
from .latex import render_evaluation_tex
from .metrics import analyze_raw
from .stats import sha256_file

# Archived probes retained as historical reference runs; their inputs are intentionally not current.
HISTORICAL_MANIFESTS = ("censored",)


def render_all(summary: dict[str, Any], results_dir: Path, gen_dir: Path) -> list[Path]:
    csv_paths = render_csvs(summary, results_dir)
    fig_paths = render_figures(summary, gen_dir)
    tex_path = render_evaluation_tex(summary, gen_dir)
    return csv_paths + fig_paths + [tex_path] + render_evidence(REPO_ROOT, gen_dir)


def run_default(*, publication: bool = False) -> int:
    prov_errors = check_manifest_provenance(REPO_ROOT)
    if prov_errors:
        for err in prov_errors:
            print(f"FAIL: {err}", file=sys.stderr)
        return 1
    summary = analyze_raw()
    results_dir = REPO_ROOT / "results"
    gen_dir = REPO_ROOT / "paper/generated"
    outputs = render_all(summary, results_dir, gen_dir)

    summary["provenance"]["outputs"] = {str(p.relative_to(REPO_ROOT)): sha256_file(p) for p in sorted(outputs)}
    summary_path = results_dir / "summary.json"
    summary_path.write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n")
    print(f"Wrote {summary_path.relative_to(REPO_ROOT)} and {len(outputs)} generated artifacts.")
    return 0


def run_check(*, publication: bool = False) -> int:
    errors: list[str] = []
    summary_path = REPO_ROOT / "results/summary.json"
    profiles_path = REPO_ROOT / "results/profiles.json"

    if not summary_path.exists():
        print("FAIL: results/summary.json is missing.", file=sys.stderr)
        return 1
    if not profiles_path.exists():
        print("FAIL: results/profiles.json is missing.", file=sys.stderr)
        return 1

    summary = json.loads(summary_path.read_text())
    profiles = json.loads(profiles_path.read_text())
    prov = summary.get("provenance", {})

    # 1. Verify tracked input file digests match summary.json.
    for rel in TRACKED_INPUTS:
        p = REPO_ROOT / rel
        if not p.exists():
            errors.append(f"Missing tracked input: {rel}")
            continue
        actual = sha256_file(p)
        expected = prov.get("inputs", {}).get(rel)
        if actual != expected:
            errors.append(f"Stale summary: tracked input {rel} changed ({actual[:12]} != {str(expected)[:12]})")

    # 2. Verify raw_sha256 in summary.json matches results/profiles.json (works without tmp/).
    for fid in ("flow", "packet", "aggregate"):
        prof_sha = profiles.get(fid, {}).get("raw_sha256")
        sum_sha = prov.get("raw_sha256", {}).get(fid)
        if not prof_sha or prof_sha != sum_sha:
            errors.append(
                f"Raw digest mismatch vs results/profiles.json for {fid}: summary={sum_sha} profiles={prof_sha}"
            )
        raw_path = REPO_ROOT / "tmp" / f"{fid}.jsonl"
        if raw_path.exists():
            raw_actual = sha256_file(raw_path)
            if raw_actual != prof_sha:
                errors.append(f"Local raw file tmp/{fid}.jsonl disagrees with results/profiles.json")
        for f_rel, f_sha in profiles.get(fid, {}).get("inputs", {}).items():
            fp = REPO_ROOT / f_rel
            if fp.exists():
                cur_sha = sha256_file(fp)
                if cur_sha != f_sha:
                    errors.append(f"Stale profiles.json ({fid}): {f_rel} changed ({cur_sha[:12]} != {f_sha[:12]})")

    # 3. Verify critical numerical invariants in summary.json.
    if summary.get("meta", {}).get("total_violations_all_fidelities", -1) != 0:
        errors.append("Non-zero freshness/authority violations in summary.json")
    if summary.get("oracle", {}).get("mismatches", -1) != 0:
        errors.append("Oracle DP vs exhaustive mismatch recorded in summary.json")
    if summary.get("oracle", {}).get("verified_subproblems", 0) != 260:
        errors.append("Unexpected oracle verified_subproblems count")

    # 4. Verify recorded manifests against current source files, clean provenance, and reject absolute host paths.
    manifest_names = [name for name in DEFAULT_MANIFEST_NAMES if name not in HISTORICAL_MANIFESTS]
    errors.extend(check_recorded_inputs(REPO_ROOT, manifest_names))
    errors.extend(check_manifest_provenance(REPO_ROOT))
    if publication:
        errors.extend(check_paper_and_doc_sync(REPO_ROOT))

    # 5. Re-render all CSVs, PDFs, and evaluation.tex into a temp directory and verify byte-for-byte identity.
    expected_outputs = prov.get("outputs", {})
    if not expected_outputs:
        errors.append("No output digests recorded in summary.json")
    else:
        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            rebuilt = render_all(summary, td_path / "results", td_path / "paper/generated")
            rebuilt_map = {str(p.relative_to(td_path)): p for p in rebuilt}

            for rel, exp_sha in sorted(expected_outputs.items()):
                disk_path = REPO_ROOT / rel
                if not disk_path.exists():
                    errors.append(f"Missing generated artifact on disk: {rel}")
                    continue
                disk_sha = sha256_file(disk_path)
                if disk_sha != exp_sha:
                    errors.append(f"Stale artifact on disk: {rel} ({disk_sha[:12]} != summary {exp_sha[:12]})")
                if rel not in rebuilt_map:
                    errors.append(f"Artifact in summary not produced by render_all: {rel}")
                else:
                    rebuilt_sha = sha256_file(rebuilt_map[rel])
                    if rebuilt_sha != disk_sha:
                        errors.append(
                            f"Non-deterministic or stale artifact: {rel} (disk {disk_sha[:12]} != rebuilt {rebuilt_sha[:12]})"
                        )

            for rel in sorted(set(rebuilt_map.keys()) - set(expected_outputs.keys())):
                errors.append(f"Unrecorded artifact produced by render_all: {rel}")

    if errors:
        for e in errors:
            print(f"FAIL: {e}", file=sys.stderr)
        return 1

    print(
        f"OK: verified {len(TRACKED_INPUTS)} summary inputs, {len(manifest_names)} recorded manifests "
        f"(historical excluded: {', '.join(HISTORICAL_MANIFESTS)}), "
        f"3 raw digests from results/profiles.json, oracle "
        f"({summary['oracle']['verified_subproblems']} exhaustive checks), and "
        f"{len(expected_outputs)} deterministic outputs byte-for-byte."
    )
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Nearnet study analysis and verification.")
    parser.add_argument(
        "--check",
        action="store_true",
        help="Verify results/summary.json and generated artifacts without requiring tmp/ raw runs.",
    )
    parser.add_argument(
        "--publication",
        action="store_true",
        help="Enforce strict publication provenance (clean active manifests, plus paper/doc sync).",
    )
    args = parser.parse_args()
    return run_check(publication=args.publication) if args.check else run_default(publication=args.publication)
