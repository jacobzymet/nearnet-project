#!/usr/bin/env bash
# Generated results, figures, PDFs, and synced doc summaries change between stages of a full run.
# Delegate to lab/_shared/paths.py so preflight and manifest git_dirty share one definition.
set -euo pipefail
cd "$(dirname "$0")/.."
git rev-parse --verify HEAD >/dev/null
python3 - <<'PY'
import sys
from pathlib import Path

sys.path.insert(0, str(Path.cwd() / "lab"))
from _shared.paths import dirty_recording_inputs

changes = dirty_recording_inputs(Path.cwd())
if changes:
    print("Recording stopped. Commit or set aside these input changes first:", file=sys.stderr)
    print(changes, file=sys.stderr)
    raise SystemExit(1)
PY
