#!/usr/bin/env python3
"""
Nearnet Orbital Research Dashboard HTTP Server.
Serves locally bundled static assets (TS + Bootstrap) and invokes the real Rust `orbit` binary.
"""

from __future__ import annotations

import argparse
import csv
import ipaddress
import json
import math
import mimetypes
import os
import re
import subprocess
import sys
import threading
import traceback
from collections.abc import Callable
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, TypeGuard
from urllib.parse import ParseResult, parse_qs, urlparse

DASHBOARD_DIR = Path(__file__).resolve().parent
ROOT_DIR = DASHBOARD_DIR.parent
PUBLIC_DIR = DASHBOARD_DIR / "public"
DIST_DIR = DASHBOARD_DIR / "dist"
SCENARIOS_DIR = ROOT_DIR / "scenarios"
RESULTS_STUDY = ROOT_DIR / "results" / "case_policy_metrics.csv"
RESULTS_TRUNK = ROOT_DIR / "results" / "trunk.json"
RESULTS_GEOMETRY = ROOT_DIR / "results" / "geometry.json"

MAX_PAYLOAD_BYTES = 2_000_000
MAX_VALIDATION_DEPTH = 32
MAX_STRING_LENGTH = 4096
ORBIT_SIMULATE_TIMEOUT_S = 60
ORBIT_VERIFY_TIMEOUT_S = 30
ORBIT_BINARY_ENV = "NEARNET_ORBIT_BIN"
ORBIT_BUILD_INSTRUCTION = "run `make build-release` to build target/release/orbit"
ALLOWED_ORBIT_POLICIES = frozenset({"all", "direct", "static_dtn", "cgr", "cache_cgr"})

# Region weights used by the shared-trunk summary field `weighted_1s_pct`.
# Each entry is ((weights...), divisor); matching region counts use the weighted
# average, and all other cases or region counts use the arithmetic mean.
TRUNK_1S_WEIGHTS: dict[str, tuple[tuple[float, ...], float]] = {
    "scale_2b_tri_region": ((1.0, 0.6, 0.4), 2.0),
    "scale_2b_asymmetric_burst": ((1.5, 0.7), 2.2),
}

CSP_HEADER = (
    "default-src 'self'; "
    "style-src 'self' 'unsafe-inline'; "
    "img-src 'self' data:; "
    "object-src 'none'; "
    "base-uri 'none'; "
    "frame-ancestors 'none'"
)
MIME_OVERRIDES = {
    ".js": "application/javascript; charset=utf-8",
    ".css": "text/css; charset=utf-8",
    ".html": "text/html; charset=utf-8",
}

_ORBIT_BINARY_LOCK = threading.Lock()
_ORBIT_BINARY_CACHE: Path | None = None


class OrbitUnavailableError(RuntimeError):
    """Raised when the Rust `orbit` binary cannot be located."""


class OrbitInvocationError(RuntimeError):
    """Raised when an `orbit` invocation fails or times out with an HTTP status."""

    def __init__(self, message: str, status: int):
        super().__init__(message)
        self.status = int(status)


class ApiError(RuntimeError):
    """Raised when a request cannot be served with a clean JSON API error."""

    def __init__(self, message: str, status: int):
        super().__init__(message)
        self.status = int(status)


class QuietThreadingHTTPServer(ThreadingHTTPServer):
    """Threading HTTP server with a typed quiet flag for request logging."""

    quiet: bool = False


def _orbit_candidates() -> tuple[Path, Path]:
    return (ROOT_DIR / "target" / "release" / "orbit", ROOT_DIR / "target" / "debug" / "orbit")


def reset_orbit_binary_cache() -> None:
    """Clear the cached orbit binary path (used by tests and env overrides)."""
    global _ORBIT_BINARY_CACHE
    with _ORBIT_BINARY_LOCK:
        _ORBIT_BINARY_CACHE = None


def find_orbit_binary() -> Path:
    """Locate a prebuilt Rust `orbit` binary without ever invoking cargo."""
    global _ORBIT_BINARY_CACHE

    env_override = os.environ.get(ORBIT_BINARY_ENV)
    if env_override:
        override_path = Path(env_override).expanduser()
        if not override_path.is_file():
            raise OrbitUnavailableError(
                f"{ORBIT_BINARY_ENV} points to a missing orbit binary: {override_path}; {ORBIT_BUILD_INSTRUCTION}"
            )
        return override_path

    with _ORBIT_BINARY_LOCK:
        if _ORBIT_BINARY_CACHE is not None and _ORBIT_BINARY_CACHE.is_file():
            return _ORBIT_BINARY_CACHE
        for candidate in _orbit_candidates():
            if candidate.is_file():
                _ORBIT_BINARY_CACHE = candidate
                return candidate
        _ORBIT_BINARY_CACHE = None
        raise OrbitUnavailableError(f"orbit binary not found; {ORBIT_BUILD_INSTRUCTION}")


def _display_path(path: Path) -> str:
    try:
        return str(path.relative_to(ROOT_DIR))
    except ValueError:
        return str(path)


def _run_orbit(
    args: list[str], *, timeout_s: float, timeout_message: str, timeout_status: int, input_bytes: bytes | None = None
) -> tuple[int, bytes, str]:
    try:
        binary = find_orbit_binary()
    except OrbitUnavailableError as exc:
        raise OrbitInvocationError(str(exc), HTTPStatus.SERVICE_UNAVAILABLE) from exc

    try:
        proc = subprocess.run(
            [str(binary), *args], input=input_bytes, capture_output=True, cwd=ROOT_DIR, timeout=timeout_s, check=False
        )
    except subprocess.TimeoutExpired as exc:
        raise OrbitInvocationError(timeout_message, timeout_status) from exc
    except OSError as exc:
        raise OrbitInvocationError(f"Unable to run orbit: {exc}", HTTPStatus.SERVICE_UNAVAILABLE) from exc
    return proc.returncode, proc.stdout, proc.stderr.decode("utf-8", errors="replace")


def run_orbit_simulate(scenario_bytes: bytes, policy: str | None = None) -> tuple[int, bytes, str]:
    """Run `orbit simulate --scenario -` with optional policy filter."""
    args = ["simulate", "--scenario", "-"]
    if policy and policy != "all":
        args.extend(["--policy", policy])
    return _run_orbit(
        args,
        input_bytes=scenario_bytes,
        timeout_s=ORBIT_SIMULATE_TIMEOUT_S,
        timeout_message=f"Scenario exceeded {ORBIT_SIMULATE_TIMEOUT_S} seconds",
        timeout_status=HTTPStatus.REQUEST_TIMEOUT,
    )


def run_orbit_verify() -> tuple[int, bytes, str]:
    """Run `orbit verify` and return exit code, stdout bytes, and stderr text."""
    return _run_orbit(
        ["verify"],
        timeout_s=ORBIT_VERIFY_TIMEOUT_S,
        timeout_message=f"Verification exceeded {ORBIT_VERIFY_TIMEOUT_S} seconds",
        timeout_status=HTTPStatus.GATEWAY_TIMEOUT,
    )


def _is_finite_number(value: Any) -> TypeGuard[int | float]:
    if isinstance(value, int):
        return not isinstance(value, bool) and value.bit_length() <= 1023
    return isinstance(value, float) and math.isfinite(value)


def validate_workload(sc: object) -> None:
    """Keep the single-machine viewer bounded, including imported edits."""
    if not isinstance(sc, dict):
        raise ValueError("Scenario must be a JSON object")

    def visit(value: Any, key: str = "", depth: int = 0) -> None:
        if depth > MAX_VALIDATION_DEPTH:
            raise ValueError("Scenario nesting is too deep")
        if isinstance(value, dict):
            for field, child in value.items():
                if isinstance(field, str) and (any(char in field for char in '<>"') or len(field) > MAX_STRING_LENGTH):
                    raise ValueError("Use plain text for scenario fields")
                visit(child, field if isinstance(field, str) else key, depth + 1)
        elif isinstance(value, list):
            for child in value:
                visit(child, key, depth + 1)
        elif isinstance(value, str):
            if any(char in value for char in '<>"') or len(value) > MAX_STRING_LENGTH:
                raise ValueError("Use plain text for scenario fields")
            if key == "color" and not re.fullmatch(r"#[a-fA-F0-9]{6}", value):
                raise ValueError("Colors must be six-digit hex values")
        elif isinstance(value, bool) or value is None:
            return
        elif isinstance(value, (int, float)):
            if not _is_finite_number(value):
                raise ValueError("Scenario numbers must be finite")
        else:
            raise ValueError("Scenario contains an unsupported value")

    visit(sc)

    edits = sc.get("edits", [])
    bodies = sc.get("bodies", [])
    stations = sc.get("stations", [])
    raw_links = sc.get("links", [])
    raw_populations = sc.get("populations", [])
    for name, value in (
        ("edits", edits),
        ("bodies", bodies),
        ("stations", stations),
        ("links", raw_links),
        ("populations", raw_populations),
    ):
        if not isinstance(value, list):
            raise ValueError(f"Scenario field {name} must be an array")

    if len(edits) > 256:
        raise ValueError("Viewer limit of 256 edits, 128 nodes and 256 links")
    if any(not isinstance(edit, dict) for edit in edits):
        raise ValueError("Invalid edit entry")

    def effective(items: list[Any], kind: str) -> list[dict[str, Any]]:
        # Match Scenario::apply_edits_validated, including its first-match replacement rule.
        result: list[dict[str, Any]] = []
        first: dict[str, int] = {}
        for item in items:
            if not isinstance(item, dict):
                raise ValueError(f"Invalid {kind} entry")
            if isinstance(item.get("id"), str):
                first.setdefault(item["id"], len(result))
            result.append(item)
        for edit in edits:
            if edit.get("op") != f"add_{kind}":
                continue
            item = edit.get(kind)
            if not isinstance(item, dict):
                raise ValueError(f"Invalid {kind} edit")
            key = item.get("id")
            if isinstance(key, str) and key in first:
                result[first[key]] = item
            else:
                if isinstance(key, str):
                    first[key] = len(result)
                result.append(item)
        return result

    pops = effective(raw_populations, "population")
    links = effective(raw_links, "link")
    nodes = len(effective(bodies, "body")) + len(effective(stations, "station"))
    request_total = 0.0
    catalog_max = 1.0
    for population in pops:
        request_count = population.get("request_count")
        if not _is_finite_number(request_count):
            raise ValueError("Population entries need numeric request_count")
        if not isinstance(request_count, int) or request_count < 0:
            raise ValueError("request_count must be non-negative integers")
        request_total += float(request_count)

        catalog_size = population.get("catalog_size", 12)
        if not _is_finite_number(catalog_size):
            raise ValueError("Population entries need numeric catalog_size")
        if not isinstance(catalog_size, int) or catalog_size < 0:
            raise ValueError("catalog_size must be non-negative integers")
        if float(catalog_size) > catalog_max:
            catalog_max = float(catalog_size)

    if nodes > 128 or len(links) > 256:
        raise ValueError("Viewer limit of 256 edits, 128 nodes and 256 links")
    if request_total > 2000 or catalog_max > 10000:
        raise ValueError("Viewer limit of 2000 requests and 10000 objects per catalog")

    seed = sc.get("seed", 1)
    if not _is_finite_number(seed) or not isinstance(seed, int) or not 0 <= seed < 2**53:
        raise ValueError("seed must be a finite number (non-negative safe integer up to 9007199254740991)")

    duration = sc.get("duration_s")
    contact_step = sc.get("contact_step_s", 60)
    if not _is_finite_number(duration) or not _is_finite_number(contact_step):
        raise ValueError("duration_s and contact_step_s must be numbers")
    if not isinstance(duration, int) or not isinstance(contact_step, int) or contact_step >= 2**64:
        raise ValueError("duration_s and contact_step_s must be unsigned 64-bit integers")
    if duration < 1 or duration > 31_536_000 or contact_step < 1:
        raise ValueError("Choose a positive duration up to one year and a positive contact step")

    trajectory_samples = sc.get("trajectory_samples", 180)
    if not _is_finite_number(trajectory_samples):
        raise ValueError("trajectory_samples must be a number")
    if not isinstance(trajectory_samples, int) or trajectory_samples < 0:
        raise ValueError("trajectory_samples must be non-negative integers")
    directions = sum(2 if link.get("bidirectional", True) else 1 for link in links)
    intervals = (duration + contact_step - 1) // contact_step
    if trajectory_samples > 2000 or directions * intervals > 250_000:
        raise ValueError("Reduce the trajectory samples or increase the contact step")


def compute_weighted_1s_pct(case: str, regions: list[Any]) -> float:
    """Combine per-region shared-trunk <=1 s percentages with the documented weights."""
    values: list[float] = []
    for region in regions:
        if isinstance(region, dict):
            try:
                values.append(float(region.get("shared_1s_pct", 0.0)))
            except (TypeError, ValueError):
                values.append(0.0)
        else:
            values.append(0.0)
    if not values:
        return 0.0
    weights_spec = TRUNK_1S_WEIGHTS.get(case)
    if weights_spec is not None:
        weights, divisor = weights_spec
        if len(weights) == len(values) and divisor > 0:
            return sum(value * weight for value, weight in zip(values, weights, strict=True)) / divisor
    return sum(values) / len(values)


def enrich_trunk_payload(payload: dict[str, Any]) -> dict[str, Any]:
    """Return a copy of the trunk payload with `weighted_1s_pct` on each row."""
    enriched = dict(payload)
    summary_1s: dict[tuple[str, str], float] = {}
    case_summaries = payload.get("case_summaries")
    if isinstance(case_summaries, list):
        for entry in case_summaries:
            if not isinstance(entry, dict) or entry.get("mode") != "shared_fifo":
                continue
            case_key = entry.get("case")
            policy_key = entry.get("policy")
            frac_1s = entry.get("frac_1s_mean")
            if isinstance(case_key, str) and isinstance(policy_key, str) and _is_finite_number(frac_1s):
                summary_1s[(case_key, policy_key)] = float(frac_1s) * 100.0

    rows = payload.get("shared_vs_independent")
    if isinstance(rows, list):
        new_rows: list[Any] = []
        for row in rows:
            if not isinstance(row, dict):
                new_rows.append(row)
                continue
            row_copy = dict(row)
            case_name = str(row.get("case", ""))
            policy_name = str(row.get("policy", ""))
            if (case_name, policy_name) in summary_1s:
                row_copy["weighted_1s_pct"] = summary_1s[(case_name, policy_name)]
            else:
                regions = row.get("regions")
                if not isinstance(regions, list):
                    regions = []
                row_copy["weighted_1s_pct"] = compute_weighted_1s_pct(case_name, regions)
            new_rows.append(row_copy)
        enriched["shared_vs_independent"] = new_rows
    return enriched


def load_study_rows(path: Path) -> list[dict[str, str]]:
    """Read the recorded regional study CSV with clean API errors."""
    try:
        with path.open(newline="", encoding="utf-8") as stream:
            reader = csv.DictReader(stream)
            if not reader.fieldnames:
                raise ApiError("results/case_policy_metrics.csv is empty", HTTPStatus.SERVICE_UNAVAILABLE)
            return list(reader)
    except FileNotFoundError as exc:
        raise ApiError("results/case_policy_metrics.csv not generated yet", HTTPStatus.NOT_FOUND) from exc
    except (OSError, UnicodeDecodeError, csv.Error) as exc:
        raise ApiError(
            f"Unable to read results/case_policy_metrics.csv: {exc}", HTTPStatus.SERVICE_UNAVAILABLE
        ) from exc


def read_result_json(path: Path, name: str, missing_message: str) -> Any:
    """Read a recorded JSON result file with clean API errors."""
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError as exc:
        raise ApiError(missing_message, HTTPStatus.NOT_FOUND) from exc
    except json.JSONDecodeError as exc:
        raise ApiError(f"Invalid JSON in {name}: {exc}", HTTPStatus.SERVICE_UNAVAILABLE) from exc
    except (OSError, UnicodeDecodeError) as exc:
        raise ApiError(f"Unable to read {name}: {exc}", HTTPStatus.SERVICE_UNAVAILABLE) from exc


def scenario_files() -> list[Path]:
    """Return the allowlisted orbital scenario files in sorted order."""
    return sorted(SCENARIOS_DIR.glob("orbit*.json"))


def list_scenarios() -> list[dict[str, Any]]:
    """Enumerate orbital scenario metadata from `scenarios/orbit*.json`."""
    items: list[dict[str, Any]] = []
    for path in scenario_files():
        try:
            meta: Any = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
            print(f"Warning: skipping scenario {path.name}: {exc}", file=sys.stderr)
            continue
        if not isinstance(meta, dict):
            print(f"Warning: skipping scenario {path.name}: expected a JSON object", file=sys.stderr)
            continue
        bodies = meta.get("bodies", [])
        stations = meta.get("stations", [])
        links = meta.get("links", [])
        items.append(
            {
                "file": path.name,
                "name": meta.get("name", path.stem),
                "description": meta.get("description", ""),
                "duration_s": meta.get("duration_s", 0),
                "bodies": len(bodies) if isinstance(bodies, list) else 0,
                "stations": len(stations) if isinstance(stations, list) else 0,
                "links": len(links) if isinstance(links, list) else 0,
            }
        )
    return items


def _is_loopback_host(host: str | None) -> bool:
    if host is None:
        return False
    candidate = host.strip().lower()
    if candidate.startswith("[") and candidate.endswith("]"):
        candidate = candidate[1:-1]
    if candidate == "localhost":
        return True
    try:
        return ipaddress.ip_address(candidate).is_loopback
    except ValueError:
        return False


def _host_is_loopback(host_header: str | None) -> bool:
    if host_header is None:
        return True
    parsed = urlparse(f"http://{host_header.strip()}")
    return parsed.hostname is not None and _is_loopback_host(parsed.hostname)


def _origin_is_allowed(origin: str, host_header: str | None) -> bool:
    parsed = urlparse(origin)
    if parsed.scheme not in ("http", "https") or parsed.hostname is None:
        return False
    if not _is_loopback_host(parsed.hostname):
        return False
    return _host_is_loopback(host_header)


class DashboardHandler(BaseHTTPRequestHandler):
    """HTTP handler serving static assets and Rust-backed API endpoints."""

    # Idle socket read timeout so a stalled request line or POST body cannot pin a worker thread.
    timeout = 30

    def end_headers(self) -> None:
        self.send_header("Content-Security-Policy", CSP_HEADER)
        self.send_header("X-Content-Type-Options", "nosniff")
        super().end_headers()

    def log_message(self, fmt: str, *args: Any) -> None:
        server = self.server
        if isinstance(server, QuietThreadingHTTPServer) and server.quiet:
            return
        super().log_message(fmt, *args)

    def send_json_bytes(self, payload: bytes, status: int = 200) -> None:
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def send_json(self, obj: object, status: int = 200) -> None:
        self.send_json_bytes(json.dumps(obj).encode("utf-8"), status=status)

    def send_api_error(self, message: str, status: int) -> None:
        self.send_json({"ok": False, "error": message}, status=int(status))

    def _dispatch_api(self, handler: Callable[[ParseResult], None], parsed: ParseResult) -> None:
        try:
            if not _host_is_loopback(self.headers.get("Host")):
                raise ApiError("Non-loopback Host header is not allowed", HTTPStatus.FORBIDDEN)
            handler(parsed)
        except ApiError as exc:
            self.send_api_error(str(exc), exc.status)
        except OrbitInvocationError as exc:
            self.send_api_error(str(exc), exc.status)
        except Exception:
            # Central safety net: unexpected server bugs are logged and surface as 500s.
            traceback.print_exc(file=sys.stderr)
            self.send_api_error("Internal server error", HTTPStatus.INTERNAL_SERVER_ERROR)

    def serve_file(self, path: Path) -> None:
        if not path.exists() or not path.is_file():
            self.send_error(HTTPStatus.NOT_FOUND, "File not found")
            return
        mime = MIME_OVERRIDES.get(path.suffix) or mimetypes.guess_type(str(path))[0]
        try:
            data = path.read_bytes()
        except OSError:
            self.send_error(HTTPStatus.INTERNAL_SERVER_ERROR, "Unable to read file")
            return
        self.send_response(HTTPStatus.OK)
        self.send_header("Content-Type", mime or "application/octet-stream")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def _get_health(self, _parsed: ParseResult) -> None:
        try:
            orbit_bin = find_orbit_binary()
        except OrbitUnavailableError as exc:
            raise ApiError(str(exc), HTTPStatus.SERVICE_UNAVAILABLE) from exc
        self.send_json({"ok": True, "orbit_binary": _display_path(orbit_bin)})

    def _get_scenarios(self, _parsed: ParseResult) -> None:
        self.send_json({"scenarios": list_scenarios()})

    def _get_scenario(self, parsed: ParseResult) -> None:
        filename = parse_qs(parsed.query).get("file", [""])[0]
        if (
            not filename
            or len(filename) > 128
            or "/" in filename
            or "\\" in filename
            or not re.fullmatch(r"orbit[A-Za-z0-9_.-]*\.json", filename)
        ):
            raise ApiError("Invalid scenario filename", HTTPStatus.BAD_REQUEST)
        allowed = {path.name for path in scenario_files()}
        if filename not in allowed:
            raise ApiError("Scenario not found", HTTPStatus.NOT_FOUND)
        target = (SCENARIOS_DIR / filename).resolve()
        if target.parent != SCENARIOS_DIR.resolve() or not target.is_file():
            raise ApiError("Scenario not found", HTTPStatus.NOT_FOUND)
        try:
            data = target.read_bytes()
        except OSError as exc:
            raise ApiError(f"Unable to read scenario: {exc}", HTTPStatus.SERVICE_UNAVAILABLE) from exc
        self.send_json_bytes(data)

    def _get_study(self, _parsed: ParseResult) -> None:
        self.send_json(load_study_rows(RESULTS_STUDY))

    def _get_trunk(self, _parsed: ParseResult) -> None:
        payload = read_result_json(RESULTS_TRUNK, "results/trunk.json", "results/trunk.json not generated yet")
        if not isinstance(payload, dict):
            raise ApiError("results/trunk.json has an unexpected shape", HTTPStatus.SERVICE_UNAVAILABLE)
        self.send_json(enrich_trunk_payload(payload))

    def _get_geometry(self, _parsed: ParseResult) -> None:
        payload = read_result_json(RESULTS_GEOMETRY, "results/geometry.json", "results/geometry.json not generated yet")
        if not isinstance(payload, dict):
            raise ApiError("results/geometry.json has an unexpected shape", HTTPStatus.SERVICE_UNAVAILABLE)
        self.send_json(payload)

    def _get_verify(self, _parsed: ParseResult) -> None:
        returncode, output, stderr = run_orbit_verify()
        if returncode != 0:
            try:
                parsed = json.loads(output.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError):
                parsed = None
            if isinstance(parsed, dict) and "passed" in parsed:
                self.send_json_bytes(output)
                return
            raise ApiError(stderr or "Verification failed", HTTPStatus.INTERNAL_SERVER_ERROR)
        self.send_json_bytes(output)

    def do_GET(self) -> None:
        parsed = urlparse(self.path)
        routes: dict[str, Callable[[ParseResult], None]] = {
            "/api/health": self._get_health,
            "/api/scenarios": self._get_scenarios,
            "/api/scenario": self._get_scenario,
            "/api/study": self._get_study,
            "/api/trunk": self._get_trunk,
            "/api/geometry": self._get_geometry,
            "/api/verify": self._get_verify,
        }
        handler = routes.get(parsed.path)
        if handler is not None:
            self._dispatch_api(handler, parsed)
            return

        route = parsed.path
        if route in ("/", "/index.html"):
            self.serve_file(PUBLIC_DIR / "index.html")
            return

        if route == "/demo-preview.png":
            self.serve_file(ROOT_DIR / "output" / "demo" / "home.png")
            return

        public_assets = {
            "/demo-guide.css": "demo-guide.css",
            "/demo-guide.js": "demo-guide.js",
            "/architecture": "architecture.html",
            "/architecture.css": "architecture.css",
            "/architecture.js": "architecture.js",
            "/architecture-data.js": "architecture-data.js",
        }
        if route in public_assets:
            self.serve_file(PUBLIC_DIR / public_assets[route])
            return

        if route.startswith("/dist/"):
            target = (DIST_DIR / route[len("/dist/") :]).resolve()
            if target.is_relative_to(DIST_DIR.resolve()) and target.is_file():
                self.serve_file(target)
                return

        if route.startswith("/api/"):
            self.send_api_error("Not found", HTTPStatus.NOT_FOUND)
            return

        self.send_error(HTTPStatus.NOT_FOUND, "Not found")

    def _handle_simulate(self, parsed: ParseResult) -> None:
        origin = self.headers.get("Origin")
        if origin is not None and not _origin_is_allowed(origin, self.headers.get("Host")):
            raise ApiError("Cross-origin requests are not allowed", HTTPStatus.FORBIDDEN)

        content_type = self.headers.get("Content-Type")
        if content_type is None or content_type.split(";", 1)[0].strip().lower() != "application/json":
            raise ApiError("Content-Type must be application/json", HTTPStatus.UNSUPPORTED_MEDIA_TYPE)

        length_header = self.headers.get("Content-Length")
        try:
            length = int(length_header) if length_header is not None else 0
        except ValueError as exc:
            raise ApiError("Invalid payload size", HTTPStatus.BAD_REQUEST) from exc
        if length <= 0:
            raise ApiError("Invalid payload size", HTTPStatus.BAD_REQUEST)
        if length > MAX_PAYLOAD_BYTES:
            raise ApiError("Payload too large", HTTPStatus.REQUEST_ENTITY_TOO_LARGE)

        try:
            body = self.rfile.read(length)
        except TimeoutError as exc:
            raise ApiError("Request body timed out", HTTPStatus.REQUEST_TIMEOUT) from exc
        if len(body) != length:
            raise ApiError("Incomplete request body", HTTPStatus.BAD_REQUEST)

        raw_policy = parse_qs(parsed.query).get("policy", [None])[0]
        if raw_policy is not None and (len(raw_policy) > 32 or raw_policy not in ALLOWED_ORBIT_POLICIES):
            raise ApiError("Unknown routing policy", HTTPStatus.BAD_REQUEST)

        try:
            text = body.decode("utf-8")
        except UnicodeDecodeError as exc:
            raise ApiError(f"Invalid scenario JSON: {exc}", HTTPStatus.BAD_REQUEST) from exc
        try:
            payload: Any = json.loads(text)
        except (ValueError, RecursionError) as exc:
            raise ApiError(f"Invalid scenario JSON: {exc}", HTTPStatus.BAD_REQUEST) from exc

        try:
            validate_workload(payload)
        except ValueError as exc:
            raise ApiError(f"Invalid scenario: {exc}", HTTPStatus.BAD_REQUEST) from exc

        returncode, output, stderr = run_orbit_simulate(body, policy=raw_policy)
        if returncode != 0:
            raise ApiError(stderr or "Rust simulation failed", HTTPStatus.UNPROCESSABLE_ENTITY)
        self.send_json_bytes(output)

    def do_POST(self) -> None:
        parsed = urlparse(self.path)
        if parsed.path == "/api/simulate":
            self._dispatch_api(self._handle_simulate, parsed)
            return
        if parsed.path.startswith("/api/"):
            self.send_api_error("Not found", HTTPStatus.NOT_FOUND)
            return
        self.send_error(HTTPStatus.NOT_FOUND, "Not found")


def main() -> int:
    parser = argparse.ArgumentParser(description="Nearnet Orbital Dashboard Server")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument("--quiet", action="store_true")
    args = parser.parse_args()

    if not _is_loopback_host(args.host):
        print(
            f"Error: refusing non-loopback bind address {args.host!r}. "
            "The dashboard server is local-only and rejects non-loopback Host headers; "
            "bind to 127.0.0.1, localhost, or ::1.",
            file=sys.stderr,
            flush=True,
        )
        return 2

    try:
        orbit_bin = find_orbit_binary()
        backend_label = _display_path(orbit_bin)
    except OrbitUnavailableError as exc:
        backend_label = "unavailable"
        if not args.quiet:
            print(f"Warning: {exc}", file=sys.stderr, flush=True)

    server = QuietThreadingHTTPServer((args.host, args.port), DashboardHandler)
    server.quiet = args.quiet
    if not args.quiet:
        print(
            f"Nearnet Orbital Dashboard listening on http://{args.host}:{args.port} (Rust backend: {backend_label})",
            flush=True,
        )
        display_host = "127.0.0.1" if args.host in ("", "0.0.0.0", "::") else args.host
        print(f"Open http://{display_host}:{args.port}/ in your browser. Press Ctrl+C to stop.", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
