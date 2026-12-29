"""Timing/arrival_us and gate CONNECT wire interoperability vectors."""

from __future__ import annotations

import contextlib
import socket
import subprocess
import tempfile
from pathlib import Path
from typing import Any

from .common import BIN_GATE, start_echo_server, start_gate


def build_timing_vectors() -> list[dict[str, Any]]:
    timing_cases = [
        {"name": "unit_serialization_plus_light", "light_us": 100, "rate_bps": 1000, "bytes": 125, "legs": 1},
        {"name": "ceiling_division_single_byte", "light_us": 0, "rate_bps": 3000000, "bytes": 1, "legs": 1},
        {"name": "pilot_default_3rtt_6legs", "light_us": 40000, "rate_bps": 100000000, "bytes": 4096, "legs": None},
        {"name": "search_plus_read_4rtt_8legs", "light_us": 40000, "rate_bps": 100000000, "bytes": 4096, "legs": 8},
        {"name": "mars_close_182s_3rtt", "light_us": 182000000, "rate_bps": 512000, "bytes": 8192, "legs": None},
    ]
    timing_vectors = []
    for tc in timing_cases:
        cmd = [str(BIN_GATE), "predict", str(tc["light_us"]), str(tc["rate_bps"]), str(tc["bytes"])]
        if tc["legs"] is not None:
            cmd.append(str(tc["legs"]))
        expected_us = int(subprocess.check_output(cmd, text=True).strip())
        timing_vectors.append({**tc, "expected_us": expected_us})
    return timing_vectors


def build_gate_vectors() -> list[dict[str, Any]]:
    gate_vectors: list[dict[str, Any]] = []
    with tempfile.TemporaryDirectory(prefix="nearnet-vec-gate-") as td, contextlib.ExitStack() as stack:
        root = Path(td)
        _, echo_port = start_echo_server(stack)
        earth_routes = {"earth.test:443": [f"127.0.0.1:{echo_port}", False, 0, 100_000_000]}
        _, earth_addr = start_gate(stack, root / "earth", earth_routes)
        mars_routes = {"earth.test:443": [earth_addr, True, 1000, 100_000_000]}
        _, mars_addr = start_gate(stack, root / "mars", mars_routes)
        m_host, m_port_s = mars_addr.rsplit(":", 1)
        m_port = int(m_port_s)

        req_ok = b"CONNECT earth.test:443 HTTP/1.1\r\nHost: earth.test:443\r\n\r\n"
        payload_tx = b"NEARNET-OPAQUE-TUNNEL-V1"
        with socket.create_connection((m_host, m_port), timeout=5) as s:
            s.settimeout(5)
            s.sendall(req_ok)
            resp_hdr = s.recv(4096)
            s.sendall(payload_tx)
            echo_rx = s.recv(4096)
        gate_vectors.append(
            {
                "name": "connect_allowed_chained_tunnel",
                "request_hex": req_ok.hex(),
                "expected_response_hex": resp_hdr.hex(),
                "expected_response_ascii": resp_hdr.decode("ascii"),
                "tunnel_tx_hex": payload_tx.hex(),
                "expected_tunnel_rx_hex": echo_rx.hex(),
                "expected_tunnel_rx_ascii": echo_rx.decode("ascii"),
                "chained": True,
                "down_marker": False,
            }
        )

        req_403 = b"CONNECT blocked.test:443 HTTP/1.1\r\nHost: blocked.test:443\r\n\r\n"
        with socket.create_connection((m_host, m_port), timeout=5) as s:
            s.settimeout(5)
            s.sendall(req_403)
            resp_403 = s.recv(4096)
        gate_vectors.append(
            {
                "name": "connect_denied_authority_403",
                "request_hex": req_403.hex(),
                "expected_response_hex": resp_403.hex(),
                "expected_response_ascii": resp_403.decode("ascii"),
                "chained": True,
                "down_marker": False,
            }
        )

        req_get = b"GET / HTTP/1.1\r\nHost: earth.test\r\n\r\n"
        with socket.create_connection((m_host, m_port), timeout=5) as s:
            s.settimeout(5)
            s.sendall(req_get)
            resp_get = s.recv(4096)
        gate_vectors.append(
            {
                "name": "non_connect_method_rejected_eof",
                "request_hex": req_get.hex(),
                "expected_response_hex": resp_get.hex(),
                "expect_eof": True,
                "chained": True,
                "down_marker": False,
            }
        )

        (root / "mars" / "down").touch()
        with socket.create_connection((m_host, m_port), timeout=5) as s:
            s.settimeout(5)
            s.sendall(req_ok)
            resp_down = s.recv(4096)
        gate_vectors.append(
            {
                "name": "connect_blocked_during_down_marker",
                "request_hex": req_ok.hex(),
                "expected_response_hex": resp_down.hex(),
                "expect_eof": True,
                "chained": True,
                "down_marker": True,
            }
        )
    return gate_vectors
