"""Disposable HTTPS origins, gate processes, and Firefox helpers for lab probes."""

from __future__ import annotations

import contextlib
import json
import os
import ssl
import subprocess as sp
import sys
import threading
from collections.abc import Callable, Sequence
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, cast

from playwright.sync_api import BrowserContext, Error, sync_playwright

from .paths import REPO_ROOT
from .process import terminate_process
from .tls import create_nss_profile, run_openssl

RATE = 10**8
GATE_BINARY_ENV = "NEARNET_GATE_BIN"


def resolve_gate_binary(profile: str = "debug") -> Path:
    """Resolve a single explicit gate executable path for a run."""
    override = os.environ.get(GATE_BINARY_ENV)
    if override:
        return Path(override).expanduser()
    if profile not in ("debug", "release"):
        raise ValueError(f"unsupported gate build profile: {profile!r}")
    return REPO_ROOT / "target" / profile / "gate"


GATE = resolve_gate_binary("debug")


class Origin(BaseHTTPRequestHandler):
    """Synthetic HTTPS origin serving a fixed reference document and a random nonce."""

    def log_message(self, format: str, *args: Any) -> None:
        return

    def do_GET(self) -> None:
        server = cast(Any, self.server)
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Cache-Control", "public, max-age=60" if self.path == "/doc" else "no-store")
        self.end_headers()
        self.wfile.write(b"reference-payload" if self.path == "/doc" else server.secret)


class LabHTTPServer(ThreadingHTTPServer):
    """HTTPS server that ignores expected client disconnects and TLS handshake errors."""

    def handle_error(self, request: Any, client_address: Any) -> None:
        _, exc, _ = sys.exc_info()
        if isinstance(exc, (ssl.SSLError, ConnectionError, TimeoutError)):
            return
        super().handle_error(request, client_address)


def identity(root: Path, hosts: Sequence[str]) -> tuple[Path, dict[str, ssl.SSLContext]]:
    """Create a disposable NSS profile, test CA, and per-host server TLS contexts."""
    profile = root / "profile"
    profile.mkdir()
    ca = root / "ca.pem"
    key = root / "ca.key"
    run_openssl(
        "req",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-days",
        "2",
        "-subj",
        "/CN=Nearnet disposable test root",
        "-keyout",
        str(key),
        "-out",
        str(ca),
        "-addext",
        "basicConstraints=critical,CA:TRUE",
    )
    create_nss_profile(profile, ca)
    contexts: dict[str, ssl.SSLContext] = {}
    for name in hosts:
        csr = root / "csr"
        ext = root / "ext"
        leaf = root / (name + ".pem")
        private = root / (name + ".key")
        ext.write_text("subjectAltName=DNS:" + name + "\nextendedKeyUsage=serverAuth\n")
        run_openssl(
            "req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=" + name, "-keyout", str(private), "-out", str(csr)
        )
        run_openssl(
            "x509",
            "-req",
            "-in",
            str(csr),
            "-CA",
            str(ca),
            "-CAkey",
            str(key),
            "-CAcreateserial",
            "-days",
            "1",
            "-extfile",
            str(ext),
            "-out",
            str(leaf),
        )
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.minimum_version = ssl.TLSVersion.TLSv1_3
        ctx.maximum_version = ssl.TLSVersion.TLSv1_3
        ctx.load_cert_chain(leaf, private)
        contexts[name] = ctx
    return profile, contexts


def serve(stack: contextlib.ExitStack, ctx: ssl.SSLContext, handler: type[BaseHTTPRequestHandler]) -> LabHTTPServer:
    """Start a daemon HTTPS server on an ephemeral loopback port."""
    server = LabHTTPServer(("127.0.0.1", 0), handler)
    # Negotiate in worker threads so an idle speculative connection cannot block accept.
    server.socket = ctx.wrap_socket(server.socket, server_side=True, do_handshake_on_connect=False)
    stack.callback(server.server_close)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    stack.callback(server.shutdown)
    return server


def gate(
    stack: contextlib.ExitStack,
    root: Path,
    name: str,
    routes: dict[str, Any],
    *,
    on_hop: Callable[[str], None] | None = None,
    gate_bin: Path | None = None,
) -> str:
    """Start a gate binary with route JSON and return its listening address."""
    resolved_gate = gate_bin if gate_bin is not None else resolve_gate_binary("debug")
    if not resolved_gate.is_file():
        raise FileNotFoundError(f"missing gate binary at {resolved_gate}; build the matching target before running")
    folder = root / name
    folder.mkdir()
    (folder / "routes").write_text(json.dumps(routes))
    proc = sp.Popen(
        [str(resolved_gate), "127.0.0.1:0", str(folder)],
        env={**os.environ, "NEARNET_TRACE_HOPS": "1"} if on_hop else None,
        stdout=sp.PIPE,
        text=True,
    )
    stack.callback(terminate_process, proc, close_pipes=True)
    if proc.stdout is None:
        terminate_process(proc, close_pipes=True)
        raise RuntimeError(f"gate {name} has no stdout pipe")
    stream = proc.stdout
    address = stream.readline().strip()
    if not address:
        terminate_process(proc, close_pipes=True)
        raise RuntimeError(f"gate {name} exited without reporting a listening address")
    if on_hop is not None:

        def read_hops() -> None:
            for line in stream:
                on_hop(line)

        threading.Thread(target=read_hops, daemon=True).start()
    return address


def browser(stack: contextlib.ExitStack, profile: Path, addr: str, show: bool = False) -> BrowserContext:
    """Launch a disposable Firefox context configured to use the given proxy address."""
    playwright = stack.enter_context(sync_playwright())
    context = playwright.firefox.launch_persistent_context(
        profile,
        headless=not show,
        proxy={"server": "http://" + addr},
        firefox_user_prefs={"network.trr.mode": 5, "network.proxy.failover_direct": False},
    )
    stack.callback(context.close)
    return context


def count(path: Path) -> int:
    """Read a non-negative integer counter file, treating a missing or empty file as zero."""
    return int(path.read_text() or 0) if path.exists() else 0


__all__ = [
    "Error",
    "GATE",
    "GATE_BINARY_ENV",
    "LabHTTPServer",
    "Origin",
    "RATE",
    "browser",
    "count",
    "gate",
    "identity",
    "resolve_gate_binary",
    "serve",
]
