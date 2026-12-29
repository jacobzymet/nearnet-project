"""Scaled loopback browser pilot measuring causal timing, caching, and identity checks."""

from __future__ import annotations

import contextlib
import json
import secrets
import subprocess as sp
import sys
import tempfile
import time
from pathlib import Path
from typing import Any, cast

from _shared import require
from _shared.browser import GATE, RATE, Error, Origin, browser, count, gate, identity, serve

DELAY_US_SCALED = 40_000
DELAY_US_PHYSICAL = 182_000_000
HOSTS = ["earth.test", "wrong.test"]


def trial(root: Path, stack: contextlib.ExitStack, physical: bool) -> dict[str, Any]:
    """Run one browser trial in a disposable NSS profile and return its measurements."""
    profile, certs = identity(root, [HOSTS[0]])
    origin = serve(stack, certs["earth.test"], Origin)
    cast(Any, origin).secret = secrets.token_hex().encode()
    delay = DELAY_US_PHYSICAL if physical else DELAY_US_SCALED
    route = ["127.0.0.1:" + str(origin.server_port), False, 0, RATE]
    names = [host + ":443" for host in HOSTS]
    earth = gate(stack, root, "earth", dict.fromkeys(names, route))
    mars = gate(stack, root, "mars", dict.fromkeys(names, [earth, True, delay, RATE]))
    context = browser(stack, profile, mars)
    page = context.new_page()
    address = "https://earth.test/"
    start = time.monotonic()
    report: dict[str, Any] = {
        "light_us": delay,
        "rate_bps": RATE,
        "firefox": context.browser.version if context.browser else "",
    }
    try:
        page.goto(address, timeout=75_000 if physical else 6_000)
    except Error as exc:
        if not physical:
            raise
        report.update(outcome=str(exc).splitlines()[0], seconds=time.monotonic() - start, completed=False)
        return report

    require(not physical, "physical trial completed unexpectedly")
    elapsed = time.monotonic() - start
    secret_text = cast(Any, origin).secret.decode()
    require(page.locator("body").inner_text() == secret_text, "browser did not render the origin secret")
    meter = root / "mars" / "bytes"
    size = count(meter)
    estimate = int(sp.check_output([str(GATE), "predict", str(delay), str(RATE), str(size)], timeout=30)) / 1e6
    chunks = count(root / "mars" / "chunks")
    upper = (
        int(sp.check_output([str(GATE), "predict", str(delay), str(RATE), str(size), str(chunks)], timeout=30)) / 1e6
    )
    report.update(chunks=chunks, serialized_s=upper, cold_s=elapsed, virtual_s=estimate, bytes=size)
    print(report, file=sys.stderr)
    require(
        size > 0 and estimate - 0.005 <= elapsed <= estimate + max(0.25, 0.25 * estimate),
        f"cold timing outside causal tolerance: elapsed={elapsed}, estimate={estimate}",
    )
    read = "path=>fetch(path).then(r=>r.text()).catch(()=>null)"
    require(page.evaluate(read, "/doc") == "reference-payload", "reference document payload mismatch")
    time.sleep(0.1)
    (root / "mars" / "down").touch()
    cast(Any, origin).secret = secrets.token_hex().encode()
    before = count(meter)
    cached_start = time.monotonic()
    require(page.evaluate(read, "/doc") == "reference-payload", "offline cached document payload mismatch")
    report.update(cache_s=time.monotonic() - cached_start, cache_bytes=count(meter) - before)
    require(report["cache_bytes"] == 0, "offline cache hit transferred gateway bytes")
    require(page.evaluate(read, "/nonce") is None, "offline nonce fetch unexpectedly succeeded")
    report["blocked"] = True
    (root / "mars" / "down").unlink()
    reconnect_start = time.monotonic()
    require(
        page.evaluate(read, "/nonce") == cast(Any, origin).secret.decode(),
        "reconnected nonce fetch returned stale content",
    )
    report["reconnect_s"] = time.monotonic() - reconnect_start
    require(report["reconnect_s"] >= 2 * delay / 1e6, f"reconnect faster than one round trip: {report['reconnect_s']}")
    try:
        page.goto(f"https://{HOSTS[1]}/")
    except Error as exc:
        report["identity"] = str(exc).splitlines()[0]
        require("DOMAIN" in str(exc), f"wrong-host error lacked DOMAIN code: {exc}")
    else:
        require(False, "accepted wrong hostname")
    return report


def main(argv: list[str] | None = None) -> int:
    """Run the scaled or physical pilot and print the JSON report."""
    args = sys.argv[1:] if argv is None else argv
    physical = "--physical" in args
    with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as stack:
        report = trial(Path(tmp), stack, physical)
    print(json.dumps(report, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
