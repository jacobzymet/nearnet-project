#!/usr/bin/env python3
"""
Headless Playwright Firefox UI smoke & visual verification test for Nearnet Orbital Research Dashboard.
Tests both desktop (1440x960) and mobile (390x844), verifying all interactive features,
keyboard accessibility, zero console/page errors, and zero horizontal overflow.

Screenshots are written to an OS temp directory unless `--screenshot-dir` is passed.

Run from the repository root with: .venv/bin/python dashboard/smoke_test.py
"""

from __future__ import annotations

import argparse
import contextlib
import csv
import json
import math
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from playwright.sync_api import sync_playwright

DASHBOARD_DIR = Path(__file__).resolve().parent
ROOT_DIR = DASHBOARD_DIR.parent


@dataclass(frozen=True)
class ExpectedResults:
    default_study_row_count: int
    default_study_rate: str
    short_study_rate: str
    expected_trunk_count: int
    expected_trunk_runs: int | None
    expected_geometry_count: int
    expected_geometry_flags: int


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def wait_for_health(url: str, process: subprocess.Popen[bytes], timeout_s: float = 20.0) -> None:
    deadline = time.monotonic() + timeout_s
    retry_delay = threading.Event()
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError(f"Dashboard server exited early with code {process.returncode}")
        try:
            with urllib.request.urlopen(url, timeout=2) as response:
                if response.status == 200:
                    return
        except (urllib.error.URLError, TimeoutError, OSError):
            retry_delay.wait(0.1)
    raise RuntimeError(f"Dashboard server did not become healthy at {url}")


def require_string(value: object, label: str) -> str:
    if not isinstance(value, str) or not value:
        raise AssertionError(f"{label} must be a non-empty string")
    return value


def require_mapping(value: object, label: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise AssertionError(f"{label} must be an object")
    return value


def require_list(value: object, label: str) -> list[Any]:
    if not isinstance(value, list):
        raise AssertionError(f"{label} must be a list")
    return value


def require_dict_list(value: object, label: str) -> list[dict[str, Any]]:
    items = require_list(value, label)
    result: list[dict[str, Any]] = []
    for item in items:
        if not isinstance(item, dict):
            raise AssertionError(f"{label} entries must be objects")
        result.append(item)
    return result


def find_study_rate(rows: list[dict[str, Any]], case_name: str, mode: str, column: str) -> str:
    for row in rows:
        if row.get("case") == case_name and row.get("mode") == mode:
            value = float(require_string(row.get(column), column))
            return f"{value * 100:.2f}%"
    raise AssertionError(f"Missing study row for {case_name}/{mode}")


def load_expected_results(results_dir: Path) -> ExpectedResults:
    with (results_dir / "case_policy_metrics.csv").open(newline="", encoding="utf-8") as stream:
        study_rows = list(csv.DictReader(stream))
    study_cases = list(dict.fromkeys(require_string(row.get("case"), "study case") for row in study_rows))
    require(bool(study_cases), "Study CSV has no cases")
    default_study_case = study_cases[0]
    require(default_study_case is not None, "Default study case is missing")
    default_study_row_count = sum(1 for row in study_rows if row.get("case") == default_study_case)
    default_study_rate = find_study_rate(study_rows, default_study_case, "near", "c1")
    short_study_rate = find_study_rate(study_rows, "short", "near", "c3600")

    trunk_results = require_mapping(json.loads((results_dir / "trunk.json").read_text(encoding="utf-8")), "trunk.json")
    trunk_rows = require_dict_list(trunk_results.get("shared_vs_independent", []), "trunk rows")
    expected_trunk_count = len([row for row in trunk_rows if str(row.get("case", "")).startswith("scale_2b_")])
    summary = require_mapping(trunk_results.get("summary", {}), "trunk summary")
    raw_runs = summary.get("total_runs")
    expected_trunk_runs = int(raw_runs) if isinstance(raw_runs, (int, float)) else None

    geometry_results = require_mapping(
        json.loads((results_dir / "geometry.json").read_text(encoding="utf-8")), "geometry.json"
    )
    geometry_comparisons = require_dict_list(geometry_results.get("comparisons", []), "geometry comparisons")
    expected_geometry_count = len(geometry_comparisons)
    expected_geometry_flags = sum(1 for row in geometry_comparisons if bool(row.get("flag_gt_5pct")))

    return ExpectedResults(
        default_study_row_count=default_study_row_count,
        default_study_rate=default_study_rate,
        short_study_rate=short_study_rate,
        expected_trunk_count=expected_trunk_count,
        expected_trunk_runs=expected_trunk_runs,
        expected_geometry_count=expected_geometry_count,
        expected_geometry_flags=expected_geometry_flags,
    )


def fetch_trunk_rows(base_url: str, expected: ExpectedResults) -> list[dict[str, Any]]:
    with urllib.request.urlopen(f"{base_url}/api/trunk", timeout=10) as response:
        api_trunk = require_mapping(json.load(response), "/api/trunk response")
    rows = require_dict_list(api_trunk.get("shared_vs_independent", []), "api trunk rows")
    selected = [row for row in rows if str(row.get("case", "")).startswith("scale_2b_")]
    require(len(selected) == expected.expected_trunk_count, "API trunk row count did not match recorded results")
    require(all("weighted_1s_pct" in row for row in selected), "API trunk rows are missing weighted_1s_pct")
    return selected


def wait_for_edit_count(page: Any, expected: int) -> None:
    page.wait_for_function(
        "(count) => document.getElementById('editCountPill')?.textContent?.trim() === String(count)",
        arg=expected,
        timeout=10000,
    )


def exercise_demo_guide(page: Any) -> None:
    page.click("#browser-demo")
    page.wait_for_selector("#demo-guide[open]")
    require(page.inner_text("#demo-guide code") == "make demo", "Wrong demo command")
    page.wait_for_function("document.querySelector('#demo-guide img').naturalWidth > 0", timeout=5000)
    page.keyboard.press("Escape")
    page.wait_for_selector("#demo-guide", state="hidden")


def exercise_desktop_instrument(page: Any, screenshot_dir: Path) -> None:
    wait_for_function_bool(
        page,
        "() => document.getElementById('backendDot')?.classList.contains('is-ready')",
        15000,
        "Dashboard backend did not become ready",
    )

    exercise_demo_guide(page)
    require(page.locator("#policyTableBody tr").count() == 4, "Expected 4 routing policies")
    require(page.locator("#policyTableBody tr[role='button']").count() == 0, "Table rows must not use role=button")
    require(page.locator("#policyTableBody tr[tabindex='0']").count() == 4, "Expected focusable policy table rows")
    require(
        page.locator(".nn-canvas-legend").get_attribute("aria-hidden") is None, "Legend was hidden from assistive tech"
    )
    require(page.locator("#dashboardHelp summary").is_visible(), "Help section summary should be visible")
    help_text = page.locator("#dashboardHelp").text_content() or ""
    require(
        "Contact Graph Routing" in help_text and "delay-tolerant" in help_text,
        "Help text is missing routing explanations",
    )
    canvas_ok = page.evaluate(
        """() => {
            const c3 = document.getElementById('viewport3d');
            const cdf = document.getElementById('chartCdf');
            return c3.width > 400 && c3.height > 300 && cdf.width > 300 && cdf.height > 200;
        }"""
    )
    require(canvas_ok, "3D canvas or CDF chart failed to render")

    # Pointer changes must render even while the playback loop is paused.
    initial_clock = page.locator("#hudClock").inner_text()
    canvas = page.locator("#viewport3d")
    bounds = canvas.bounding_box()
    require(bounds is not None, "Missing orbit canvas bounds")
    start_x = bounds["x"] + bounds["width"] / 2
    start_y = bounds["y"] + bounds["height"] / 2
    before = canvas.screenshot()
    page.mouse.move(start_x, start_y)
    page.mouse.down()
    page.mouse.move(start_x + 65, start_y + 30, steps=4)
    page.mouse.up()
    require(canvas.screenshot() != before, "Orbit drag did not repaint the paused view")
    require(page.locator("#hudClock").inner_text() == initial_clock, "Dragging advanced simulation time")
    page.click("#btnResetCam")
    require(
        "5.91" in page.inner_text("#solarName") or "5.91" in page.inner_text("#solarCaption"), "Missing solar distance"
    )
    require("4.80" in page.inner_text("#solarCaption"), "Missing solar exclusion radius")
    page.click("#solarSection")
    require("outside" in page.inner_text("#solarSummary"), "Missing close-up clearance")
    page.keyboard.press("Escape")
    require(not page.is_visible("#solarDetail"), "Solar detail did not close")
    canvas.focus()
    page.keyboard.press("Shift+ArrowRight")
    require(canvas.screenshot() != before, "Keyboard pan did not redraw the sky")
    page.keyboard.press("Home")
    page.click("#btnOverhead")
    require(canvas.screenshot() != before, "Overhead view did not rotate the camera")
    for selector in ("#btnLabels", "#btnOrbits"):
        page.click(selector)
        require(page.get_attribute(selector, "aria-pressed") == "false", "Layer switch did not toggle")
        page.click(selector)
    page.select_option("#focusSelect", "earth")
    require("Earth" in page.inner_text("#hudSelection"), "Focus did not follow Earth")
    page.click("#btnResetCam")
    require(page.input_value("#focusSelect") == "system", "Camera reset left stale focus")
    page.select_option("#reqFilterStatus", "cache_hit")
    require("Local Cache Hit" in page.inner_text("#requestDetailPane"), "Stale request after filtering")
    page.select_option("#reqFilterStatus", "all")
    page.locator("#requestListBody tr").first.click()
    page.evaluate("window.scrollTo(0, 0)")
    page.click("#btnStepFwd")
    page.click("#btnStepFwd")
    page.wait_for_function(
        "(previous) => document.getElementById('hudClock')?.textContent !== previous", arg=initial_clock, timeout=5000
    )

    page.screenshot(path=str(screenshot_dir / "dashboard-redesign.png"), full_page=True)
    desktop_overflow = page.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
    require(not desktop_overflow, "Desktop horizontal overflow detected")


def exercise_2d_and_navigation(page: Any) -> None:
    page.click("#tabBtn2d")
    page.wait_for_selector("#svg2dHost svg .nn-svg-node", timeout=5000)
    require(page.locator("#svg2dHost svg .nn-svg-node").count() >= 5, "Expected at least five focusable SVG nodes")
    page.locator("#svg2dHost svg .nn-svg-node").first.focus()
    page.keyboard.press("Enter")
    page.wait_for_function(
        "() => document.getElementById('a11ySelectionBox')?.textContent?.includes('km')", timeout=5000
    )
    require("km" in page.locator("#a11ySelectionBox").inner_text(), "2D selection readout missing km")
    page.click("#tabBtn3d")

    clock_before = page.locator("#hudClock").inner_text()
    page.select_option("#speedSelect", "7200")
    page.click("#btnPlayPause")
    page.wait_for_function(
        "(previous) => document.getElementById('hudClock')?.textContent !== previous", arg=clock_before, timeout=5000
    )
    page.click("#btnPlayPause")
    page.wait_for_function("() => document.getElementById('btnPlayPause')?.textContent === 'Play'", timeout=5000)
    require(page.locator("#hudClock").inner_text() != clock_before, "Playback did not advance clock")
    page.click("#btnReplay")
    page.wait_for_function("() => document.getElementById('btnPlayPause')?.textContent === 'Pause'", timeout=5000)
    page.click("#btnPlayPause")
    page.wait_for_function("() => document.getElementById('btnPlayPause')?.textContent === 'Play'", timeout=5000)

    sidebar_pad = page.evaluate(
        """() => {
            const el = document.querySelector('#sidebarNav .nn-sidebar-body');
            const cs = getComputedStyle(el);
            return {
                top: parseFloat(cs.paddingTop),
                right: parseFloat(cs.paddingRight),
                bottom: parseFloat(cs.paddingBottom),
                left: parseFloat(cs.paddingLeft),
            };
        }"""
    )
    require(all(value >= 18 for value in sidebar_pad.values()), f"Sidebar padding too small: {sidebar_pad}")

    page.locator(".nn-rail-link[data-jump-wb='wbTabGeom']").click()
    page.wait_for_selector("#wbPaneGeometry:not(.d-none)", timeout=5000)
    page.locator(".nn-rail-link[data-jump-wb='wbTabReq']").click()
    page.wait_for_selector("#wbPaneRequests:not(.d-none)", timeout=5000)


def exercise_editor_drawer(page: Any, base_url: str) -> None:
    page.click("#btnOpenEditor")
    page.wait_for_selector("#editorDrawer.show", timeout=5000)
    require(page.locator("#editorTabs[role='tablist']").count() == 1, "Missing editor tablist")
    require(page.locator("#editorTabs button[role='tab']").count() == 6, "Expected six editor tabs")
    require(page.locator(".editor-pane[role='tabpanel']").count() == 6, "Expected six editor tabpanels")
    require(
        page.locator("#editorTabs button[aria-selected='true']").get_attribute("data-editor-tab") == "outage",
        "Initial editor tab should be outage",
    )

    # Keyboard users must be able to reach Import JSON via Tab and trigger the picker.
    page.locator("#btnExportJson").focus()
    page.keyboard.press("Tab")
    require(
        page.evaluate("() => document.activeElement?.id === 'btnImportJson'"),
        "Tab from Export JSON did not focus Import JSON button",
    )
    with page.expect_file_chooser(timeout=5000):
        page.keyboard.press("Enter")

    page.locator("#editorTabs button[data-editor-tab='outage']").focus()
    page.keyboard.press("ArrowRight")
    require(
        page.locator("#editorTabs button[data-editor-tab='station']").get_attribute("aria-selected") == "true",
        "ArrowRight should select station tab",
    )
    page.wait_for_selector("#formStation:not(.d-none)", timeout=5000)
    page.keyboard.press("ArrowLeft")
    require(
        page.locator("#editorTabs button[data-editor-tab='outage']").get_attribute("aria-selected") == "true",
        "ArrowLeft should select outage tab",
    )
    page.wait_for_selector("#formOutage:not(.d-none)", timeout=5000)

    page.locator("#formOutage button[type=submit]").click()
    wait_for_edit_count(page, 1)

    page.click("#editorTabs button[data-editor-tab='station']")
    require(page.input_value("#stParent") == "sun", "L5 station preset should default to sun")
    page.locator("#formStation button[type=submit]").click()
    wait_for_edit_count(page, 2)

    page.click("#editorTabs button[data-editor-tab='link']")
    page.fill("#lkAcquisition", "1.25")
    page.fill("#lkOverhead", "25")
    page.locator("#formLink button[type=submit]").click()
    wait_for_edit_count(page, 3)

    page.click("#editorTabs button[data-editor-tab='pop']")
    page.locator("#formPop button[type=submit]").click()
    wait_for_edit_count(page, 4)

    page.click("#editorTabs button[data-editor-tab='body']")
    require(page.is_visible("#bdPhobosPresetWrap"), "Phobos preset should be visible when Mars is present")
    require(page.input_value("#bdParent") == "mars", "Phobos preset should default parent to mars")
    page.locator("#formBody button[type=submit]").click()
    wait_for_edit_count(page, 5)

    page.click("#editorTabs button[data-editor-tab='orbit']")
    page.locator("#formOrbit button[type=submit]").click()
    wait_for_edit_count(page, 6)

    # Reject unsupported orbital parameters (e.g. eccentricity 1.2) via Rust validation.
    page.fill("#orbEcc", "1.2")
    page.evaluate("() => { const el = document.getElementById('orbEcc'); el.removeAttribute('max'); }")
    page.locator("#formOrbit button[type=submit]").click()
    page.wait_for_selector("#editError:not([hidden])", timeout=5000)
    require("eccentricity" in page.inner_text("#editError").lower(), "Expected eccentricity validation error")
    require(page.inner_text("#editCountPill").strip() == "6", "Rejected orbit edit changed edit count")

    edit_log_text = page.locator("#editLogList").inner_text()
    for expected_op in ("inject_outage", "add_station", "add_link", "add_population", "add_body", "update_"):
        require(expected_op in edit_log_text, f"Missing {expected_op} in edit log")

    # Malformed JSON sets #editError; a subsequent successful Re-run Simulation must clear it.
    page.set_input_files(
        "#importJsonInput", {"name": "incomplete.json", "mimeType": "application/json", "buffer": b"{"}
    )
    page.wait_for_selector("#editError:not([hidden])")
    require("unchanged" in page.inner_text("#editError"), "Failed import did not report error")
    require(page.inner_text("#editCountPill").strip() == "6", "Failed import changed edit count")
    with page.expect_response(
        lambda response: "/api/simulate" in response.url and response.request.method == "POST"
    ) as rerun_resp:
        page.click("#btnRunSim")
    require(rerun_resp.value.status == 200, "Re-run simulation failed after malformed import")
    page.wait_for_function("() => document.getElementById('editError')?.hidden === true", timeout=5000)

    with page.expect_download() as pending:
        page.click("#btnExportJson")
    exported = json.loads(Path(pending.value.path()).read_text(encoding="utf-8"))
    link = next(edit["link"] for edit in exported["edits"] if edit["op"] == "add_link")
    require(link["acquisition_us"] == 1_250_000, "Exported acquisition_us mismatch")
    require(link["overhead_per_mille"] == 250, "Exported overhead_per_mille mismatch")

    # Check preset geometry. L5 relay ~60 deg behind Earth, Phobos orbiting Mars.
    added_station = next(edit["station"] for edit in exported["edits"] if edit["op"] == "add_station")
    added_body = next(edit["body"] for edit in exported["edits"] if edit["op"] == "add_body")
    require(added_station["id"] == "l5_relay" and added_station["parent"] == "sun", "L5 station parent mismatch")
    require(added_body["id"] == "phobos" and added_body["parent"] == "mars", "Phobos parent mismatch")
    earth_body = next(body for body in exported["bodies"] if body["id"] == "earth")
    require(
        abs(added_station["orbit"]["raan_deg"] - earth_body["orbit"]["raan_deg"]) < 1e-6,
        "L5 station did not preserve Earth RAAN",
    )
    require(
        abs(added_station["orbit"]["arg_periapsis_deg"] - earth_body["orbit"]["arg_periapsis_deg"]) < 1e-6,
        "L5 station did not preserve Earth argument of periapsis",
    )
    sim_req = urllib.request.Request(
        f"{base_url}/api/simulate?policy=direct",
        data=json.dumps(exported).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(sim_req, timeout=15) as sim_res:
        sim_out = json.loads(sim_res.read().decode("utf-8"))
    traj_t0 = {item["id"]: item["positions"][0] for item in sim_out["trajectories"]}
    sun_p = traj_t0["sun"]
    earth_p = [traj_t0["earth"][i] - sun_p[i] for i in range(3)]
    l5_p = [traj_t0["l5_relay"][i] - sun_p[i] for i in range(3)]
    l5_dist = math.dist(l5_p, [0.0, 0.0, 0.0])
    require(1.4e8 < l5_dist < 1.6e8, f"L5 distance from Sun out of range: {l5_dist}")
    earth_ang = math.degrees(math.atan2(earth_p[1], earth_p[0]))
    l5_ang = math.degrees(math.atan2(l5_p[1], l5_p[0]))
    trailing_deg = (earth_ang - l5_ang) % 360.0
    require(55.0 <= trailing_deg <= 65.0, f"L5 relay should trail Earth by ~60 deg, got {trailing_deg:.2f} deg")
    phobos_dist_mars = math.dist(traj_t0["phobos"], traj_t0["mars"])
    require(9000.0 <= phobos_dist_mars <= 9600.0, f"Phobos distance from Mars out of range: {phobos_dist_mars}")

    # Direct Live empirical CDF at 3,000 s reflects 8/56 (~14.3%) on default scenario with active outage
    # under the corrected J2000 ecliptic obliquity frame.
    default_scenario = json.loads((ROOT_DIR / "scenarios" / "orbit_earth_mars.json").read_text(encoding="utf-8"))
    default_req = urllib.request.Request(
        f"{base_url}/api/simulate?policy=direct",
        data=json.dumps(default_scenario).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(default_req, timeout=15) as default_res:
        default_out = json.loads(default_res.read().decode("utf-8"))
    direct_cdf = default_out["policies"][0]["summary"]["cdf"]
    frac_3000 = [pt["fraction"] for pt in direct_cdf if pt["latency_s"] <= 3000.0][-1]
    require(abs(frac_3000 - (8.0 / 56.0)) < 1e-6, f"Expected 8/56 at 3000s, got {frac_3000}")

    # Large seed > MAX_SAFE_INTEGER must be rejected before posting.
    unsafe_seed_bytes = (
        json.dumps(exported).replace(f'"seed": {exported["seed"]}', '"seed": 9007199254740993', 1).encode("utf-8")
    )
    page.set_input_files(
        "#importJsonInput", {"name": "unsafe_seed.json", "mimeType": "application/json", "buffer": unsafe_seed_bytes}
    )
    page.wait_for_selector("#editError:not([hidden])", timeout=5000)
    require("safe integer" in page.inner_text("#editError").lower(), "Unsafe seed error missing safe integer message")

    # Delayed import canceled by Re-run Simulation must NOT relabel selection or state.
    original_name = page.inner_text("#scenarioName")
    original_select_val = page.input_value("#scenarioSelect")
    canceled_import = {**exported, "name": "Canceled Delayed Import"}
    first_state: dict[str, Any] = {"count": 0, "held": None}

    def delay_first_sim(route: Any) -> None:
        first_state["count"] += 1
        if first_state["count"] == 1:
            first_state["held"] = route
            return
        route.continue_()

    page.route("**/api/simulate*", delay_first_sim)
    try:
        page.set_input_files(
            "#importJsonInput",
            {
                "name": "canceled.json",
                "mimeType": "application/json",
                "buffer": json.dumps(canceled_import).encode("utf-8"),
            },
        )
        deadline = time.monotonic() + 5.0
        while first_state["held"] is None and time.monotonic() < deadline:
            page.wait_for_timeout(20)
        require(first_state["held"] is not None, "Delayed import did not issue /api/simulate")
        page.click("#btnRunSim")
        deadline = time.monotonic() + 10.0
        while first_state["count"] < 2 and time.monotonic() < deadline:
            page.wait_for_timeout(20)
        wait_for_function_bool(
            page,
            "() => document.getElementById('backendDot')?.classList.contains('is-ready')",
            10000,
            "Backend did not settle after rerun canceled delayed import",
        )
    finally:
        if first_state["held"] is not None:
            with contextlib.suppress(Exception):
                first_state["held"].continue_()
        page.unroute("**/api/simulate*", delay_first_sim)
    require(
        page.input_value("#scenarioSelect") == original_select_val,
        f"Canceled import changed dropdown to {page.input_value('#scenarioSelect')}",
    )
    require(page.inner_text("#scenarioName") == original_name, "Canceled import changed scenario heading")

    # Delayed Re-run Simulation superseded by import commits imported state and selection.
    applied_import = {**exported, "name": "Applied Delayed Import"}
    second_state: dict[str, Any] = {"count": 0, "held": None}

    def delay_rerun(route: Any) -> None:
        second_state["count"] += 1
        if second_state["count"] == 1:
            second_state["held"] = route
            return
        route.continue_()

    page.route("**/api/simulate*", delay_rerun)
    try:
        page.click("#btnRunSim")
        deadline = time.monotonic() + 5.0
        while second_state["held"] is None and time.monotonic() < deadline:
            page.wait_for_timeout(20)
        require(second_state["held"] is not None, "Delayed rerun did not issue /api/simulate")
        page.set_input_files(
            "#importJsonInput",
            {
                "name": "applied.json",
                "mimeType": "application/json",
                "buffer": json.dumps(applied_import).encode("utf-8"),
            },
        )
        page.wait_for_function(
            """() => document.getElementById("scenarioSelect").value === "imported" """, timeout=10000
        )
        wait_for_function_bool(
            page,
            "() => document.getElementById('backendDot')?.classList.contains('is-ready')",
            10000,
            "Backend did not settle after import superseded delayed rerun",
        )
    finally:
        if second_state["held"] is not None:
            with contextlib.suppress(Exception):
                second_state["held"].continue_()
        page.unroute("**/api/simulate*", delay_rerun)
    require(page.input_value("#scenarioSelect") == "imported", "Applied import did not retain imported selection")
    require(page.inner_text("#scenarioName") == "Applied Delayed Import", "Applied import heading mismatch")
    require(page.inner_text("#editCountPill").strip() == "6", "Import changed edit count")

    page.locator("#editorDrawer .btn-close").click()
    page.wait_for_function("() => !document.getElementById('editorDrawer')?.classList.contains('show')", timeout=5000)


def exercise_workbench(page: Any, expected: ExpectedResults, api_trunk_rows: list[dict[str, Any]]) -> None:
    require(page.locator("#requestListBody tr").count() >= 50, "Expected at least 50 request rows")
    require(
        page.locator("#requestListBody tr[tabindex='0']").count() == 1,
        "Request list must expose exactly one roving tab stop",
    )
    first_focusable = page.locator("#requestListBody tr[tabindex='0']").first
    first_focusable.focus()
    page.keyboard.press("ArrowDown")
    require(
        page.locator("#requestListBody tr[tabindex='0']").count() == 1, "ArrowDown must keep a single roving tab stop"
    )
    page.keyboard.press("Enter")
    page.wait_for_function(
        "() => document.getElementById('requestDetailPane')?.textContent?.includes('Request #')", timeout=5000
    )
    detail_text = page.locator("#requestDetailPane").inner_text()
    require("Request #" in detail_text, "Request detail did not render")
    require(
        "Contact wait" in detail_text and "Queue wait" in detail_text, "Contact wait and Queue wait must be distinct"
    )

    page.locator("#requestListBody tr").nth(3).click()
    selected = page.locator("#requestListBody tr.is-selected").get_attribute("data-req-id")
    choices = page.locator(".nn-request-choices button")
    require(choices.count() == 4, "Missing policy comparison")
    previous = page.input_value("#policySelect")
    page.locator('.nn-request-choices button[aria-pressed="false"]').first.click()
    require(page.input_value("#policySelect") != previous, "Policy did not change")
    require(
        page.locator("#requestListBody tr.is-selected").get_attribute("data-req-id") == selected,
        "Policy switch changed request",
    )
    page.select_option("#policySelect", "direct")
    page.select_option("#reqFilterStatus", "cache_hit")
    page.get_by_role("button", name="Show all requests").click(timeout=3000)
    require(page.input_value("#reqFilterStatus") == "all", "Empty filter did not reset")
    page.select_option("#policySelect", previous)

    page.click("#wbTabStudy")
    page.wait_for_selector("#studyBody tr")
    require(page.locator("#studyBody tr").count() == expected.default_study_row_count, "Study row count mismatch")
    require(expected.default_study_rate in page.inner_text("#studyBody"), "Default study rate missing")
    page.select_option("#studyScenario", "short")
    page.select_option("#studyDeadline", "c3600")
    page.wait_for_function(
        "(rate) => document.getElementById('studyBody')?.textContent?.includes(rate)",
        arg=expected.short_study_rate,
        timeout=5000,
    )
    page.wait_for_selector("#trunkBody tr")
    require(page.locator("#trunkBody tr").count() == expected.expected_trunk_count, "Trunk row count mismatch")
    require("Balanced (2B)" in page.inner_text("#trunkBody"), "Trunk table missing Balanced (2B)")
    if expected.expected_trunk_runs is not None:
        require(
            str(expected.expected_trunk_runs) in page.inner_text("#trunkInfo"), "Trunk info missing total run count"
        )
    require("represented users" in page.inner_text("#trunkInfo"), "Trunk info must say represented users")
    trunk_dom_rows = page.evaluate(
        """() => Array.from(document.querySelectorAll('#trunkBody tr')).map(
            (tr) => Array.from(tr.querySelectorAll('td')).map((td) => td.textContent.trim())
        )"""
    )
    require(len(trunk_dom_rows) == len(api_trunk_rows), "DOM trunk rows and API trunk rows differ in length")
    for dom_cells, api_row in zip(trunk_dom_rows, api_trunk_rows, strict=True):
        require(
            dom_cells[4] == f"{float(api_row['weighted_1s_pct']):.1f}%",
            "Trunk weighted_1s_pct mismatch between DOM and API",
        )
    page.select_option("#policySelect", "direct")
    page.click("#wbTabEvents")
    page.wait_for_selector("#eventStreamHost .nn-event-row")
    require(page.locator("#eventStreamHost .nn-event-row").count() > 0, "Event stream has no rows")
    # Clicking Created when a simultaneous Dropped event shares the same timestamp must highlight Created.
    created_seq = page.evaluate(
        """() => {
            const rows = Array.from(document.querySelectorAll('#eventStreamHost .nn-event-row'));
            const byTime = new Map();
            for (const row of rows) {
                const t = row.dataset.evTime;
                if (!byTime.has(t)) byTime.set(t, []);
                byTime.get(t).push(row);
            }
            for (const group of byTime.values()) {
                if (group.length >= 2) {
                    const first = group[0];
                    first.click();
                    return first.dataset.evSeq;
                }
            }
            return null;
        }"""
    )
    if created_seq is not None:
        active_seq = page.locator("#eventStreamHost .nn-event-row.is-active").get_attribute("data-ev-seq")
        require(
            active_seq == created_seq,
            f"Simultaneous event click highlighted seq {active_seq} instead of clicked seq {created_seq}",
        )
    page.select_option("#policySelect", previous)

    page.click("#wbTabGeom")
    page.wait_for_selector("#geomTableBody tr", timeout=10000)
    require(
        page.locator("#geomTableBody tr").count() == expected.expected_geometry_count, "Geometry row count mismatch"
    )
    geometry_text = page.locator("#geomTableBody").inner_text()
    if expected.expected_geometry_flags > 0:
        require("FLAG >5%" in geometry_text, "Expected flagged geometry row")
    else:
        require("FLAG >5%" not in geometry_text, "Unexpected flagged geometry row")

    page.click("#wbTabVerify")
    require("Routing engine checks" in page.inner_text("#wbTabVerify"), "Verify tab label mismatch")
    require("independent of the active scenario" in page.inner_text("#wbPaneVerify"), "Missing verify scope note")
    wait_for_function_bool(
        page,
        "() => document.getElementById('verifyHost')?.textContent?.includes('ALL CHECKS PASSED')",
        15000,
        "Verification report did not show ALL CHECKS PASSED",
    )


def exercise_scenario_switches(page: Any) -> None:
    for scenario_file in ("orbit_cislunar.json", "orbit_leo_mesh.json"):
        with page.expect_response(
            lambda response: "/api/simulate" in response.url and response.request.method == "POST"
        ) as simulate_response:
            page.select_option("#scenarioSelect", scenario_file)
        require(simulate_response.value.status == 200, f"Scenario switch to {scenario_file} failed")
        wait_for_function_bool(
            page,
            "() => document.getElementById('backendDot')?.classList.contains('is-ready')",
            15000,
            f"Scenario {scenario_file} did not become ready",
        )
        page.wait_for_function("() => document.querySelectorAll('#policyTableBody tr').length === 4", timeout=5000)
        require(
            page.locator("#policyTableBody tr").count() == 4, f"Expected 4 policies after switching to {scenario_file}"
        )
        if scenario_file == "orbit_cislunar.json":
            page.click("#btnOpenEditor")
            page.wait_for_selector("#editorDrawer.show", timeout=5000)
            page.click("#editorTabs button[data-editor-tab='body']")
            require(not page.is_visible("#bdPhobosPresetWrap"), "Phobos preset must be hidden when Mars is absent")
            require(page.input_value("#bdId") != "phobos", "Body preset must not be Phobos when Mars is absent")
            page.locator("#editorDrawer .btn-close").click()
            page.wait_for_function(
                "() => !document.getElementById('editorDrawer')?.classList.contains('show')", timeout=5000
            )


def wait_for_function_bool(page: Any, expression: str, timeout: int, message: str) -> None:
    page.wait_for_function(expression, timeout=timeout)
    require(bool(page.evaluate(expression)), message)


def exercise_architecture(page: Any) -> None:
    page.locator('a[href="/architecture"]').click()
    page.wait_for_selector("#diagram .node")
    exercise_demo_guide(page)
    # Exercise every step in both directions and ensure the state is reversible.
    page.evaluate("""() => {
        const get = id => document.getElementById(id);
        const choose = (id,i) => {
          get(id).selectedIndex=i;
          get(id).dispatchEvent(new Event("change"));
        };
        const snapshot=()=>[get("step"),get("route"),get("status")].map(n=>n.textContent).join("|");
        for(let i=0;i<get("scenario").options.length;i++){
          choose("scenario",i);
          const steps=[];
          for(const button of get("progress").children){
            button.click();
            if(document.querySelectorAll(".node.active").length!==2)throw Error("Missing highlighted endpoints");
            steps.push(snapshot());
          }
          for(const step of steps.reverse()){
            if(snapshot()!==step)throw Error("Step did not restore state");
            get("previous").click();
          }
          choose("depth",2);
          for(const node of get("diagram").querySelectorAll(".node")){
            node.click();
            if(get("inspector").querySelectorAll("a").length!==3)throw Error("Missing links");
            if(node.innerText!==get("inspector").querySelector("h2").innerText)throw Error("Inspector mismatch");
          }
        }
    }""")
    page.select_option("#depth", "Summary")
    page.get_by_role("button", name="Routing", exact=True).click()
    page.click("#simulate")
    page.wait_for_selector("#evidence dd", timeout=20000)
    require(page.locator("#evidence dd").count() == 4, "Expected four simulated outcomes")
    require("10.58 h" in page.inner_text("#evidence"), "Long delays should match dashboard units")
    require(page.get_attribute("#evidence a", "href") == "/#read-20", "Missing request timeline link")
    page.select_option("#speed", "2")
    page.locator("#play").press("Enter")
    page.wait_for_selector("#progress button:nth-child(2)[aria-current]", timeout=5000)
    page.click("#play")
    require(page.inner_text("#play") == "Play", "Pause did not stop playback")
    page.emulate_media(reduced_motion="reduce")
    page.click("#restart")
    page.click("#play")
    require(
        page.evaluate("document.querySelector('#lines').getAnimations({subtree:true}).length===0"), "Reduced motion"
    )
    page.click("#play")
    for width in (320, 390, 680, 768, 970, 1245):
        page.set_viewport_size({"width": width, "height": 844})
        for tab in page.locator("#views button").all():
            tab.click()
            require(
                page.evaluate("""() => {
                const bounds = document.querySelector("#diagram").getBoundingClientRect();
                const labels = [...document.querySelectorAll(".node span")].map(n=>n.getBoundingClientRect());
                return document.documentElement.scrollWidth <= innerWidth &&
                  labels.every((r,i)=>r.left>=bounds.left && r.right<=bounds.right && r.bottom<=bounds.bottom &&
                      labels.slice(i+1).every(b=>r.right<=b.left||r.left>=b.right||r.bottom<=b.top||r.top>=b.bottom));
            }"""),
                f"Clipped or overlapping explorer labels at {width}: {tab.inner_text()}",
            )


def run_desktop_smoke(
    browser: Any,
    base_url: str,
    expected: ExpectedResults,
    api_trunk_rows: list[dict[str, Any]],
    screenshot_dir: Path,
    console_errors: list[str],
    page_errors: list[str],
) -> None:
    page = browser.new_page(viewport={"width": 1440, "height": 960})
    page.on("console", lambda message: console_errors.append(message.text) if message.type == "error" else None)
    page.on("pageerror", lambda error: page_errors.append(str(error)))
    try:
        page.goto(base_url, wait_until="networkidle")
        exercise_desktop_instrument(page, screenshot_dir)
        exercise_2d_and_navigation(page)
        exercise_editor_drawer(page, base_url)
        exercise_workbench(page, expected, api_trunk_rows)
        exercise_scenario_switches(page)
        exercise_architecture(page)
    finally:
        page.close()


def run_mobile_smoke(
    browser: Any, base_url: str, screenshot_dir: Path, console_errors: list[str], page_errors: list[str]
) -> None:
    mobile = browser.new_page(viewport={"width": 390, "height": 844})
    mobile.on("console", lambda message: console_errors.append(message.text) if message.type == "error" else None)
    mobile.on("pageerror", lambda error: page_errors.append(str(error)))
    try:
        mobile.goto(base_url, wait_until="networkidle")
        wait_for_function_bool(
            mobile,
            "() => document.getElementById('backendDot')?.classList.contains('is-ready')",
            15000,
            "Mobile backend did not become ready",
        )
        initial_clock = mobile.locator("#hudClock").inner_text()
        mobile.click("#btnStepFwd")
        mobile.wait_for_function(
            "(previous) => document.getElementById('hudClock')?.textContent !== previous",
            arg=initial_clock,
            timeout=5000,
        )
        mobile_overflow = mobile.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
        require(not mobile_overflow, "Mobile horizontal overflow detected at 390px width")

        mobile.screenshot(path=str(screenshot_dir / "dashboard-mobile.png"), full_page=True)

        mobile.click("#btnMobileControls")
        mobile.wait_for_selector("#sidebarNav.show", timeout=5000)
        require(
            not mobile.evaluate("() => document.documentElement.scrollWidth > window.innerWidth"),
            "Mobile horizontal overflow detected with sidebar open",
        )
        exercise_demo_guide(mobile)
        mobile.locator("#sidebarNav #dashboardHelp summary").click()
        mobile.wait_for_function(
            "() => document.getElementById('sidebarNav')?.querySelector('#dashboardHelp')?.open === true", timeout=5000
        )
        require(
            not mobile.evaluate("() => document.documentElement.scrollWidth > window.innerWidth"),
            "Mobile horizontal overflow detected with help open",
        )
        mobile.locator("#sidebarNav .btn-close").click()
        mobile.wait_for_function(
            "() => !document.getElementById('sidebarNav')?.classList.contains('show')", timeout=5000
        )

        mobile.emulate_media(reduced_motion="reduce")
        reduced = mobile.evaluate(
            """() => ({
                matches: matchMedia('(prefers-reduced-motion: reduce)').matches,
                transition: getComputedStyle(document.querySelector('.nn-rail-link')).transitionDuration,
            })"""
        )
        require(reduced["matches"], "Reduced motion media query was not detected")
        require(reduced["transition"] in ("0s", "0ms"), f"Reduced motion left transitions: {reduced['transition']}")
    finally:
        mobile.close()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--screenshot-dir",
        type=Path,
        default=None,
        help="Directory for desktop/mobile screenshots (defaults to a temp directory).",
    )
    args = parser.parse_args(argv)
    temp_screenshot_dir = args.screenshot_dir is None
    if temp_screenshot_dir:
        screenshot_dir = Path(tempfile.mkdtemp(prefix="nearnet-dashboard-smoke-"))
    else:
        assert args.screenshot_dir is not None
        screenshot_dir = args.screenshot_dir
        screenshot_dir.mkdir(parents=True, exist_ok=True)

    expected = load_expected_results(ROOT_DIR / "results")
    port = free_port()
    base_url = f"http://127.0.0.1:{port}"
    server_proc = subprocess.Popen(
        [sys.executable, str(DASHBOARD_DIR / "server.py"), "--host", "127.0.0.1", "--port", str(port), "--quiet"],
        cwd=DASHBOARD_DIR,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )

    try:
        wait_for_health(f"{base_url}/api/health", server_proc)
        api_trunk_rows = fetch_trunk_rows(base_url, expected)
        console_errors: list[str] = []
        page_errors: list[str] = []

        with sync_playwright() as playwright:
            browser = playwright.firefox.launch(headless=True)
            try:
                run_desktop_smoke(
                    browser, base_url, expected, api_trunk_rows, screenshot_dir, console_errors, page_errors
                )
                run_mobile_smoke(browser, base_url, screenshot_dir, console_errors, page_errors)
            finally:
                browser.close()

        require(not console_errors, f"Browser console errors detected: {console_errors}")
        require(not page_errors, f"Uncaught page errors detected: {page_errors}")
        where = "cleaned up temp dir" if temp_screenshot_dir else str(screenshot_dir)
        print(
            "Playwright Firefox headless UI smoke test PASSED "
            f"(desktop + mobile, 0 overflow, 0 console/page errors; screenshots: {where})."
        )
        return 0
    finally:
        server_proc.terminate()
        try:
            server_proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            server_proc.kill()
            server_proc.wait(timeout=5)
        if temp_screenshot_dir:
            shutil.rmtree(screenshot_dir, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
