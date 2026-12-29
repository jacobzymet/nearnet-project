"""Run a JSON-producing probe and bind its output to its inputs."""

from __future__ import annotations

import json
import platform
import resource
import sys
import time
from collections.abc import Sequence
from typing import Any

from _shared import (
    DEFAULT_CMD_TIMEOUT_S,
    PROBE_TIMEOUT_S,
    REPO_ROOT,
    run_cmd,
    sanitize_command,
    sha256_file,
    source_dirty,
    with_shared_lab_inputs,
)
from _shared.inputs import rust_inputs


def output(*cmd: str, timeout: float = DEFAULT_CMD_TIMEOUT_S) -> str:
    """Run a command from the repository root and return stripped stdout."""
    return run_cmd(cmd, cwd=REPO_ROOT, timeout=timeout)


def manifest(cmd: Sequence[str], files: Sequence[str]) -> dict[str, Any]:
    """Build a manifest binding a command to clean inputs and input hashes."""
    input_files = with_shared_lab_inputs(list(files))
    return {
        "command": sanitize_command(list(cmd), REPO_ROOT),
        "git_dirty": source_dirty(),
        "platform": platform.platform(),
        "cpu": (output("sysctl", "-n", "machdep.cpu.brand_string") if sys.platform == "darwin" else platform.machine()),
        "python": platform.python_version(),
        "rust": output("rustc", "-V"),
        "inputs": {name: sha256_file(REPO_ROOT / name) for name in input_files},
        "utc": time.strftime("%FT%TZ", time.gmtime()),
        "units": "SI s, bytes, bit/s, J unless suffixed; RSS bytes",
        "seed": None,
    }


def main(argv: Sequence[str] | None = None) -> int:
    """Run the named probe and write its manifest to results/<name>.json."""
    args = list(sys.argv[1:] if argv is None else argv)
    if len(args) != 1 or args[0] not in ("pilot", "physical"):
        raise SystemExit("usage: lab/record.py <pilot|physical>")
    name = args[0]
    cmd = [sys.executable, "lab/pilot.py"]
    if name == "physical":
        cmd.append("--physical")
    inputs = [*rust_inputs("gate"), "lab/pilot.py", "lab/record.py", "requirements.txt"]
    run = manifest(cmd, inputs)
    start = time.monotonic()
    run["data"] = json.loads(output(*cmd, timeout=PROBE_TIMEOUT_S))
    run["elapsed_s"] = time.monotonic() - start
    run["max_child_rss"] = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss * (
        1 if sys.platform == "darwin" else 1024
    )
    path = REPO_ROOT / "results" / f"{name}.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(run, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
