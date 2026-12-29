"""TLS identity generation, peer process handle, and mTLS wire helpers."""

from __future__ import annotations

import contextlib
import json
import socket
import ssl
import subprocess as sp
import threading
import time
from pathlib import Path
from typing import Any

from _shared import (
    REPO_ROOT,
    CheckError,
    connect_loopback_mtls,
    encode_wire_frame,
    mtls_client_context,
    read_wire_frame,
    require,
    sha256_file,
    shared_lab_inputs,
    terminate_process,
)
from _shared.inputs import rust_inputs, sorted_repo_glob
from _shared.tls import generate_ec_leaf_certificate

PEER_BIN = REPO_ROOT / "target" / "debug" / "peer"
RESULTS_PATH = REPO_ROOT / "results" / "federation.json"

PROTOCOL_VERSION = 1
MAX_FRAME_BYTES = 131_072
MAX_PAYLOAD_BYTES = 65_536


def collect_input_hashes() -> dict[str, str]:
    """Compute SHA-256 digests of federation source, harness, and lockfile inputs."""
    files = [*rust_inputs("peer"), "lab/federation.py", *sorted_repo_glob("lab/fed_suite/*.py"), *shared_lab_inputs()]
    return {rel: sha256_file(REPO_ROOT / rel) for rel in sorted(files)}


def gen_peer_cert(node_dir: Path, stem: str = "identity") -> tuple[Path, Path, bytes]:
    """Generate an independent self-signed ECDSA P-256 end-entity certificate."""
    cert_path = node_dir / f"{stem}.pem"
    key_path = node_dir / f"{stem}.key"
    generate_ec_leaf_certificate(
        cert_path,
        key_path,
        common_name="nearnet-peer",
        days=2,
        extensions=(
            "basicConstraints=critical,CA:FALSE",
            "keyUsage=critical,digitalSignature",
            "extendedKeyUsage=serverAuth,clientAuth",
        ),
    )
    der = ssl.PEM_cert_to_DER_cert(cert_path.read_text())
    return cert_path, key_path, der


class PeerProcess:
    def __init__(self, node_id: str, node_dir: Path) -> None:
        self.node_id = node_id
        self.dir = node_dir
        self.dir.mkdir(parents=True, exist_ok=True)
        self.cert_path, self.key_path, self.cert_der = gen_peer_cert(self.dir, "identity")
        self.stderr_log = self.dir / "stderr.log"
        self.proc: sp.Popen[str] | None = None
        self.fed_addr: str = ""
        self.ctl_addr: str = ""
        self.config: dict[str, Any] = {
            "node_id": node_id,
            "listen_addr": "127.0.0.1:0",
            "ctl_addr": "127.0.0.1:0",
            "cert_path": str(self.cert_path),
            "key_path": str(self.key_path),
            "sync_interval_ms": 40,
            "peers": {},
        }

    def write_config(self) -> None:
        tmp = self.dir / "config.json.tmp"
        tmp.write_text(json.dumps(self.config, indent=2))
        tmp.replace(self.dir / "config.json")

    def add_peer(
        self,
        peer_id: str,
        addr: str | None,
        trust_certs: list[Path],
        allow_import_routes: list[str],
        allow_export_routes: list[str],
        *,
        allow_transit: bool = True,
        max_ttl_s: int = 86_400,
        max_item_bytes: int = MAX_PAYLOAD_BYTES,
        max_queue_items: int = 64,
        max_queue_bytes: int = 262_144,
        enabled: bool = True,
    ) -> None:
        self.config["peers"][peer_id] = {
            "addr": addr,
            "trust_certs": [str(p) for p in trust_certs],
            "allow_import_routes": allow_import_routes,
            "allow_export_routes": allow_export_routes,
            "allow_transit": allow_transit,
            "max_ttl_s": max_ttl_s,
            "max_item_bytes": max_item_bytes,
            "max_queue_items": max_queue_items,
            "max_queue_bytes": max_queue_bytes,
            "enabled": enabled,
        }
        self.write_config()

    @staticmethod
    def _drain_stdout(stream: Any) -> None:
        try:
            for _ in stream:
                pass
        except (OSError, ValueError):
            pass

    def start(self, stack: contextlib.ExitStack) -> None:
        self.write_config()
        # Send stderr to a file and drain stdout after the ready line; unread pipes can fill and
        # block a partitioned peer that logs delivery failures.
        with self.stderr_log.open("w", encoding="utf-8") as log_handle:
            self.proc = sp.Popen([str(PEER_BIN), "run", str(self.dir)], stdout=sp.PIPE, stderr=log_handle, text=True)
        stack.callback(self.stop)
        stdout = self.proc.stdout
        if stdout is None:
            terminate_process(self.proc, close_pipes=True)
            raise RuntimeError(f"peer {self.node_id} has no stdout pipe")
        line = stdout.readline().strip()
        if not line:
            err = self.stderr_log.read_text(encoding="utf-8", errors="replace") if self.stderr_log.exists() else ""
            terminate_process(self.proc, close_pipes=True)
            raise RuntimeError(f"peer {self.node_id} failed to start: {err}")
        info = json.loads(line)
        self.fed_addr = info["fed_addr"]
        self.ctl_addr = info["ctl_addr"]
        threading.Thread(target=self._drain_stdout, args=(stdout,), daemon=True).start()

    def stop(self) -> None:
        if self.proc is None:
            return
        if self.proc.poll() is None:
            try:
                self.ctl({"cmd": "shutdown"})
                self.proc.wait(timeout=3)
            except (OSError, sp.SubprocessError, json.JSONDecodeError):
                pass
        terminate_process(self.proc, close_pipes=True)
        self.proc = None

    def kill_hard(self) -> None:
        if self.proc is not None and self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait(timeout=2)
        terminate_process(self.proc, close_pipes=True)
        self.proc = None

    def ctl(self, req: dict[str, Any]) -> dict[str, Any]:
        host, port_s = self.ctl_addr.rsplit(":", 1)
        with socket.create_connection((host, int(port_s)), timeout=5) as s:
            s.settimeout(5)
            s.sendall((json.dumps(req) + "\n").encode("utf-8"))
            buf = bytearray()
            while not buf.endswith(b"\n"):
                chunk = s.recv(4096)
                if not chunk:
                    break
                buf.extend(chunk)
        return json.loads(buf.decode("utf-8"))

    def publish(self, item_id: str, route: str, payload: str, *, ttl_s: int, **options: Any) -> dict[str, Any]:
        return self.ctl(
            {"cmd": "publish", "id": item_id, "route": route, "ttl_s": ttl_s, "payload": payload, **options}
        )

    def get(self, item_id: str) -> dict[str, Any]:
        return self.ctl({"cmd": "get", "id": item_id})

    def status(self) -> dict[str, Any]:
        return self.ctl({"cmd": "status"})

    def connect_to(self, target: PeerProcess) -> ssl.SSLSocket:
        return mtls_connect(target.fed_addr, target.cert_der, self.cert_path, self.key_path)

    def metrics(self) -> dict[str, int]:
        return dict(self.status()["metrics"])


def publish_frame(
    origin: str,
    item_id: str,
    route: str,
    seq: int,
    payload: str,
    *,
    created_at: int,
    expires_at: int,
    classification: str = "public_export",
    hop_limit: int = 4,
) -> dict[str, Any]:
    """Construct a complete wire publish for probes that bypass local admission."""
    return {
        "type": "publish",
        "version": PROTOCOL_VERSION,
        "id": item_id,
        "route": route,
        "origin": origin,
        "seq": seq,
        "classification": classification,
        "export_grant": True,
        "created_at": created_at,
        "expires_at": expires_at,
        "hop_limit": hop_limit,
        "path": [origin],
        "payload": payload,
    }


def wire_send_frame(sock: socket.socket, obj: dict[str, Any]) -> None:
    sock.sendall(encode_wire_frame(obj))


def wire_recv_frame(sock: socket.socket) -> dict[str, Any]:
    return read_wire_frame(sock)[1]


def mtls_connect(
    target_addr: str, expected_server_der: bytes, client_cert: Path | None, client_key: Path | None
) -> ssl.SSLSocket:
    ctx = mtls_client_context(client_cert, client_key)
    ssock = connect_loopback_mtls(target_addr, ctx, timeout=3.0)
    peer_der = ssock.getpeercert(binary_form=True)
    if peer_der != expected_server_der:
        ssock.close()
        raise ssl.SSLError("pinned server certificate DER mismatch")
    return ssock


def connect_bidirectional(
    a: PeerProcess,
    b: PeerProcess,
    *,
    a_import: list[str],
    a_export: list[str],
    b_import: list[str],
    b_export: list[str],
    a_transit: bool = True,
    b_transit: bool = True,
    a_max_ttl_s: int = 86_400,
    b_max_ttl_s: int = 86_400,
    a_max_item_bytes: int = MAX_PAYLOAD_BYTES,
    b_max_item_bytes: int = MAX_PAYLOAD_BYTES,
    a_max_queue_items: int = 64,
    b_max_queue_items: int = 64,
) -> None:
    a.add_peer(
        b.node_id,
        b.fed_addr,
        [b.cert_path],
        a_import,
        a_export,
        allow_transit=a_transit,
        max_ttl_s=a_max_ttl_s,
        max_item_bytes=a_max_item_bytes,
        max_queue_items=a_max_queue_items,
    )
    b.add_peer(
        a.node_id,
        a.fed_addr,
        [a.cert_path],
        b_import,
        b_export,
        allow_transit=b_transit,
        max_ttl_s=b_max_ttl_s,
        max_item_bytes=b_max_item_bytes,
        max_queue_items=b_max_queue_items,
    )
    if a.proc is not None:
        require(a.ctl({"cmd": "reload"})["ok"], f"peer {a.node_id} reload failed")
    if b.proc is not None:
        require(b.ctl({"cmd": "reload"})["ok"], f"peer {b.node_id} reload failed")


def port_closed(host: str, port: int) -> bool:
    try:
        with socket.create_connection((host, port), timeout=0.2):
            return False
    except OSError:
        return True


def quiesce_live_queues(nodes: list[PeerProcess], dead_peers: set[str] | None = None, max_rounds: int = 16) -> None:
    """Deterministically flush all nodes until every queue to non-dead peers is empty."""
    dead = dead_peers or set()
    stable = 0
    for _ in range(max_rounds):
        for n in nodes:
            n.ctl({"cmd": "flush"})
        pending = 0
        for n in nodes:
            st = n.ctl({"cmd": "status"})
            for pid, q in st["queues"].items():
                if pid not in dead:
                    pending += q["items"]
        if pending == 0:
            stable += 1
            if stable >= 2:
                return
        else:
            stable = 0
            time.sleep(0.02)
    raise CheckError("live peer queues did not quiesce within max_rounds")
