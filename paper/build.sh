#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PAPER_DIR="$ROOT_DIR/paper"
OUT_DIR="$ROOT_DIR/output/pdf"

mkdir -p "$OUT_DIR"

# Keep paper-only builds independent of the simulation and plotting toolchain.
# Validate checked-in generated inputs using Python's standard library only so
# CI paper jobs do not need .venv, numpy, or matplotlib.
python3 "$ROOT_DIR/scripts/check_study.py"
python3 - "$ROOT_DIR" <<'VERIFY'
from __future__ import annotations

import hashlib
import json
import sys
import tempfile
from pathlib import Path

root = Path(sys.argv[1])
sys.path.insert(0, str(root / "lab"))
from evidence import render_evidence

GENERATED_INPUTS = (
    "paper/generated/evidence.tex",
    "paper/generated/evaluation.tex",
    "paper/generated/fig_primary_cdf.pdf",
    "paper/generated/fig_resources_breakeven.pdf",
    "paper/generated/fig_scenarios_tradeoff.pdf",
    "paper/generated/fig_task_groups_ablations.pdf",
    "paper/generated/fig_validation_pilot.pdf",
)

with tempfile.TemporaryDirectory() as temp:
    generated, = render_evidence(root, Path(temp))
    if generated.read_bytes() != (root / "paper/generated/evidence.tex").read_bytes():
        raise SystemExit("Stale paper evidence. Regenerate with make analyze.")

for rel in GENERATED_INPUTS:
    path = root / rel
    if not path.is_file() or path.stat().st_size == 0:
        raise SystemExit(f"Missing or empty generated paper input: {rel}. Regenerate with make analyze.")

summary_path = root / "results/summary.json"
if not summary_path.is_file():
    raise SystemExit("Missing results/summary.json. Regenerate with make analyze.")
try:
    summary = json.loads(summary_path.read_text(encoding="utf-8"))
except json.JSONDecodeError as exc:
    raise SystemExit(f"Invalid results/summary.json: {exc}")
outputs = summary.get("provenance", {}).get("outputs", {})
if not isinstance(outputs, dict):
    raise SystemExit("results/summary.json missing provenance.outputs manifest hashes.")
for rel in GENERATED_INPUTS:
    expected = outputs.get(rel)
    if not isinstance(expected, str):
        raise SystemExit(f"results/summary.json has no provenance hash for {rel}. Regenerate with make analyze.")
    actual = hashlib.sha256((root / rel).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(
            f"Stale generated paper input: {rel} (disk {actual[:12]} != manifest {expected[:12]}). "
            "Regenerate with make analyze."
        )
VERIFY

cd "$PAPER_DIR"
latexmk -pdf -interaction=nonstopmode -halt-on-error -file-line-error main.tex
if grep -Eq 'There were undefined references|Citation .* undefined|Reference .* undefined|Overfull .[hv]box' main.log; then
  echo "Check main.log for unresolved references or overflowing content." >&2
  exit 1
fi
cp "$PAPER_DIR/main.pdf" "$OUT_DIR/nearnet.pdf"
python3 "$ROOT_DIR/scripts/paper_digest.py" --write
echo "Built $OUT_DIR/nearnet.pdf"
