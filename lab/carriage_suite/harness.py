"""Subprocess handle, synthetic mTLS/Ed25519 helpers, and item builders for carriage."""

from __future__ import annotations

import contextlib
import hashlib
import json
import subprocess as sp
import time
from collections.abc import Callable
from pathlib import Path
from typing import Any

from _shared import (
    BUILD_TIMEOUT_S,
    DEFAULT_CMD_TIMEOUT_S,
    REPO_ROOT,
    require,
    run_cmd,
    shared_lab_inputs,
    terminate_process,
    wait_until,
)
from _shared.archive import vault_item
from _shared.inputs import rust_inputs, sorted_repo_glob
from _shared.tls import generate_ec_leaf_certificate

CARRIAGE_BIN = REPO_ROOT / "target" / "debug" / "carriage"
RESULTS_PATH = REPO_ROOT / "results" / "carriage.json"


def input_files() -> list[str]:
    return [
        *rust_inputs("carriage"),
        "lab/carriage.py",
        *sorted_repo_glob("lab/carriage_suite/*.py"),
        *shared_lab_inputs(),
    ]


def cmd_output(*cmd: str) -> str:
    """Run a command from the repository root and return stripped stdout."""
    return run_cmd(cmd, cwd=REPO_ROOT, timeout=DEFAULT_CMD_TIMEOUT_S)


def ensure_binary() -> None:
    run_cmd(["cargo", "build", "--bin", "carriage"], cwd=REPO_ROOT, timeout=BUILD_TIMEOUT_S)
    if not CARRIAGE_BIN.exists():
        raise RuntimeError(f"missing built binary: {CARRIAGE_BIN}")


def gen_synthetic_tls_identity(cert_dir: Path, name: str) -> tuple[Path, Path]:
    """Generate a disposable synthetic self-signed leaf certificate for mTLS pinning."""
    cert = cert_dir / f"{name}.pem"
    key = cert_dir / f"{name}.key"
    generate_ec_leaf_certificate(cert, key, common_name=f"nearnet-synthetic-{name}.invalid", days=1)
    return cert, key


def carriage_keygen() -> dict[str, Any]:
    out = run_cmd([str(CARRIAGE_BIN), "keygen"], timeout=DEFAULT_CMD_TIMEOUT_S)
    return json.loads(out)


def carriage_sign_bundle(pkcs8_hex: str, payload: dict[str, Any]) -> dict[str, Any]:
    out = run_cmd(
        [str(CARRIAGE_BIN), "sign-bundle", "--key", pkcs8_hex, "--in", "-"],
        timeout=DEFAULT_CMD_TIMEOUT_S,
        stdin_text=json.dumps(payload),
    )
    return json.loads(out)


def carriage_sign_revocation(pkcs8_hex: str, payload: dict[str, Any]) -> dict[str, Any]:
    out = run_cmd(
        [str(CARRIAGE_BIN), "sign-revocation", "--key", pkcs8_hex, "--in", "-"],
        timeout=DEFAULT_CMD_TIMEOUT_S,
        stdin_text=json.dumps(payload),
    )
    return json.loads(out)


def carriage_raw_send_probe(
    sender_id: str,
    cert: Path,
    key: Path,
    target_id: str,
    target_cert: Path,
    target_addr: str,
    publish_item: dict[str, Any],
) -> dict[str, Any]:
    out = run_cmd(
        [
            str(CARRIAGE_BIN),
            "raw-send-probe",
            "--sender-id",
            sender_id,
            "--cert",
            str(cert),
            "--key",
            str(key),
            "--target-id",
            target_id,
            "--target-cert",
            str(target_cert),
            "--target-addr",
            target_addr,
            "--in",
            "-",
        ],
        timeout=DEFAULT_CMD_TIMEOUT_S,
        stdin_text=json.dumps(publish_item),
    )
    return json.loads(out)


class NodeHandle:
    def __init__(self, node_id: str, node_dir: Path) -> None:
        self.node_id = node_id
        self.node_dir = node_dir
        self.fed_dir = node_dir / "fed"
        self.ready_file = node_dir / "ready.json"
        self.stderr_log = node_dir / "stderr.log"
        self.proc: sp.Popen[str] | None = None
        self.fed_addr: str = ""
        self.ctl_addr: str = ""

    def write_fed_config(self, cfg: dict[str, Any]) -> None:
        self.fed_dir.mkdir(parents=True, exist_ok=True)
        (self.fed_dir / "config.json").write_text(json.dumps(cfg, indent=2) + "\n")

    def start(self) -> None:
        if self.ready_file.exists():
            self.ready_file.unlink()
        # Drain child output to a file instead of an unread pipe so a long-running daemon can
        # never block on a full stderr pipe.
        with self.stderr_log.open("w", encoding="utf-8") as log_handle:
            self.proc = sp.Popen(
                [
                    str(CARRIAGE_BIN),
                    "run",
                    str(self.node_dir),
                    "--ctl-addr",
                    "127.0.0.1:0",
                    "--ready-file",
                    str(self.ready_file),
                ],
                stdout=sp.DEVNULL,
                stderr=log_handle,
                text=True,
            )
        deadline = time.monotonic() + 10.0
        while time.monotonic() < deadline:
            if self.ready_file.exists():
                info = json.loads(self.ready_file.read_text())
                self.fed_addr = info["fed_addr"]
                self.ctl_addr = info["carriage_ctl_addr"]
                return
            if self.proc.poll() is not None:
                err = self.stderr_log.read_text(encoding="utf-8", errors="replace") if self.stderr_log.exists() else ""
                code = self.proc.returncode
                terminate_process(self.proc, close_pipes=True)
                self.proc = None
                raise RuntimeError(f"node {self.node_id} exited early ({code}): {err}")
            time.sleep(0.01)
        terminate_process(self.proc, close_pipes=True)
        self.proc = None
        raise TimeoutError(f"node {self.node_id} did not become ready")

    def ctl(self, req: dict[str, Any]) -> dict[str, Any]:
        out = run_cmd([str(CARRIAGE_BIN), "ctl", self.ctl_addr, json.dumps(req)], timeout=DEFAULT_CMD_TIMEOUT_S)
        return json.loads(out)

    def publish_bundle(self, bundle: dict, **options: Any) -> dict:
        return self.ctl({"cmd": "publish_bundle", "bundle": bundle, "route": "archive.public/earth.test", **options})

    def status(self) -> dict[str, Any]:
        return self.ctl({"cmd": "status"})

    def sync(self) -> dict[str, Any]:
        return self.ctl({"cmd": "sync"})

    def query(
        self, origin: str, path: str, audience: str = "mars-region", now: int | None = None, uncertainty: int = 0
    ) -> dict[str, Any]:
        req: dict[str, Any] = {
            "cmd": "query",
            "origin": origin,
            "path": path,
            "audience": audience,
            "uncertainty": uncertainty,
        }
        if now is not None:
            req["now"] = now
        return self.ctl(req)

    def stop(self) -> None:
        if self.proc is None:
            return
        if self.proc.poll() is None:
            try:
                self.ctl({"cmd": "shutdown"})
            except (OSError, sp.SubprocessError, json.JSONDecodeError):
                pass
            try:
                self.proc.wait(timeout=5.0)
            except sp.TimeoutExpired:
                pass
        terminate_process(self.proc, close_pipes=True)
        self.proc = None


def make_item(
    path: str,
    title: str,
    body: str,
    cache_control: str = "public, max-age=600",
    online_only: bool = False,
    private_principal: str | None = None,
) -> dict[str, Any]:
    return vault_item(
        path,
        "text/html",
        title,
        body_utf8=body,
        cache_control=cache_control,
        etag=f'"{hashlib.sha256(body.encode()).hexdigest()[:12]}"',
        online_only=online_only,
        private_principal=private_principal,
    )


class ChainNode(NodeHandle):
    """A test node with a disposable identity pinned by its neighbors."""

    def __init__(self, root: Path, name: str) -> None:
        super().__init__(name, root / name)
        self.cert, self.key = gen_synthetic_tls_identity(root / "certs", name)


def start_chain(
    root: Path, stack: contextlib.ExitStack, *, link: Callable[[NodeHandle], str] | None = None
) -> tuple[ChainNode, ChainNode, ChainNode]:
    """Start receivers first so senders can connect to their ephemeral ports."""
    (root / "certs").mkdir(parents=True, exist_ok=True)
    earth, relay, mars = (ChainNode(root, name) for name in ("earth", "relay", "mars"))
    routes = ["archive.public/*", "archive.revocations/*"]

    def peer(node: ChainNode, *, outbound: bool) -> dict:
        addr = None
        if outbound:
            addr = link(node) if link else node.fed_addr
        return {
            "addr": addr,
            "trust_certs": [str(node.cert)],
            "allow_import_routes": [] if outbound else routes,
            "allow_export_routes": routes if outbound else [],
            "allow_transit": False,
            "enabled": True,
        }

    def start(node: ChainNode, peers: dict) -> None:
        node.write_fed_config(
            {
                "node_id": node.node_id,
                "listen_addr": "127.0.0.1:0",
                "ctl_addr": "127.0.0.1:0",
                "cert_path": str(node.cert),
                "key_path": str(node.key),
                "sync_interval_ms": 25,
                "peers": peers,
            }
        )
        node.start()

    for node in (mars, relay, earth):
        stack.callback(node.stop)
    start(mars, {"relay": peer(relay, outbound=False)})
    start(relay, {"earth": peer(earth, outbound=False), "mars": peer(mars, outbound=True)})
    start(earth, {"relay": peer(relay, outbound=True)})
    return earth, relay, mars


def wait_for_sync(*nodes: NodeHandle, until: Callable[[], bool], message: str) -> None:
    def ready() -> bool:
        for node in nodes:
            node.sync()
        return until()

    require(wait_until(ready, timeout_s=5.0, poll_s=0.03), message)
