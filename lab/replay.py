"""Compare observable peer states, without equating loopback and virtual durations."""

from __future__ import annotations

import argparse
import contextlib
import json
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

import federation as fed
from _shared import REPO_ROOT, display_path, require, sha256_file
from _shared.inputs import rust_inputs, sorted_repo_glob
from record import manifest

ITEMS = [
    ("item-valid", "mars.ops/telemetry", 600, "batch-01:sample=610"),
    ("item-persist", "mars.ops/catalog", 600, "batch-01:catalog=v1"),
    ("item-short-lease", "mars.ops/ephemeral", 3, "ephemeral-token-3s"),
    ("item-acl-conflict", "mars.restricted/audit", 600, "restricted-audit-entry"),
]


def compare(root: Path, stack: contextlib.ExitStack, checkpoints: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Run the live two-peer sequence and compare it at each recorded checkpoint."""
    a, b = [fed.PeerProcess("mars-" + name, root / name) for name in ("alpha", "beta")]
    for node in (a, b):
        node.start(stack)
    ops = ["mars.ops/*"]
    fed.connect_bidirectional(a, b, a_export=ops + ["mars.restricted/*"], a_import=ops, b_export=ops, b_import=ops)
    start = time.monotonic()
    samples: list[dict[str, Any]] = []

    def queued() -> int:
        return a.ctl({"cmd": "status"})["queues"][b.node_id]["items"]

    def get(peer: fed.PeerProcess, item: str) -> dict[str, Any]:
        return peer.ctl({"cmd": "get", "id": item})

    def check(probes: dict[str, Any] | None = None) -> None:
        expected = checkpoints[len(samples)]
        state: dict[str, Any] = {"queue": queued(), "probes": probes or {}}
        require(
            state["queue"] == expected["alpha"]["queue_items"],
            f"queue mismatch: {state['queue']} != {expected['alpha']['queue_items']}",
        )
        require(state["probes"] == expected["probes"], f"probe mismatch: {state['probes']} != {expected['probes']}")
        for key, node in [("alpha", a), ("beta", b)]:
            want = expected[key]["items_status"]
            seen = {item: get(node, item) for item in want}
            state[key] = {item: entry["status"] for item, entry in seen.items()}
            require(state[key] == want, (key, state[key], want))
            for item, payload in expected[key]["active_payloads"].items():
                require(seen[item]["item"]["payload"] == payload, f"{key}/{item} payload mismatch")
        samples.append(
            dict(
                phase=expected["phase"],
                live_s=time.monotonic() - start,
                virtual_us=expected["virtual_time_us"],
                observed=state,
            )
        )

    for x, y in ((a, b), (b, a)):
        require(x.ctl({"cmd": "partition", "peer_id": y.node_id})["ok"], "partition failed")
    frames: dict[str, dict[str, Any]] = {}
    # Publish the 3-second short-lease item last, just after a wall-clock second boundary, so the
    # pre-expiry checkpoint has nearly the full 3 s window even under scheduler jitter.
    for idx in (0, 1, 3, 2):
        item, route, ttl, payload = ITEMS[idx]
        if item == "item-short-lease":
            time.sleep(1.02 - (time.time() % 1.0))
        require(
            a.ctl({"cmd": "publish", "id": item, "route": route, "ttl_s": ttl, "payload": payload})["ok"],
            f"publish failed for {item}",
        )
        frames[item] = dict(get(a, item)["item"], type="publish")
    check()
    time.sleep(5)
    check()
    for x, y in ((b, a), (a, b)):
        require(x.ctl({"cmd": "heal", "peer_id": y.node_id})["ok"], "heal failed")
    require(fed.wait_until(lambda: queued() == 0), "peer queue did not drain after heal")
    require(b.ctl({"cmd": "status"})["metrics"]["acl_denied"] == 1, "expected one ACL denial during partition drain")
    check()
    require(
        a.ctl({"cmd": "withdraw", "id": ITEMS[0][0], "route": ITEMS[0][1], "reason": "retired"})["ok"],
        "withdraw failed",
    )
    require(fed.wait_until(lambda: queued() == 0), "peer queue did not drain after withdraw")
    check()
    b.stop()
    b.start(stack)
    with fed.mtls_connect(b.fed_addr, b.cert_der, a.cert_path, a.key_path) as wire:
        fed.wire_send_frame(wire, {"type": "hello", "version": 1, "node_id": a.node_id})
        require(fed.wire_recv_frame(wire)["type"] == "hello_ack", "expected hello_ack")

        def reject(frame: dict[str, Any]) -> str:
            fed.wire_send_frame(wire, frame)
            reply = fed.wire_recv_frame(wire)
            require(
                reply["type"] == "nack" and reply["id"] == frame["id"], f"expected nack for {frame['id']}, got {reply}"
            )
            return str(reply["code"])

        check(
            {
                "stale_" + name + "_replay_nack": reject(frames[item[0]])
                for name, item in zip(("withdrawn", "duplicate", "expired"), ITEMS, strict=False)
            }
        )
        check(
            {
                "import_acl_conflict_nack": reject(
                    dict(frames[ITEMS[3][0]], id="item-acl-probe", route="mars.restricted/probe", seq=98)
                )
            }
        )
    return samples


def resolve_replay_binary(root: Path = REPO_ROOT, profile: str = "debug") -> Path:
    """Select the requested Cargo profile binary explicitly so debug runs never pick stale release code."""
    if profile not in ("debug", "release"):
        raise ValueError(f"Unsupported replay profile: {profile}")
    candidate = root / "target" / profile / "replay"
    if not candidate.is_file():
        build_hint = (
            "cargo build --locked --release --bin replay"
            if profile == "release"
            else "cargo build --locked --bin replay"
        )
        raise FileNotFoundError(f"Missing {profile} replay binary at {candidate}. Run `{build_hint}` first.")
    return candidate


def main(argv: list[str] | None = None) -> int:
    """Run virtual and live replay comparisons, optionally without writing results."""
    parser = argparse.ArgumentParser(description="Run the Nearnet replay comparison suite.")
    parser.add_argument("--no-write", action="store_true", help="Do not write results/replay.json")
    parser.add_argument(
        "--profile",
        choices=("debug", "release"),
        default="debug",
        help="Cargo profile to execute for target/<profile>/replay (default: debug, matching target/debug/peer).",
    )
    args = parser.parse_args(argv)

    files = [
        *rust_inputs("peer", "replay"),
        "lab/replay.py",
        "lab/federation.py",
        "lab/record.py",
        *sorted_repo_glob("lab/fed_suite/*.py"),
    ]
    replay_bin = resolve_replay_binary(REPO_ROOT, args.profile)
    peer_bin = fed.PEER_BIN
    if not peer_bin.is_file():
        raise FileNotFoundError(f"Missing live peer binary at {peer_bin}. Run `cargo build --locked --bin peer` first.")
    cmd = [sys.executable, "lab/replay.py", "--profile", args.profile]
    if args.no_write:
        cmd.append("--no-write")
    run = manifest(cmd, files)
    run["seed"] = 20261223
    run["binary"] = {
        "path": display_path(replay_bin, REPO_ROOT),
        "sha256": sha256_file(replay_bin),
        "profile": args.profile,
    }
    run["peer_binary"] = {"path": display_path(peer_bin, REPO_ROOT), "sha256": sha256_file(peer_bin)}
    virtual = json.loads(subprocess.check_output([str(replay_bin)], text=True, timeout=30))
    require(virtual["packet_event"]["passed"], "virtual packet event check failed")
    require(virtual["federation"]["contact_blocked_returned_none"], "virtual contact-blocked check failed")
    with tempfile.TemporaryDirectory() as folder, contextlib.ExitStack() as stack:
        run["matches"] = compare(Path(folder), stack, virtual["federation"]["checkpoints"])
    run["virtual"] = virtual
    run["all_passed"] = len(run["matches"]) == 6
    require(run["all_passed"], f"expected 6 replay matches, got {len(run['matches'])}")
    if not args.no_write:
        out_path = REPO_ROOT / "results" / "replay.json"
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(run, indent=2) + "\n")
    print(
        f"Six live and virtual checkpoints agree ({args.profile} replay). Packet conservation and loss checks passed."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
