"""Shared constants, framing, TLS, and subprocess helpers for vector generation."""

from __future__ import annotations

import contextlib
import json
import socket
import subprocess
import threading
from pathlib import Path
from typing import Any

from _shared import (
    REPO_ROOT,
    connect_loopback_mtls,
    encode_wire_frame,
    mtls_client_context,
    read_wire_frame,
    terminate_process,
)
from _shared.tls import generate_ec_leaf_certificate

VECTORS_PATH = REPO_ROOT / "data" / "vectors.json"

BIN_GATE = REPO_ROOT / "target" / "debug" / "gate"
BIN_PEER = REPO_ROOT / "target" / "debug" / "peer"
BIN_VAULT = REPO_ROOT / "target" / "debug" / "vault"

BUNDLE_DOMAIN = b"nearnet-bundle-v1\x00"
REVOCATION_DOMAIN = b"nearnet-revocation-v1\x00"

TEST_PUB_KEY_COMMENT = "Test-only Ed25519 keypairs for Nearnet v0.1 interoperability vectors"

# Stable fixed timestamps for deterministic federation wire frames (valid 2018..2033
# with peer max_ttl_s = 500_000_000).
TS_FED_CREATED = 1_750_000_000
TS_FED_VALID_EXP = 2_000_000_000
TS_FED_EXPIRED = 1_000_000_000
TS_FED_EXCESSIVE_TTL = 3_500_000_000
FED_MAX_TTL_S = 500_000_000


def ensure_binaries() -> None:
    missing = [b for b in (BIN_GATE, BIN_PEER, BIN_VAULT) if not b.exists()]
    if missing:
        subprocess.run(["cargo", "build", "--bins"], cwd=REPO_ROOT, check=True, capture_output=True)


def encode_fed_frame(obj: dict[str, Any]) -> bytes:
    """Encode a federation frame as 4-byte big-endian length + compact UTF-8 JSON."""
    return encode_wire_frame(obj, compact=True)


def read_fed_frame(sock: socket.socket) -> tuple[bytes, dict[str, Any]]:
    """Read a length-prefixed federation JSON frame and its raw bytes."""
    return read_wire_frame(sock)


def gen_self_signed_cert(dirpath: Path, cn: str) -> tuple[Path, Path]:
    cert = dirpath / f"{cn}.pem"
    key = dirpath / f"{cn}.key"
    generate_ec_leaf_certificate(cert, key, common_name=cn, days=2)
    return cert, key


def start_peer(stack: contextlib.ExitStack, node_dir: Path) -> tuple[subprocess.Popen[str], dict[str, Any]]:
    proc = subprocess.Popen(
        [str(BIN_PEER), "run", str(node_dir)], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True
    )
    stack.callback(terminate_process, proc, close_pipes=True)
    stdout = proc.stdout
    if stdout is None:
        terminate_process(proc, close_pipes=True)
        raise RuntimeError(f"peer in {node_dir} has no stdout pipe")
    line = stdout.readline().strip()
    if not line:
        err = proc.stderr.read() if proc.stderr else ""
        terminate_process(proc, close_pipes=True)
        raise RuntimeError(f"peer failed to start in {node_dir}: {err}")
    return proc, json.loads(line)


def peer_ctl(ctl_addr: str, cmd: dict[str, Any]) -> dict[str, Any]:
    out = subprocess.check_output([str(BIN_PEER), "ctl", ctl_addr, json.dumps(cmd)], text=True, timeout=5)
    return json.loads(out)


def connect_mtls_peer(fed_addr: str, client_cert: Path, client_key: Path, server_cert: Path) -> Any:
    ctx = mtls_client_context(client_cert, client_key, ca_file=server_cert)
    return connect_loopback_mtls(fed_addr, ctx, timeout=5.0)


def run_vault_cli(args: list[str], stdin_obj: dict[str, Any] | None = None) -> tuple[int, dict[str, Any]]:
    stdin_data = json.dumps(stdin_obj) if stdin_obj is not None else None
    res = subprocess.run([str(BIN_VAULT), *args], input=stdin_data, text=True, capture_output=True, timeout=5)
    raw = res.stdout.strip() if res.returncode == 0 else res.stderr.strip()
    return res.returncode, json.loads(raw)


def start_echo_server(stack: contextlib.ExitStack) -> tuple[str, int]:
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", 0))
    srv.listen(8)
    srv.settimeout(0.2)
    stop_ev = threading.Event()

    def _serve() -> None:
        while not stop_ev.is_set():
            try:
                conn, _ = srv.accept()
            except TimeoutError:
                continue
            except OSError:
                break

            def _handle(c: socket.socket) -> None:
                with c:
                    c.settimeout(3)
                    try:
                        data = c.recv(4096)
                        if data:
                            c.sendall(b"ECHO:" + data)
                    except OSError:
                        pass

            threading.Thread(target=_handle, args=(conn,), daemon=True).start()

    threading.Thread(target=_serve, daemon=True).start()
    stack.callback(srv.close)
    stack.callback(stop_ev.set)
    host, port = srv.getsockname()
    return host, port


def start_gate(stack: contextlib.ExitStack, folder: Path, routes: dict[str, Any]) -> tuple[subprocess.Popen[str], str]:
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "routes").write_text(json.dumps(routes))
    proc = subprocess.Popen(
        [str(BIN_GATE), "127.0.0.1:0", str(folder)], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True
    )
    stack.callback(terminate_process, proc, close_pipes=True)
    stdout = proc.stdout
    if stdout is None:
        terminate_process(proc, close_pipes=True)
        raise RuntimeError(f"gate in {folder} has no stdout pipe")
    addr = stdout.readline().strip()
    if not addr:
        err = proc.stderr.read() if proc.stderr else ""
        terminate_process(proc, close_pipes=True)
        raise RuntimeError(f"gate failed to start: {err}")
    return proc, addr


def normalize_dynamic_fields(obj: Any) -> Any:
    """Normalize only non-deterministic runtime timestamps/ephemeral ports if present."""
    if isinstance(obj, dict):
        return {
            k: ("<normalized>" if k in ("fed_addr", "ctl_addr", "utc") else normalize_dynamic_fields(v))
            for k, v in obj.items()
        }
    if isinstance(obj, list):
        return [normalize_dynamic_fields(v) for v in obj]
    return obj
