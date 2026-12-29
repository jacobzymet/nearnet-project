"""Federation malformed-input robustness scenario."""

from __future__ import annotations

import contextlib
import socket
import struct
import time
from pathlib import Path
from typing import Any

from _shared import require, wait_until

from .harness import PROTOCOL_VERSION, PeerProcess, publish_frame, wire_recv_frame, wire_send_frame


def scenario_malformed_input(root: Path, stack: contextlib.ExitStack) -> dict[str, Any]:
    target = PeerProcess("mal-target", root / "mal-target")
    probe = PeerProcess("mal-probe", root / "mal-probe")
    target.start(stack)
    target.add_peer("mal-probe", None, [probe.cert_path], ["mars.ok/*"], [])
    require(target.ctl({"cmd": "reload"})["ok"])

    base = target.metrics()
    host, port_s = target.fed_addr.rsplit(":", 1)
    rejected_cases: dict[str, str] = {}

    # 1. Raw non-TLS garbage bytes on mTLS socket.
    with socket.create_connection((host, int(port_s)), timeout=2) as raw:
        raw.sendall(b"GET / HTTP/1.1\r\nHost: bad\r\n\r\n")
        raw.settimeout(1.0)
        try:
            raw.recv(1024)
        except OSError:
            pass
    rejected_cases["raw_non_tls_garbage"] = "tls_rejected"

    # Send each malformed frame on a fresh connection.
    bad = b"{not-valid-json"
    for label, frame_bytes in (
        ("oversized_frame_header", struct.pack(">I", 10_000_000)),
        ("zero_length_frame", struct.pack(">I", 0)),
        ("invalid_json", struct.pack(">I", len(bad)) + bad),
    ):
        with probe.connect_to(target) as s:
            s.sendall(frame_bytes)
            resp = wire_recv_frame(s)
            require(resp["type"] == "error" and resp["code"] == "malformed_frame", label)
            rejected_cases[label] = resp["code"]

    # 5. Truncated body (EOF mid-frame).
    with probe.connect_to(target) as s:
        s.sendall(struct.pack(">I", 100) + b"short")
        s.shutdown(socket.SHUT_WR)
        try:
            resp = wire_recv_frame(s)
            rejected_cases["truncated_frame"] = resp.get("code", "closed")
        except (EOFError, OSError):
            rejected_cases["truncated_frame"] = "closed"

    # 6. Unsupported protocol version in Hello.
    with probe.connect_to(target) as s:
        wire_send_frame(s, {"type": "hello", "version": 99, "node_id": "mal-probe"})
        resp = wire_recv_frame(s)
        require(resp["type"] == "error" and resp["code"] == "unsupported_version")
        rejected_cases["unsupported_version"] = resp["code"]

    # 7. Spoofed node_id in Hello (mismatch with mTLS client cert identity).
    with probe.connect_to(target) as s:
        wire_send_frame(s, {"type": "hello", "version": PROTOCOL_VERSION, "node_id": "spoofed-peer"})
        resp = wire_recv_frame(s)
        require(resp["type"] == "error" and resp["code"] == "identity_mismatch")
        rejected_cases["hello_identity_mismatch"] = resp["code"]

    # 8. Valid Hello followed by malformed Publish envelopes.
    now_s = int(time.time())
    with probe.connect_to(target) as s:
        wire_send_frame(s, {"type": "hello", "version": PROTOCOL_VERSION, "node_id": "mal-probe"})
        require(wire_recv_frame(s)["type"] == "hello_ack")

        for case_key, extra, expected_type, expected_code in [
            ("traversal_route", {"id": "bad-route-1", "route": "../etc/passwd", "seq": 1}, "nack", "invalid_envelope"),
            ("zero_hop_limit", {"id": "bad-hop-1", "hop_limit": 0, "seq": 2}, "nack", "invalid_envelope"),
            (
                "spoofed_path_sender",
                {"id": "bad-path-1", "origin": "other-node", "path": ["other-node"], "seq": 3},
                "nack",
                "identity_mismatch",
            ),
            (
                "unknown_json_field",
                {"id": "bad-extra-1", "seq": 4, "unexpected_field": 123},
                "error",
                "malformed_frame",
            ),
        ]:
            frame = {
                "type": "publish",
                "version": PROTOCOL_VERSION,
                "route": "mars.ok/a",
                "origin": "mal-probe",
                "classification": "public_export",
                "export_grant": True,
                "created_at": now_s,
                "expires_at": now_s + 300,
                "hop_limit": 2,
                "path": ["mal-probe"],
                "payload": "x",
                **extra,
            }
            wire_send_frame(s, frame)
            r = wire_recv_frame(s)
            require(r["type"] == expected_type and r["code"] == expected_code)
            rejected_cases[case_key] = r["code"]

    # Verify target remains completely healthy and accepts a valid Publish afterwards.
    with probe.connect_to(target) as s:
        wire_send_frame(s, {"type": "hello", "version": PROTOCOL_VERSION, "node_id": "mal-probe"})
        require(wire_recv_frame(s)["type"] == "hello_ack")
        wire_send_frame(
            s,
            publish_frame(
                "mal-probe",
                "post-attack-ok",
                "mars.ok/health",
                5,
                "healthy",
                created_at=now_s,
                expires_at=now_s + 300,
                hop_limit=2,
            ),
        )
        ack = wire_recv_frame(s)
        require(ack["type"] == "ack" and ack["id"] == "post-attack-ok")

    require(wait_until(lambda: target.metrics()["tls_rejected"] - base["tls_rejected"] >= 1))
    m = target.metrics()
    mal_delta = m["malformed_frames"] - base["malformed_frames"]
    tls_delta = m["tls_rejected"] - base["tls_rejected"]
    id_delta = m["identity_mismatches"] - base["identity_mismatches"]
    require(target.get("post-attack-ok")["found"])
    require(mal_delta >= 5)
    require(id_delta >= 2)

    return {
        "cases_verified": len(rejected_cases),
        "rejected_cases": rejected_cases,
        "server_healthy_after_attacks": True,
        "malformed_frames_delta": mal_delta,
        "tls_rejected_delta": tls_delta,
        "identity_mismatches_delta": id_delta,
    }
