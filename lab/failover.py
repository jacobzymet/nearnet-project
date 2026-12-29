"""Measure new-tunnel failover and failure isolation in a disposable Firefox profile."""

from __future__ import annotations

import argparse
import contextlib
import json
import secrets
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from typing import Any, cast

from playwright.sync_api import sync_playwright

from _shared import REPO_ROOT, require, terminate_process
from _shared.browser import GATE, RATE, Origin, browser, count, gate, identity, serve
from _shared.inputs import rust_inputs
from record import manifest

HOP_US = 12_000
NAME = "earth.test:443"


class Journal(Origin):
    def do_POST(self) -> None:
        server = cast(Any, self.server)
        self.rfile.read(int(self.headers["Content-Length"]))
        server.writes += 1
        server.accepted.set()
        server.release.wait(6)
        self.send_response(200)
        self.end_headers()


def relay(
    stack: contextlib.ExitStack, folder: Path, routes: dict[str, Any], bind: str = "127.0.0.1:0"
) -> tuple[subprocess.Popen[str], str]:
    folder.mkdir(exist_ok=True)
    (folder / "routes").write_text(json.dumps(routes))
    proc = subprocess.Popen([str(GATE), bind, str(folder)], stdout=subprocess.PIPE, text=True)
    stack.callback(terminate_process, proc, close_pipes=True)
    if proc.stdout is None:
        terminate_process(proc, close_pipes=True)
        raise RuntimeError(f"relay {folder} has no stdout pipe")
    addr = proc.stdout.readline().strip()
    require(addr and (bind.endswith(":0") or addr == bind), f"relay {folder} returned unexpected address {addr!r}")
    return proc, addr


def _kill_now(proc: subprocess.Popen[str]) -> None:
    proc.kill()
    proc.wait(timeout=4)
    terminate_process(proc, close_pipes=True)


def denied(addr: str) -> bool:
    host, port = addr.rsplit(":", 1)
    with socket.create_connection((host, int(port)), timeout=3) as sock:
        sock.sendall(f"CONNECT {NAME} HTTP/1.1\r\nHost: {NAME}\r\n\r\n".encode())
        try:
            reply = sock.recv(4096)
        except ConnectionResetError:
            return True
        return reply == b"" or reply.startswith(b"HTTP/1.1 403 ")


def run(root: Path, stack: contextlib.ExitStack) -> dict[str, Any]:
    profile, cert = identity(root, ["earth.test"])
    origin = serve(stack, cert["earth.test"], Journal)
    origin_server = cast(Any, origin)
    origin_server.writes = 0
    origin_server.accepted = threading.Event()
    origin_server.release = threading.Event()
    origin_server.secret = secrets.token_hex(16).encode()
    earth = gate(stack, root, "earth", {NAME: [f"127.0.0.1:{origin.server_port}", False, 0, RATE]})
    routes = {NAME: [earth, True, HOP_US, RATE, HOP_US]}
    primary, first = relay(stack, root / "alpha", routes)
    backup, second = relay(stack, root / "beta", routes)
    local = {NAME: [[first, second], True, HOP_US, RATE, 2 * HOP_US]}
    mars = gate(stack, root, "mars", local)
    a, b = root / "alpha/bytes", root / "beta/bytes"
    context = browser(stack, profile, mars)
    page = context.new_page()
    start = time.monotonic()
    page.goto("https://earth.test/", timeout=8000)
    require(page.locator("body").inner_text() == origin_server.secret.decode())
    cold = time.monotonic() - start
    cold_bytes = count(a)
    backup_cold_bytes = count(b)
    require(cold_bytes > 0 and backup_cold_bytes == 0)

    # The issuer received a write. Kill the relay before releasing the reply.
    page.evaluate("""() => {
        window.statusOfWrite = fetch('/write', {method:'POST', body:'sample'})
            .then(r => r.ok ? 'confirmed' : 'uncertain').catch(() => 'uncertain')
    }""")
    require(origin_server.accepted.wait(5))
    _kill_now(primary)
    origin_server.release.set()
    require(page.evaluate("() => window.statusOfWrite") == "uncertain")
    backup_bytes_before_loss = count(b)
    require(origin_server.writes == 1 and backup_bytes_before_loss == 0)
    stopped_bytes = count(a)

    def fresh() -> float:
        origin_server.secret = secrets.token_hex(16).encode()
        start = time.monotonic()
        result = page.evaluate("""() => fetch('/nonce', {cache:'no-store'}).then(r=>r.text())
                                      .catch(()=>null)""")
        elapsed = time.monotonic() - start
        require(result == origin_server.secret.decode())
        require(elapsed >= 4 * HOP_US / 1000000.0)
        return elapsed

    switched = fresh()
    require(count(b) > 0 and count(a) == stopped_bytes and (origin_server.writes == 1))
    secondary_bytes = count(b)
    # A live relay's policy rejection is terminal, even with a viable backup. Restart the primary
    # on a fresh ephemeral port and repoint Mars at it instead of rebinding the retired port.
    a.unlink()  # reset the retired process counter before testing preference after restart
    primary, restarted = relay(stack, root / "alpha", {})
    rebound_local = {NAME: [[restarted, second], True, HOP_US, RATE, 2 * HOP_US]}
    (root / "mars/routes").write_text(json.dumps(rebound_local))
    require(denied(mars) and count(b) == secondary_bytes and (count(a) == 0))
    (root / "alpha/routes").write_text(json.dumps(routes))
    recovered = fresh()
    require(count(a) > 0 and count(b) == secondary_bytes)
    (root / "mars/down").touch()
    require(denied(mars))
    (root / "mars/down").unlink()
    (root / "mars/routes").write_text("{}")
    require(denied(mars))
    (root / "mars/routes").write_text(json.dumps(rebound_local))
    for proc in (primary, backup):
        _kill_now(proc)
    origin_server.secret = secrets.token_hex(16).encode()
    blocked = page.evaluate("""() => fetch('/nonce',{cache:'no-store'}).then(r=>r.text())
                                       .catch(()=>null)""")
    require(blocked is None and origin_server.writes == 1)
    firefox = context.browser.version if context.browser else ""
    return dict(
        firefox=firefox,
        primary_s=cold,
        failover_s=switched,
        recovery_s=recovered,
        primary_cold_bytes=cold_bytes,
        primary_bytes_before_loss=stopped_bytes,
        backup_cold_bytes=backup_cold_bytes,
        backup_bytes_before_loss=backup_bytes_before_loss,
        backup_bytes=secondary_bytes,
        writes=origin_server.writes,
        lost_reply="uncertain",
        denied_without_fallback=True,
        local_withdrawal_blocked=True,
        both_offline_blocked=True,
        primary_reselected=True,
        passed=True,
    )


def ordinary_local(root: Path) -> bool:
    # No proxy settings, publisher exports, predictor or Nearnet processes.
    with contextlib.ExitStack() as stack:
        profile, cert = identity(root, ["localhost"])
        local = serve(stack, cert["localhost"], Origin)
        local_server = cast(Any, local)
        local_server.secret = secrets.token_hex(16).encode()
        pw = stack.enter_context(sync_playwright())
        firefox = pw.firefox.launch_persistent_context(profile, headless=True)
        stack.callback(firefox.close)
        page = firefox.new_page()
        page.goto(f"https://localhost:{local.server_port}/", timeout=8000)
        require(page.locator("body").inner_text() == local_server.secret.decode())
        return True


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--no-write", action="store_true")
    args = parser.parse_args(argv)
    report = manifest(
        [sys.executable, "lab/failover.py"],
        [*rust_inputs("gate"), "lab/failover.py", "lab/pilot.py", "lab/record.py", "requirements.txt"],
    )
    report["config"] = dict(one_way_per_hop_us=HOP_US, rate_bps=RATE, paced_hops=2)
    start = time.monotonic()
    with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as stack:
        report["data"] = run(Path(tmp), stack)
    with tempfile.TemporaryDirectory() as tmp:
        report["data"]["ordinary_local_without_bridge"] = ordinary_local(Path(tmp))
    report["elapsed_s"] = time.monotonic() - start
    print(json.dumps(report["data"]))
    if not args.no_write:
        out_path = REPO_ROOT / "results" / "failover.json"
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(report, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
