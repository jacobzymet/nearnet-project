"""Unit tests for dashboard/server.py helpers and HTTP endpoints.

Run from the repository root with either command:

    .venv/bin/python -m unittest dashboard/test_server.py
    .venv/bin/python dashboard/test_server.py

The module also works under `python -m unittest discover -s dashboard -p 'test_*.py'`.
It uses only the standard library and does not require the Rust `orbit` binary.
"""

from __future__ import annotations

import contextlib
import http.client
import io
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from collections.abc import Iterator
from pathlib import Path
from typing import Any
from unittest import mock
from urllib.parse import urlparse

DASHBOARD_DIR = Path(__file__).resolve().parent
if str(DASHBOARD_DIR) not in sys.path:
    sys.path.insert(0, str(DASHBOARD_DIR))

import server  # noqa: E402


def valid_scenario() -> dict[str, Any]:
    return {
        "name": "unit_test",
        "description": "Plain test scenario",
        "epoch_iso": "2026-01-01T00:00:00Z",
        "seed": 7,
        "duration_s": 3600,
        "contact_step_s": 60,
        "trajectory_samples": 180,
        "bodies": [],
        "stations": [],
        "links": [],
        "populations": [{"request_count": 12, "catalog_size": 100}],
        "outages": [],
        "edits": [],
    }


@contextlib.contextmanager
def running_server() -> Iterator[str]:
    httpd = server.QuietThreadingHTTPServer(("127.0.0.1", 0), server.DashboardHandler)
    httpd.quiet = True
    thread = threading.Thread(target=httpd.serve_forever, daemon=True)
    thread.start()
    try:
        address = httpd.server_address
        if not isinstance(address, tuple) or len(address) < 2:
            raise RuntimeError("Unexpected server address")
        host, port = address[0], address[1]
        if not isinstance(host, str) or not isinstance(port, int):
            raise RuntimeError("Unexpected server address types")
        yield f"http://{host}:{port}"
    finally:
        httpd.shutdown()
        httpd.server_close()
        thread.join(timeout=5)


def request_json(
    url: str, *, method: str = "GET", payload: bytes | None = None, headers: dict[str, str] | None = None
) -> tuple[int, Any]:
    request = urllib.request.Request(url, data=payload, method=method, headers=headers or {})
    try:
        with urllib.request.urlopen(request, timeout=5) as response:
            return response.status, json.loads(response.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:
        return exc.code, json.loads(exc.read().decode("utf-8"))


def raw_http_request(
    base_url: str, method: str, path: str, *, body: bytes | None = None, headers: dict[str, str] | None = None
) -> tuple[int, dict[str, str], bytes]:
    parsed = urlparse(base_url)
    host = parsed.hostname or "127.0.0.1"
    port = parsed.port or 80
    connection = http.client.HTTPConnection(host, port, timeout=5)
    try:
        connection.request(method, path, body=body, headers=headers or {})
        response = connection.getresponse()
        data = response.read()
        response_headers = {name.lower(): value for name, value in response.getheaders()}
        return response.status, response_headers, data
    finally:
        connection.close()


class ValidateWorkloadTests(unittest.TestCase):
    def test_accepts_valid_scenario(self) -> None:
        server.validate_workload(valid_scenario())

    def test_repeated_edits_replace_the_same_population(self) -> None:
        sc = valid_scenario()
        sc["populations"] = [{"id": "p", "request_count": 1500}]
        update = {"op": "add_population", "population": {"id": "p", "request_count": 1900}}
        sc["edits"] = [update, update]
        server.validate_workload(sc)
        sc["edits"].append({"op": "add_population", "population": {"id": "q", "request_count": 101}})
        with self.assertRaisesRegex(ValueError, "2000 requests"):
            server.validate_workload(sc)

    def test_directed_contact_intervals_and_default_step(self) -> None:
        sc = valid_scenario()
        del sc["contact_step_s"]
        sc["links"] = [{"id": "link"}]
        sc["duration_s"] = 125_000 * 60
        server.validate_workload(sc)
        sc["duration_s"] += 1
        with self.assertRaisesRegex(ValueError, "contact step"):
            server.validate_workload(sc)
        sc["edits"] = [{"op": "add_link", "link": {"id": "link", "bidirectional": False}}]
        server.validate_workload(sc)

    def test_unsigned_integer_fields(self) -> None:
        for key, value in (
            ("seed", -1),
            ("seed", 2**53),
            ("seed", 2**64),
            ("duration_s", 1.25),
            ("trajectory_samples", 2.5),
        ):
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                server.validate_workload({**valid_scenario(), key: value})
        with self.assertRaises(ValueError):
            server.validate_workload({"duration_s": 10**500})

    def test_rejects_dangerous_strings(self) -> None:
        scenario = valid_scenario()
        scenario["description"] = "<script>alert(1)</script>"
        with self.assertRaisesRegex(ValueError, "plain text"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["description"] = 'quote " here'
        with self.assertRaisesRegex(ValueError, "plain text"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["description"] = "x" * 4097
        with self.assertRaisesRegex(ValueError, "plain text"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["bodies"] = [{"color": "red"}]
        with self.assertRaisesRegex(ValueError, "six-digit hex"):
            server.validate_workload(scenario)

    def test_rejects_non_object_and_bad_shapes(self) -> None:
        with self.assertRaisesRegex(ValueError, "JSON object"):
            server.validate_workload([])
        scenario = valid_scenario()
        scenario["populations"] = "not-an-array"
        with self.assertRaisesRegex(ValueError, "must be an array"):
            server.validate_workload(scenario)
        scenario = valid_scenario()
        scenario["populations"] = [{"catalog_size": 10}]
        with self.assertRaisesRegex(ValueError, "request_count"):
            server.validate_workload(scenario)

    def test_rejects_workload_limits(self) -> None:
        scenario = valid_scenario()
        scenario["edits"] = [{"op": "inject_outage"} for _ in range(257)]
        with self.assertRaisesRegex(ValueError, "256 edits"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["populations"] = [{"request_count": 2001, "catalog_size": 10}]
        with self.assertRaisesRegex(ValueError, "2000 requests"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["populations"] = [{"request_count": 1, "catalog_size": 10001}]
        with self.assertRaisesRegex(ValueError, "10000 objects"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["duration_s"] = 0
        with self.assertRaisesRegex(ValueError, "positive duration"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["contact_step_s"] = 0
        with self.assertRaisesRegex(ValueError, "positive contact step"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["trajectory_samples"] = 2001
        with self.assertRaisesRegex(ValueError, "trajectory samples"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["links"] = [{"id": f"l{i}"} for i in range(256)]
        scenario["duration_s"] = 31_536_000
        scenario["contact_step_s"] = 1
        with self.assertRaisesRegex(ValueError, "contact step"):
            server.validate_workload(scenario)

    def test_rejects_negative_and_non_finite_numbers(self) -> None:
        scenario = valid_scenario()
        scenario["populations"] = [{"request_count": -1, "catalog_size": 10}]
        with self.assertRaisesRegex(ValueError, "request_count must be non-negative"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["trajectory_samples"] = -5
        with self.assertRaisesRegex(ValueError, "trajectory_samples must be non-negative"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["duration_s"] = float("nan")
        with self.assertRaisesRegex(ValueError, "finite"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["seed"] = True
        with self.assertRaisesRegex(ValueError, "seed must be a finite number"):
            server.validate_workload(scenario)
        scenario["seed"] = float("inf")
        with self.assertRaisesRegex(ValueError, "finite"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["populations"] = [{"request_count": True, "catalog_size": 10}]
        with self.assertRaisesRegex(ValueError, "request_count"):
            server.validate_workload(scenario)

        scenario = valid_scenario()
        scenario["description"] = "ok"
        scenario["metadata"] = {"value": object()}
        with self.assertRaisesRegex(ValueError, "unsupported"):
            server.validate_workload(scenario)

    def test_rejects_excessive_nesting(self) -> None:
        scenario = valid_scenario()
        nested: object = {"leaf": 1}
        for _ in range(40):
            nested = {"next": nested}
        scenario["deep"] = nested
        with self.assertRaisesRegex(ValueError, "too deep"):
            server.validate_workload(scenario)

    def test_rejects_negative_request_count_in_edit(self) -> None:
        scenario = valid_scenario()
        scenario["edits"] = [{"op": "add_population", "population": {"request_count": -2, "catalog_size": 1}}]
        with self.assertRaisesRegex(ValueError, "request_count must be non-negative"):
            server.validate_workload(scenario)


class TrunkWeightingTests(unittest.TestCase):
    def test_tri_region_weights(self) -> None:
        value = server.compute_weighted_1s_pct(
            "scale_2b_tri_region", [{"shared_1s_pct": 100.0}, {"shared_1s_pct": 50.0}, {"shared_1s_pct": 10.0}]
        )
        self.assertAlmostEqual(value, (100.0 * 1.0 + 50.0 * 0.6 + 10.0 * 0.4) / 2.0)

    def test_asymmetric_burst_weights(self) -> None:
        value = server.compute_weighted_1s_pct(
            "scale_2b_asymmetric_burst", [{"shared_1s_pct": 100.0}, {"shared_1s_pct": 50.0}]
        )
        self.assertAlmostEqual(value, (100.0 * 1.5 + 50.0 * 0.7) / 2.2)

    def test_arithmetic_mean_and_fallbacks(self) -> None:
        self.assertAlmostEqual(
            server.compute_weighted_1s_pct("scale_2b_balanced", [{"shared_1s_pct": 10.0}, {"shared_1s_pct": 20.0}]),
            15.0,
        )
        self.assertAlmostEqual(
            server.compute_weighted_1s_pct("scale_2b_tri_region", [{"shared_1s_pct": 10.0}, {"shared_1s_pct": 20.0}]),
            15.0,
        )
        self.assertEqual(server.compute_weighted_1s_pct("scale_2b_balanced", []), 0.0)

    def test_enrich_trunk_payload_adds_field_without_mutating_input(self) -> None:
        payload: dict[str, Any] = {
            "shared_vs_independent": [
                {
                    "case": "scale_2b_tri_region",
                    "regions": [{"shared_1s_pct": 30.0}, {"shared_1s_pct": 20.0}, {"shared_1s_pct": 10.0}],
                },
                {"case": "scale_2b_balanced", "regions": [{"shared_1s_pct": 5.0}, {"shared_1s_pct": 5.0}]},
                {"case": "scale_2b_outage_tight"},
            ],
            "summary": {"total_runs": 3},
        }
        enriched = server.enrich_trunk_payload(payload)
        rows = enriched["shared_vs_independent"]
        self.assertAlmostEqual(rows[0]["weighted_1s_pct"], (30.0 + 20.0 * 0.6 + 10.0 * 0.4) / 2.0)
        self.assertAlmostEqual(rows[1]["weighted_1s_pct"], 5.0)
        self.assertEqual(rows[2]["weighted_1s_pct"], 0.0)
        self.assertEqual(enriched["summary"], {"total_runs": 3})
        self.assertNotIn("weighted_1s_pct", payload["shared_vs_independent"][0])
        self.assertIsNot(enriched["shared_vs_independent"], payload["shared_vs_independent"])

    def test_trunk_endpoint_serves_enriched_rows(self) -> None:
        fixture = {
            "shared_vs_independent": [
                {
                    "case": "scale_2b_asymmetric_burst",
                    "policy": "near",
                    "regions": [{"name": "Mars", "shared_1s_pct": 40.0}, {"name": "Station", "shared_1s_pct": 20.0}],
                }
            ]
        }
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "trunk.json"
            path.write_text(json.dumps(fixture), encoding="utf-8")
            with mock.patch.object(server, "RESULTS_TRUNK", path):
                with running_server() as base:
                    status, payload = request_json(f"{base}/api/trunk")
        self.assertEqual(status, 200)
        row = payload["shared_vs_independent"][0]
        self.assertAlmostEqual(row["weighted_1s_pct"], (40.0 * 1.5 + 20.0 * 0.7) / 2.2)

    def test_enrich_trunk_payload_prefers_case_summaries_frac_1s_mean(self) -> None:
        payload: dict[str, Any] = {
            "case_summaries": [
                {"case": "scale_2b_asymmetric_burst", "policy": "near", "mode": "shared_fifo", "frac_1s_mean": 0.5234},
                {
                    "case": "scale_2b_asymmetric_burst",
                    "policy": "near",
                    "mode": "matched_independent",
                    "frac_1s_mean": 0.1111,
                },
            ],
            "shared_vs_independent": [
                {
                    "case": "scale_2b_asymmetric_burst",
                    "policy": "near",
                    "regions": [{"name": "Mars", "shared_1s_pct": 10.0}, {"name": "Station", "shared_1s_pct": 20.0}],
                }
            ],
        }
        enriched = server.enrich_trunk_payload(payload)
        self.assertAlmostEqual(enriched["shared_vs_independent"][0]["weighted_1s_pct"], 52.34)


class RecordedResultEndpointTests(unittest.TestCase):
    def fetch_result(self, endpoint: str, content: str | None = None, *, directory: bool = False) -> tuple[int, Any]:
        with tempfile.TemporaryDirectory() as tmp:
            filename = "study.csv" if endpoint == "study" else "geometry.json"
            path = Path(tmp) if directory else Path(tmp) / filename
            if content is not None:
                path.write_text(content, encoding="utf-8")
            with mock.patch.object(server, f"RESULTS_{endpoint.upper()}", path), running_server() as base:
                return request_json(f"{base}/api/{endpoint}")

    def test_study_missing_returns_404_json(self) -> None:
        status, payload = self.fetch_result("study")
        self.assertEqual(status, 404)
        self.assertFalse(payload["ok"])
        self.assertIn("not generated yet", payload["error"])

    def test_study_unreadable_returns_503_json(self) -> None:
        status, payload = self.fetch_result("study", directory=True)
        self.assertEqual(status, 503)
        self.assertFalse(payload["ok"])
        self.assertIn("Unable to read", payload["error"])

    def test_study_existing_csv_returns_rows(self) -> None:
        status, payload = self.fetch_result("study", "case,mode,c1\nnominal,direct,0.5\n")
        self.assertEqual(status, 200)
        self.assertEqual(payload, [{"case": "nominal", "mode": "direct", "c1": "0.5"}])

    def test_geometry_missing_returns_404_json(self) -> None:
        status, payload = self.fetch_result("geometry")
        self.assertEqual(status, 404)
        self.assertFalse(payload["ok"])
        self.assertIn("geometry.json", payload["error"])

    def test_geometry_existing_json_returns_payload(self) -> None:
        fixture = {"schema_version": "1", "comparisons": []}
        status, payload = self.fetch_result("geometry", json.dumps(fixture))
        self.assertEqual(status, 200)
        self.assertEqual(payload, fixture)

    def test_geometry_invalid_json_returns_503_json(self) -> None:
        status, payload = self.fetch_result("geometry", "{invalid")
        self.assertEqual(status, 503)
        self.assertFalse(payload["ok"])
        self.assertIn("Invalid JSON", payload["error"])


class ScenarioEndpointTests(unittest.TestCase):
    def test_scenario_filename_validation_and_missing(self) -> None:
        with running_server() as base:
            status, payload = request_json(f"{base}/api/scenario?file=../secret.json")
            self.assertEqual(status, 400)
            self.assertFalse(payload["ok"])
            self.assertIn("Invalid scenario filename", payload["error"])
            status, payload = request_json(f"{base}/api/scenario?file=secret.json")
            self.assertEqual(status, 400)
            self.assertIn("Invalid scenario filename", payload["error"])
            status, payload = request_json(f"{base}/api/scenario?file=orbit_missing.json")
            self.assertEqual(status, 404)
            self.assertFalse(payload["ok"])
            self.assertIn("Scenario not found", payload["error"])

    def test_scenario_success_respects_allowlist(self) -> None:
        fixture = {"name": "Temp Scenario", "description": "test"}
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            (directory / "orbit_test.json").write_text(json.dumps(fixture), encoding="utf-8")
            (directory / "other.json").write_text(json.dumps(fixture), encoding="utf-8")
            with mock.patch.object(server, "SCENARIOS_DIR", directory):
                with running_server() as base:
                    status, payload = request_json(f"{base}/api/scenario?file=orbit_test.json")
                    other_status, other_payload = request_json(f"{base}/api/scenario?file=other.json")
        self.assertEqual(status, 200)
        self.assertEqual(payload, fixture)
        self.assertEqual(other_status, 400)
        self.assertFalse(other_payload["ok"])

    def test_scenarios_listing_skips_bad_files_with_stderr_warning(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            (directory / "orbit_good.json").write_text(
                json.dumps(
                    {
                        "name": "Good",
                        "description": "desc",
                        "duration_s": 10,
                        "bodies": [{}],
                        "stations": [],
                        "links": [{}, {}],
                    }
                ),
                encoding="utf-8",
            )
            (directory / "orbit_bad.json").write_text("{broken", encoding="utf-8")
            (directory / "orbit_array.json").write_text("[]", encoding="utf-8")
            (directory / "other.json").write_text("{}", encoding="utf-8")
            stderr = io.StringIO()
            with mock.patch.object(server, "SCENARIOS_DIR", directory):
                with contextlib.redirect_stderr(stderr):
                    items = server.list_scenarios()
            messages = stderr.getvalue()
        self.assertEqual(len(items), 1)
        self.assertEqual(
            items[0],
            {
                "file": "orbit_good.json",
                "name": "Good",
                "description": "desc",
                "duration_s": 10,
                "bodies": 1,
                "stations": 0,
                "links": 2,
            },
        )
        self.assertIn("orbit_bad.json", messages)
        self.assertIn("orbit_array.json", messages)


class HealthAndStaticTests(unittest.TestCase):
    def test_health_success(self) -> None:
        binary = server.ROOT_DIR / "target" / "release" / "orbit"
        with mock.patch.object(server, "find_orbit_binary", return_value=binary):
            with running_server() as base:
                status, payload = request_json(f"{base}/api/health")
        self.assertEqual(status, 200)
        self.assertTrue(payload["ok"])
        self.assertEqual(payload["orbit_binary"], "target/release/orbit")

    def test_health_unavailable_returns_503_json(self) -> None:
        with mock.patch.object(
            server,
            "find_orbit_binary",
            side_effect=server.OrbitUnavailableError("orbit binary not found; run `make build-release`"),
        ):
            with running_server() as base:
                status, payload = request_json(f"{base}/api/health")
        self.assertEqual(status, 503)
        self.assertFalse(payload["ok"])
        self.assertIn("make build-release", payload["error"])

    def test_csp_and_nosniff_headers(self) -> None:
        with running_server() as base:
            status, headers, _body = raw_http_request(base, "GET", "/")
            self.assertEqual(status, 200)
            self.assertEqual(headers.get("content-security-policy"), server.CSP_HEADER)
            self.assertEqual(headers.get("x-content-type-options"), "nosniff")
            status, headers, _body = raw_http_request(base, "GET", "/api/scenarios")
            self.assertEqual(status, 200)
            self.assertEqual(headers.get("content-security-policy"), server.CSP_HEADER)

    def test_dist_static_serving_and_traversal(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp)
            (dist / "app.js").write_text("console.log('ok');", encoding="utf-8")
            with mock.patch.object(server, "DIST_DIR", dist):
                with running_server() as base:
                    status, headers, body = raw_http_request(base, "GET", "/dist/app.js")
                    self.assertEqual(status, 200)
                    self.assertIn("javascript", headers.get("content-type", ""))
                    self.assertEqual(body, b"console.log('ok');")
                    for path in ("/dist/../server.py", "/dist/%2e%2e/server.py"):
                        status, _headers, body = raw_http_request(base, "GET", path)
                        self.assertEqual(status, 404)
                        self.assertNotIn(b"DashboardHandler", body)

    def test_unknown_api_returns_json_404(self) -> None:
        with running_server() as base:
            status, payload = request_json(f"{base}/api/unknown")
        self.assertEqual(status, 404)
        self.assertFalse(payload["ok"])
        self.assertEqual(payload["error"], "Not found")


def post_simulation(
    base: str, body: bytes, *, query: str = "", headers: dict[str, str] | None = None
) -> tuple[int, Any]:
    if headers is None:
        headers = {"Content-Type": "application/json"}
    return request_json(f"{base}/api/simulate{query}", method="POST", payload=body, headers=headers)


class OrbitInvocationTests(unittest.TestCase):
    def tearDown(self) -> None:
        server.reset_orbit_binary_cache()

    def test_verify_timeout_becomes_invocation_error(self) -> None:
        with mock.patch.object(server, "find_orbit_binary", return_value=Path("/bin/true")):
            with mock.patch.object(
                server.subprocess, "run", side_effect=subprocess.TimeoutExpired(["orbit", "verify"], 30)
            ):
                with self.assertRaises(server.OrbitInvocationError) as caught:
                    server.run_orbit_verify()
        self.assertEqual(caught.exception.status, 504)
        self.assertIn("exceeded 30 seconds", str(caught.exception))

    def test_simulate_timeout_becomes_invocation_error(self) -> None:
        with mock.patch.object(server, "find_orbit_binary", return_value=Path("/bin/true")):
            with mock.patch.object(
                server.subprocess, "run", side_effect=subprocess.TimeoutExpired(["orbit", "simulate"], 60)
            ):
                with self.assertRaises(server.OrbitInvocationError) as caught:
                    server.run_orbit_simulate(b"{}")
        self.assertEqual(caught.exception.status, 408)
        self.assertIn("exceeded 60 seconds", str(caught.exception))

    def test_missing_binary_becomes_invocation_error(self) -> None:
        with mock.patch.object(
            server,
            "find_orbit_binary",
            side_effect=server.OrbitUnavailableError("orbit binary not found; run `make build-release`"),
        ):
            with self.assertRaises(server.OrbitInvocationError) as caught:
                server.run_orbit_verify()
        self.assertEqual(caught.exception.status, 503)
        self.assertIn("orbit binary not found", str(caught.exception))

    def test_verify_endpoint_returns_json_error_on_timeout(self) -> None:
        with mock.patch.object(
            server, "run_orbit_verify", side_effect=server.OrbitInvocationError("Verification exceeded 30 seconds", 504)
        ):
            with running_server() as base:
                status, payload = request_json(f"{base}/api/verify")
        self.assertEqual(status, 504)
        self.assertFalse(payload["ok"])
        self.assertIn("Verification exceeded 30 seconds", payload["error"])

    def test_verify_endpoint_returns_output(self) -> None:
        output = b'{"passed": true, "checks": []}'
        with mock.patch.object(server, "run_orbit_verify", return_value=(0, output, "")):
            with running_server() as base:
                status, payload = request_json(f"{base}/api/verify")
        self.assertEqual(status, 200)
        self.assertTrue(payload["passed"])

    def test_find_orbit_binary_fails_fast_without_cargo_build(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            with mock.patch.object(server, "ROOT_DIR", Path(tmp)):
                server.reset_orbit_binary_cache()
                with mock.patch.object(server.subprocess, "run") as run_mock:
                    with self.assertRaisesRegex(server.OrbitUnavailableError, "make build-release"):
                        server.find_orbit_binary()
                    run_mock.assert_not_called()

    def test_find_orbit_binary_prefers_release_and_env_override(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            debug = root / "target" / "debug" / "orbit"
            release = root / "target" / "release" / "orbit"
            debug.parent.mkdir(parents=True)
            release.parent.mkdir(parents=True)
            debug.write_text("debug", encoding="utf-8")
            with mock.patch.object(server, "ROOT_DIR", root):
                server.reset_orbit_binary_cache()
                self.assertEqual(server.find_orbit_binary(), debug)
            release.write_text("release", encoding="utf-8")
            with mock.patch.object(server, "ROOT_DIR", root):
                server.reset_orbit_binary_cache()
                self.assertEqual(server.find_orbit_binary(), release)
            override = root / "custom-orbit"
            override.write_text("override", encoding="utf-8")
            with mock.patch.dict(os.environ, {server.ORBIT_BINARY_ENV: str(override)}):
                server.reset_orbit_binary_cache()
                self.assertEqual(server.find_orbit_binary(), override)
            with mock.patch.dict(os.environ, {server.ORBIT_BINARY_ENV: str(root / "missing-orbit")}):
                server.reset_orbit_binary_cache()
                with self.assertRaisesRegex(server.OrbitUnavailableError, "missing orbit binary"):
                    server.find_orbit_binary()

    def test_simulate_endpoint_rejects_unknown_policy_and_maps_orbit_errors(self) -> None:
        body = json.dumps(valid_scenario()).encode("utf-8")
        headers = {"Content-Type": "application/json"}
        with running_server() as base:
            status, payload = post_simulation(base, body, headers=headers, query="?policy=bogus")
            self.assertEqual(status, 400)
            self.assertFalse(payload["ok"])
            self.assertIn("Unknown routing policy", payload["error"])

            with mock.patch.object(
                server,
                "run_orbit_simulate",
                side_effect=server.OrbitInvocationError("Scenario exceeded 60 seconds", 408),
            ):
                status, payload = post_simulation(base, body, headers=headers, query="?policy=direct")
            self.assertEqual(status, 408)
            self.assertIn("exceeded 60 seconds", payload["error"])

    def test_simulate_success_and_nonzero_exit(self) -> None:
        body = json.dumps(valid_scenario()).encode("utf-8")
        headers = {"Content-Type": "application/json"}
        output = b'{"scenario": {}, "duration_us": 1}'
        with running_server() as base:
            with mock.patch.object(server, "run_orbit_simulate", return_value=(0, output, "")):
                status, payload = post_simulation(base, body, headers=headers)
            self.assertEqual(status, 200)
            self.assertEqual(payload, {"scenario": {}, "duration_us": 1})
            with mock.patch.object(server, "run_orbit_simulate", return_value=(1, b"", "bad input")):
                status, payload = post_simulation(base, body, headers=headers)
            self.assertEqual(status, 422)
            self.assertFalse(payload["ok"])
            self.assertEqual(payload["error"], "bad input")

    def test_simulate_validates_ct_origin_json_and_size(self) -> None:
        body = json.dumps(valid_scenario()).encode("utf-8")
        with running_server() as base:
            status, payload = post_simulation(base, body, headers={})
            self.assertEqual(status, 415)
            self.assertFalse(payload["ok"])
            self.assertIn("Content-Type", payload["error"])

            status, payload = post_simulation(base, body, headers={"Content-Type": "text/plain"})
            self.assertEqual(status, 415)

            status, payload = post_simulation(
                base, body, headers={"Content-Type": "application/json", "Origin": "https://evil.example"}
            )
            self.assertEqual(status, 403)
            self.assertFalse(payload["ok"])
            self.assertIn("Cross-origin", payload["error"])

            loopback_origin = base
            with mock.patch.object(server, "run_orbit_simulate", return_value=(0, b"{}", "")):
                status, payload = post_simulation(
                    base, body, headers={"Content-Type": "application/json; charset=utf-8", "Origin": loopback_origin}
                )
            self.assertEqual(status, 200)
            self.assertEqual(payload, {})

            status, payload = post_simulation(base, b"{")
            self.assertEqual(status, 400)
            self.assertIn("Invalid scenario JSON", payload["error"])

            bad_scenario = valid_scenario()
            bad_scenario["trajectory_samples"] = -1
            status, payload = post_simulation(base, json.dumps(bad_scenario).encode("utf-8"))
            self.assertEqual(status, 400)
            self.assertIn("trajectory_samples", payload["error"])

            status, payload = post_simulation(
                base, body, headers={"Content-Type": "application/json", "Origin": "null"}
            )
            self.assertEqual(status, 403)

        with running_server() as base:
            too_large_headers = {
                "Content-Type": "application/json",
                "Content-Length": str(server.MAX_PAYLOAD_BYTES + 1),
            }
            status, _headers, raw = raw_http_request(base, "POST", "/api/simulate", headers=too_large_headers)
            self.assertEqual(status, 413)
            self.assertIn(b"Payload too large", raw)

            status, _headers, raw = raw_http_request(
                base,
                "POST",
                "/api/simulate",
                body=body,
                headers={"Content-Type": "application/json", "Content-Length": "not-a-number"},
            )
            self.assertEqual(status, 400)
            self.assertIn(b"Invalid payload size", raw)

    def test_unexpected_simulate_bug_returns_500_not_400(self) -> None:
        body = json.dumps(valid_scenario()).encode("utf-8")
        stderr = io.StringIO()
        with mock.patch.object(server, "validate_workload", side_effect=RuntimeError("boom")):
            with contextlib.redirect_stderr(stderr):
                with running_server() as base:
                    status, payload = post_simulation(base, body)
        self.assertEqual(status, 500)
        self.assertFalse(payload["ok"])
        self.assertEqual(payload["error"], "Internal server error")
        self.assertIn("RuntimeError", stderr.getvalue())

    def test_loopback_host_helper(self) -> None:
        self.assertTrue(server._is_loopback_host("127.0.0.1"))
        self.assertTrue(server._is_loopback_host("localhost"))
        self.assertTrue(server._is_loopback_host("::1"))
        self.assertFalse(server._is_loopback_host("0.0.0.0"))
        self.assertFalse(server._is_loopback_host("192.168.1.10"))

    def test_main_refuses_non_loopback_bind(self) -> None:
        for host in ("0.0.0.0", "192.168.1.10"):
            stderr = io.StringIO()
            with (
                mock.patch.object(sys, "argv", ["server.py", "--host", host]),
                mock.patch.object(server, "QuietThreadingHTTPServer") as srv_cls,
                contextlib.redirect_stderr(stderr),
            ):
                rc = server.main()
            self.assertEqual(rc, 2)
            self.assertIn("refusing non-loopback bind", stderr.getvalue())
            srv_cls.assert_not_called()

    def test_host_rebinding_rejected_and_failed_verify_preserves_report(self) -> None:
        failed_report = b'{"passed": false, "checks": [{"name": "cgr", "passed": false}]}'
        with running_server() as base:
            status, _headers, raw = raw_http_request(base, "GET", "/api/verify", headers={"Host": "evil.example:8765"})
            self.assertEqual(status, 403)
            self.assertIn(b"Non-loopback Host", raw)

            with mock.patch.object(server, "run_orbit_verify", return_value=(1, failed_report, "")):
                status, _headers, raw = raw_http_request(base, "GET", "/api/verify")
            self.assertEqual(status, 200)
            self.assertEqual(json.loads(raw.decode("utf-8"))["passed"], False)


if __name__ == "__main__":
    unittest.main()
