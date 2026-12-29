"""Runner and evidence manifest builder for the federation suite."""

from __future__ import annotations

import argparse
import contextlib
import json
import platform
import sys
import tempfile
import time
from collections.abc import Sequence
from pathlib import Path
from typing import Any

from _shared import python_command, run_cmd, source_dirty

from .harness import (
    MAX_FRAME_BYTES,
    MAX_PAYLOAD_BYTES,
    PEER_BIN,
    PROTOCOL_VERSION,
    REPO_ROOT,
    RESULTS_PATH,
    collect_input_hashes,
)
from .scenarios_core import (
    scenario_fresh_mars_peering_during_earth_outage,
    scenario_independent_policies,
    scenario_unauthorized_route_denial,
)
from .scenarios_lifecycle import (
    scenario_credential_rotation,
    scenario_expiry_and_withdrawal,
    scenario_restart_and_bounded_queues,
)
from .scenarios_malformed import scenario_malformed_input
from .scenarios_resilience import (
    scenario_largest_operator_loss_and_multihop,
    scenario_physical_vs_protocol_connectivity,
    scenario_replay_and_partition,
)

SCENARIOS = [
    ("fresh_mars_peering_during_earth_outage", scenario_fresh_mars_peering_during_earth_outage),
    ("unauthorized_route_denial", scenario_unauthorized_route_denial),
    ("independent_policies", scenario_independent_policies),
    ("credential_rotation", scenario_credential_rotation),
    ("expiry_and_withdrawal", scenario_expiry_and_withdrawal),
    ("restart_and_bounded_queues", scenario_restart_and_bounded_queues),
    ("largest_operator_loss_and_multihop", scenario_largest_operator_loss_and_multihop),
    ("physical_vs_protocol_connectivity", scenario_physical_vs_protocol_connectivity),
    ("malformed_input", scenario_malformed_input),
    ("replay_and_partition", scenario_replay_and_partition),
]


def collect_environment() -> dict[str, str]:
    """Collect sanitized runtime metadata without user/host identifiers or keys."""
    return {
        "os": platform.system(),
        "arch": platform.machine(),
        "python_version": platform.python_version(),
        "rustc_version": run_cmd(["rustc", "--version"], cwd=REPO_ROOT),
        "openssl_version": run_cmd(["openssl", "version"], cwd=REPO_ROOT),
    }


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Run the Nearnet mTLS federation suite.")
    parser.add_argument("--no-write", action="store_true", help="Do not write results/federation.json")
    args = parser.parse_args(list(argv) if argv is not None else None)

    if not PEER_BIN.exists():
        print(f"error: binary not found at {PEER_BIN}; run `cargo build --bin peer` first", file=sys.stderr)
        return 2

    suite_start = time.monotonic()
    scenario_results: list[dict[str, Any]] = []
    passed = 0
    failed = 0

    for name, fn in SCENARIOS:
        t0 = time.monotonic()
        try:
            with tempfile.TemporaryDirectory(prefix="nnfed_") as tmp, contextlib.ExitStack() as stack:
                details = fn(Path(tmp), stack)
            elapsed = round(time.monotonic() - t0, 4)
            scenario_results.append({"name": name, "passed": True, "elapsed_s": elapsed, "details": details})
            passed += 1
            print(f"[PASS] {name} ({elapsed:.3f}s)", file=sys.stderr)
        except Exception as exc:
            elapsed = round(time.monotonic() - t0, 4)
            scenario_results.append(
                {"name": name, "passed": False, "elapsed_s": elapsed, "error": f"{type(exc).__name__}: {exc}"}
            )
            failed += 1
            print(f"[FAIL] {name} ({elapsed:.3f}s): {type(exc).__name__}: {exc}", file=sys.stderr)

    evidence = {
        "schema_version": 1,
        "git_dirty": source_dirty(),
        "seed": None,
        "command": f"{python_command(REPO_ROOT)} lab/federation.py",
        "input_hashes": collect_input_hashes(),
        "units": {
            "elapsed_s": "seconds",
            "duration_s": "seconds",
            "max_frame_bytes": "bytes",
            "max_payload_bytes": "bytes",
            "default_max_queue_bytes": "bytes",
            "default_max_queue_items": "items",
            "default_sync_interval_ms": "milliseconds",
            "io_timeout_ms": "milliseconds",
            "max_hops": "hops",
            "ttl_s": "seconds",
            "lost_fraction": "ratio",
        },
        "environment": collect_environment(),
        "config": {
            "protocol_version": PROTOCOL_VERSION,
            "transport": "tcp+mtls",
            "tls_version": "TLSv1.3",
            "tls_provider": "rustls-0.23-ring",
            "trust_model": "out-of-band-per-peer-pinned-leaf-der",
            "central_registry": False,
            "central_ca": False,
            "credential_algorithm": "ECDSA-P256",
            "max_frame_bytes": MAX_FRAME_BYTES,
            "max_payload_bytes": MAX_PAYLOAD_BYTES,
            "max_hops": 16,
            "default_max_queue_items": 64,
            "default_max_queue_bytes": 262_144,
            "default_sync_interval_ms": 60,
            "harness_sync_interval_ms": 40,
            "io_timeout_ms": 5_000,
        },
        "summary": {
            "total_scenarios": len(SCENARIOS),
            "passed": passed,
            "failed": failed,
            "all_passed": failed == 0,
            "duration_s": round(time.monotonic() - suite_start, 4),
        },
        "scenarios": scenario_results,
    }

    if not args.no_write:
        RESULTS_PATH.parent.mkdir(parents=True, exist_ok=True)
        RESULTS_PATH.write_text(json.dumps(evidence, indent=2) + "\n")
    print(json.dumps(evidence["summary"], indent=2))
    return 0 if failed == 0 else 1
