"""CLI runner, provenance metadata collection, interactive launch, and test orchestration."""

from __future__ import annotations

import argparse
import contextlib
import importlib.metadata
import json
import platform
import sys
import tempfile
import time
import webbrowser
from collections.abc import Callable
from pathlib import Path
from typing import Any

from playwright.sync_api import Error, Page

from _shared import BUILD_TIMEOUT_S, python_command, require, run_cmd, sha256_file, shared_lab_inputs, source_dirty
from _shared.browser import GATE_BINARY_ENV, RATE, browser, count, resolve_gate_binary
from _shared.inputs import rust_inputs
from carriage_suite import CARRIAGE_BIN

from .assets import FIXTURE_FILES
from .checks_core import run_core_checks
from .checks_security import run_security_checks
from .env import DemoEnv
from .vault_cli import DEFAULT_DELAY_US, REPO_ROOT, VAULT, run_vault


def _display_path(path: Path) -> str:
    try:
        return str(path.resolve().relative_to(REPO_ROOT.resolve()))
    except ValueError:
        return str(path.resolve())


def resolve_and_build_demo_binaries(*, skip_build: bool = False) -> dict[str, Path]:
    """Resolve one executable per demo binary and ensure that target is freshly built."""
    gate_bin = resolve_gate_binary("debug")
    vault_bin = VAULT
    carriage_bin = CARRIAGE_BIN
    custom_gate = gate_bin.resolve() != (REPO_ROOT / "target" / "debug" / "gate").resolve()

    if not skip_build:
        bins = ["vault", "carriage"]
        if not custom_gate:
            bins.insert(0, "gate")
        cmd = ["cargo", "build", "--locked"]
        for name in bins:
            cmd.extend(["--bin", name])
        run_cmd(cmd, cwd=REPO_ROOT, timeout=BUILD_TIMEOUT_S)

    for label, path in (("gate", gate_bin), ("vault", vault_bin), ("carriage", carriage_bin)):
        if not path.is_file():
            hint = f" ({GATE_BINARY_ENV} override)" if label == "gate" and custom_gate else ""
            raise RuntimeError(f"missing {label} binary at {path}{hint}; run `cargo build --locked --bins`")

    return {"gate": gate_bin, "vault": vault_bin, "carriage": carriage_bin}


def collect_provenance_meta(
    firefox_version: str,
    delay_us: int,
    vault_state: dict[str, Any],
    dataset: str,
    *,
    binaries: dict[str, Path] | None = None,
    effective_args: list[str] | None = None,
) -> dict[str, Any]:
    try:
        pw_ver = importlib.metadata.version("playwright")
    except importlib.metadata.PackageNotFoundError:
        pw_ver = "unknown"

    resolved_binaries = binaries or {"gate": resolve_gate_binary("debug"), "vault": VAULT, "carriage": CARRIAGE_BIN}
    args_list = list(effective_args) if effective_args is not None else ["--test", "--delay-us", str(delay_us)]

    rust_sources = [REPO_ROOT / rel for rel in rust_inputs("gate", "vault", "carriage")]
    suite_files = [p for p in sorted((REPO_ROOT / "lab/demo_suite").glob("*.py")) if not p.name.startswith("test_")]
    inputs = [
        *rust_sources,
        REPO_ROOT / "lab/demo.py",
        *suite_files,
        REPO_ROOT / "lab/live_archive.py",
        REPO_ROOT / "lab/carriage.py",
        *sorted((REPO_ROOT / "lab/carriage_suite").glob("*.py")),
        *FIXTURE_FILES,
        resolved_binaries["gate"],
        resolved_binaries["vault"],
        resolved_binaries["carriage"],
        *[REPO_ROOT / rel for rel in shared_lab_inputs(REPO_ROOT)],
    ]
    input_hashes = {_display_path(p): sha256_file(p) for p in inputs if p.exists()}
    binary_records = {
        name: {"path": _display_path(path), "sha256": sha256_file(path) if path.exists() else None}
        for name, path in resolved_binaries.items()
    }
    return {
        "firefox": firefox_version,
        "git_dirty": source_dirty(),
        "command": " ".join([python_command(REPO_ROOT), "lab/demo.py", *args_list]),
        "effective_args": args_list,
        "binaries": binary_records,
        "seed": None,
        "units": "s unless suffixed, bytes, bit/s",
        "platform": platform.platform(),
        "versions": {
            "firefox": firefox_version,
            "python": platform.python_version(),
            "playwright": pw_ver,
            "vault_schema_version": vault_state.get("schema_version", 1),
            "dataset": dataset,
        },
        "input_hashes": input_hashes,
        "delay_us": delay_us,
        "rate_bps": RATE,
        "topology": (
            "firefox -> mars_gate -> relay_gate -> earth_gate -> local_https_origins "
            "(+ local mars/archive/console + 3-process Rust carriage earth->relay->mars mTLS)"
        ),
        "synthetic_only": True,
        "timestamp": int(time.time()),
    }


def bind_dashboard(page: Page, open_tab: Callable[[str], bool]) -> None:
    # Keep the simulated proxy isolated. Only the console may request these two local views.
    views = {"orbit": "http://127.0.0.1:8765/", "architecture": "http://127.0.0.1:8765/architecture"}

    def launch(source: dict[str, Any], view: str) -> bool:
        frame = source["frame"]
        if frame != page.main_frame or frame.url != "https://console.mars.test/":
            return False
        if not isinstance(view, str) or view not in views:
            return False
        try:
            return open_tab(views[view])
        except (OSError, webbrowser.Error):
            return False

    page.expose_binding("openDashboardView", launch)


def run_interactive(delay_us: int, *, skip_build: bool = False) -> None:
    binaries = resolve_and_build_demo_binaries(skip_build=skip_build)
    with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as stack:
        env = DemoEnv(Path(tmp), stack, delay_us=delay_us, gate_bin=binaries["gate"], interactive=True)
        b = browser(stack, env.profile, env.mars_gate, show=True)
        page = b.pages[0] if b.pages else b.new_page()
        bind_dashboard(page, webbrowser.open_new_tab)
        page.goto("https://console.mars.test/", timeout=15000)
        carriage_st = env.live_archive.status()
        print(
            "Opened Nearnet console at https://console.mars.test/ in Firefox. "
            "Follow the walkthrough on screen or in docs/demo.md. Close the browser window to exit.",
            file=sys.stderr,
        )
        print(
            json.dumps(
                {
                    "status": "interactive_ready",
                    "console_url": "https://console.mars.test/",
                    "gate_binary": _display_path(binaries["gate"]),
                    "mars_gate": env.mars_gate,
                    "relay_gate": env.relay_gate,
                    "earth_gate": env.earth_gate,
                    "carriage_earth_fed": carriage_st["nodes"]["earth"]["fed_addr"],
                    "carriage_relay_fed": carriage_st["nodes"]["relay"]["fed_addr"],
                    "carriage_mars_fed": carriage_st["nodes"]["mars"]["fed_addr"],
                    "live_carriage_paths": carriage_st["managed_paths"],
                    "delay_us": delay_us,
                    "fixture_lifetime_s": env.doc_max_age_s,
                },
                indent=2,
            ),
            flush=True,
        )
        try:
            page.wait_for_event("close", timeout=0)
        except (KeyboardInterrupt, Error):
            pass


def run_tests(
    delay_us: int,
    out_path: Path,
    screenshot_dir: Path | None = None,
    *,
    skip_build: bool = False,
    effective_args: list[str] | None = None,
) -> dict[str, Any]:
    binaries = resolve_and_build_demo_binaries(skip_build=skip_build)
    with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as stack:
        root = Path(tmp)
        env = DemoEnv(root, stack, delay_us=delay_us, gate_bin=binaries["gate"], interactive=False)
        b = browser(stack, env.profile, env.mars_gate, show=False)
        page = b.new_page()
        opened: list[str] = []

        def record_tab(url: str) -> bool:
            opened.append(url)
            return True

        bind_dashboard(page, record_tab)
        page.set_viewport_size({"width": 1280, "height": 840})
        page.goto("https://console.mars.test/", timeout=15000)

        require(b.browser is not None, "Playwright browser instance unavailable")
        browser_obj: Any = b.browser
        vault_status = run_vault(env.vault_dir, "status")
        args_recorded = (
            effective_args
            if effective_args is not None
            else [
                "--test",
                "--delay-us",
                str(delay_us),
                "--out",
                _display_path(out_path),
                *(["--screenshots", _display_path(screenshot_dir)] if screenshot_dir is not None else []),
                *(["--skip-build"] if skip_build else []),
            ]
        )
        results: dict[str, Any] = {
            "meta": collect_provenance_meta(
                browser_obj.version,
                delay_us,
                vault_status,
                env.manifest.get("dataset", "unknown"),
                binaries=binaries,
                effective_args=args_recorded,
            ),
            "checks": {},
        }

        results["checks"].update(run_core_checks(env, page, delay_us, screenshot_dir=screenshot_dir))
        sec_checks, secrets_tuple = run_security_checks(env, page, b, stack, screenshot_dir=screenshot_dir)
        require(
            opened == ["http://127.0.0.1:8765/", "http://127.0.0.1:8765/architecture"],
            "Unexpected dashboard destinations",
        )
        results["checks"].update(sec_checks)

        results["summary"] = {
            "all_passed": all(c["pass"] for c in results["checks"].values()),
            "checks_passed": sum(1 for c in results["checks"].values() if c["pass"]),
            "checks_total": len(results["checks"]),
            "total_mars_bytes": count(root / "mars/bytes"),
            "total_mars_chunks": count(root / "mars/chunks"),
            "total_relay_bytes": count(root / "relay/bytes"),
            "total_relay_chunks": count(root / "relay/chunks"),
        }

        # Double-check exported report JSON contains none of the private tokens
        exported = json.dumps(results, indent=2) + "\n"
        require(all(s not in exported for s in secrets_tuple), "private marker leaked into demo output")
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(exported)
        return results


def main(argv: list[str] | None = None) -> None:
    parser = argparse.ArgumentParser(description="Nearnet expanded interactive browsing demo")
    parser.add_argument(
        "--test", action="store_true", help="Run scripted headless Playwright + vault verification suite"
    )
    parser.add_argument(
        "--delay-us", type=int, default=DEFAULT_DELAY_US, help="Total one-way interplanetary delay in microseconds"
    )
    parser.add_argument("--out", type=Path, default=REPO_ROOT / "results/demo.json", help="Output JSON path for --test")
    parser.add_argument(
        "--screenshots",
        type=Path,
        default=None,
        help="Optional directory to capture desktop and mobile UI screenshots during --test",
    )
    parser.add_argument(
        "--skip-build",
        action="store_true",
        help="Reuse already-built target/debug binaries without invoking cargo build",
    )
    args = parser.parse_args(argv)

    if args.test:
        effective_args = [
            "--test",
            "--delay-us",
            str(args.delay_us),
            "--out",
            _display_path(args.out),
            *(["--screenshots", _display_path(args.screenshots)] if args.screenshots is not None else []),
            *(["--skip-build"] if args.skip_build else []),
        ]
        res = run_tests(
            args.delay_us,
            args.out,
            screenshot_dir=args.screenshots,
            skip_build=args.skip_build,
            effective_args=effective_args,
        )
        print(json.dumps(res, indent=2))
        sys.exit(0 if res["summary"]["all_passed"] else 1)
    else:
        run_interactive(args.delay_us, skip_build=args.skip_build)
