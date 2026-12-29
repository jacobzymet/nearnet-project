"""Manifest builder and CLI runner for the carriage integration suite."""

from __future__ import annotations

import argparse
import contextlib
import json
import platform
import resource
import sys
import tempfile
import time
from collections.abc import Sequence
from pathlib import Path

from _shared import sanitize_command, sha256_file, source_dirty

from .harness import REPO_ROOT, RESULTS_PATH, cmd_output, ensure_binary, input_files
from .scenarios import run_suite


def build_manifest(command: list[str], data: dict, elapsed_s: float) -> dict:
    cpu = cmd_output("sysctl", "-n", "machdep.cpu.brand_string") if sys.platform == "darwin" else platform.machine()
    rss = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss * (1 if sys.platform == "darwin" else 1024)
    return {
        "command": sanitize_command(command, REPO_ROOT),
        "environment": {
            "platform": platform.platform(),
            "cpu": cpu,
            "python": platform.python_version(),
            "rust": cmd_output("rustc", "-V"),
            "openssl": cmd_output("openssl", "version"),
            "git_dirty": source_dirty(),
        },
        "inputs": {rel: sha256_file(REPO_ROOT / rel) for rel in input_files()},
        "utc": time.strftime("%FT%TZ", time.gmtime()),
        "units": "SI s, bytes, counts; RSS bytes",
        "seed": None,
        "elapsed_s": elapsed_s,
        "max_child_rss": rss,
        "data": data,
    }


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="lab/carriage.py", description="Run the Nearnet scheduled-carriage integration suite."
    )
    parser.add_argument(
        "--no-write", action="store_true", help="Run all scenarios without overwriting results/carriage.json."
    )
    return parser.parse_args(list(argv) if argv is not None else None)


def main(argv: Sequence[str] | None = None) -> None:
    raw_argv = list(sys.argv[1:] if argv is None else argv)
    args = parse_args(raw_argv)
    ensure_binary()
    start = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="nearnet-carriage-") as tmp, contextlib.ExitStack() as stack:
        data = run_suite(Path(tmp), stack)
    elapsed_s = time.monotonic() - start
    cmd = [sys.executable, "lab/carriage.py", *raw_argv]
    manifest = build_manifest(cmd, data, elapsed_s)
    rendered = json.dumps(manifest, indent=2) + "\n"
    if not args.no_write:
        RESULTS_PATH.parent.mkdir(parents=True, exist_ok=True)
        RESULTS_PATH.write_text(rendered)
    print(rendered, end="")
