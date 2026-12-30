"""Regression checks for evidence validators and shared lab helpers."""

from __future__ import annotations

import hashlib
import json
import subprocess as sp
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any

from _shared import (
    REPO_ROOT,
    CheckError,
    display_path,
    python_command,
    require,
    run_captured,
    run_cmd,
    sanitize_command,
    sanitize_metadata,
    sha256_file,
    terminate_process,
    wait_until,
)
from analysis.constants import MIRROR_POLICIES, POLICY_ORDER
from analysis.csv_export import write_csv
from analysis.latex import render_evaluation_tex
from analysis.metrics import RESOURCE_COUNTS, Samples, extract_cell_summary
from analysis.stats import mix64, paired_t_ci, verify_task_stream
from evidence import (
    DEFAULT_MANIFEST_NAMES,
    REQUIRED_RESULT_NAMES,
    _trunk_rows,
    check_paper_and_doc_sync,
    check_recorded_inputs,
    check_recorded_results,
    classify_probe,
    validate_failover,
    validate_live_archive,
    validate_manifest_inputs,
    validate_recorded_paths,
    validate_trunk,
)


class HorizonsTests(unittest.TestCase):
    def test_relative_orbit_uses_horizons_keplerian_gm(self) -> None:
        from validate_horizons import parse_elements

        block = "$$SOE\nEC= 0.06 A= 384468 IN= 5 OM= 340 W= 101 MA= 346\n$$EOE"
        header = "Keplerian GM    : 4.0350323562548013E+05 km^3/s^2\n"
        moon = parse_elements(header + block)
        for name in ("orbit_cislunar", "orbit_earth_mars"):
            scenario = json.loads((REPO_ROOT / f"scenarios/{name}.json").read_text())
            body = next(b for b in scenario["bodies"] if b["id"] == "moon")
            self.assertAlmostEqual(body["orbit"]["mu_km3_s2"], moon["mu_km3_s2"])
        for invalid in ("", "Keplerian GM : -1 km^3/s^2\n", header.replace("km", "au")):
            with self.assertRaises(ValueError):
                parse_elements(invalid + block)


class PhysicalProbeTests(unittest.TestCase):
    probe = dict(light_us=182_000_000, completed=False, outcome="Page.goto: NS_ERROR_NET_TIMEOUT", seconds=30.36)
    deadline = "Page.goto: Timeout 75000ms exceeded."

    def test_native_and_censored_are_distinct(self) -> None:
        self.assertEqual(classify_probe(self.probe), "browser")
        self.assertEqual(classify_probe(dict(self.probe, outcome=self.deadline, seconds=75.004)), "censored")

    def test_reject_other_failures_and_impossible_timings(self) -> None:
        changes: list[dict[str, Any]] = [
            {"outcome": "Page.goto: SSL_ERROR_BAD_CERT_DOMAIN"},
            {"outcome": "Page.goto: NS_ERROR_PROXY_CONNECTION_REFUSED"},
            {"outcome": self.deadline, "seconds": 2},
            {"outcome": self.deadline, "seconds": 182},
            {"seconds": 0},
            {"seconds": 75},
            {"completed": True},
            {"light_us": 40_000},
        ]
        for change in changes:
            with self.subTest(change=change), self.assertRaises(ValueError):
                classify_probe(dict(self.probe, **change))


class AcceptanceEvidenceTests(unittest.TestCase):
    failover = dict(
        passed=True,
        denied_without_fallback=True,
        local_withdrawal_blocked=True,
        both_offline_blocked=True,
        primary_reselected=True,
        ordinary_local_without_bridge=True,
        writes=1,
        lost_reply="uncertain",
        primary_cold_bytes=6700,
        primary_bytes_before_loss=13281,
        backup_cold_bytes=0,
        backup_bytes_before_loss=0,
        backup_bytes=8035,
        primary_s=0.27,
        failover_s=0.22,
        recovery_s=0.23,
    )
    live: dict[str, Any] = {
        "pass": True,
        "separate_live_store_from_cli": True,
        "seeded_fixture_explicitly_labeled": True,
        "initial_mars_items": 0,
        "initial_mars_http_status": 404,
        "delivered_version": 1,
        "delivered_earth_to_relay_bytes": 1545,
        "delivered_relay_to_mars_bytes": 1545,
        "offline_hit_status": 200,
        "offline_hit_browser_bytes": 0,
        "offline_search_found_live_doc": True,
        "revoked_while_disconnected_relay_queued_items": 1,
        "revoked_while_disconnected_relay_queued_bytes": 776,
        "revoked_while_disconnected_mars_still_served": True,
        "reconnected_relay_queued_items": 0,
        "after_reconnect_http_status": 410,
        "unlisted_audience_mars_status": "acl_serve_denied",
        "private_markers_absent_from_live_carriage": True,
    }

    def test_failover_rejects_duplicate_write_or_policy_bypass(self) -> None:
        validate_failover(self.failover)
        bad_cases: list[dict[str, Any]] = [
            {"primary_cold_bytes": 0},
            {"primary_cold_bytes": 13281},
            {"writes": 2},
            {"lost_reply": "confirmed"},
            {"denied_without_fallback": False},
            {"ordinary_local_without_bridge": False},
        ]
        for bad in bad_cases:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                validate_failover(dict(self.failover, **bad))

    def test_live_archive_rejects_nonempty_start_or_unrevoked_reconnect(self) -> None:
        validate_live_archive(self.live)
        bad_cases: list[dict[str, Any]] = [
            {"initial_mars_items": 1},
            {"after_reconnect_http_status": 200},
            {"offline_hit_browser_bytes": 10},
            {"separate_live_store_from_cli": False},
        ]
        for bad in bad_cases:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                validate_live_archive(dict(self.live, **bad))

    def test_trunk_rejects_under_scale_or_failed_check(self) -> None:
        good = {
            "summary": {"all_passed": True, "max_represented_users": 2_000_000_000},
            "checks": {
                k: {"pass": True}
                for k in (
                    "all_conservation_passed",
                    "determinism_verified",
                    "memory_bounded_2b",
                    "two_billion_scale_verified",
                    "overlap_fidelity_verified",
                    "shared_vs_independent_effects_verified",
                )
            },
            "overlap_summary": {"max_task_start_diff": 0, "pairs_evaluated": 100},
            "execution": {"determinism_match": True},
        }
        validate_trunk(good)
        bad_scale = dict(good, summary={"all_passed": True, "max_represented_users": 1_000})
        with self.assertRaises(ValueError):
            validate_trunk(bad_scale)
        bad_det = dict(good, execution={"determinism_match": False})
        with self.assertRaises(ValueError):
            validate_trunk(bad_det)


class ManifestInputValidationTests(unittest.TestCase):
    def test_detects_stale_and_missing_inputs_for_supported_schemas(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / "lab" / "example.py"
            source.parent.mkdir(parents=True)
            source.write_text("value = 1\n")
            digest = sha256_file(source)

            direct = {"inputs": {"lab/example.py": digest}}
            self.assertEqual(validate_manifest_inputs(direct, root), [])

            hashed = {"input_hashes": {"lab/example.py": digest}}
            self.assertEqual(validate_manifest_inputs(hashed, root), [])

            demo = {"meta": {"input_hashes": {"lab/example.py": digest}}}
            self.assertEqual(validate_manifest_inputs(demo, root), [])

            profiles = {
                "flow": {"inputs": {"lab/example.py": digest}},
                "packet": {"inputs": {"lab/example.py": digest}},
            }
            self.assertEqual(validate_manifest_inputs(profiles, root), [])

            geometry = {"environment": {"orbit_binary": "target/debug/orbit"}, "data_hashes": {}}
            binary = root / "target" / "debug" / "orbit"
            binary.parent.mkdir(parents=True)
            binary.write_bytes(b"orbit")
            geometry["data_hashes"]["orbit_binary_sha256"] = sha256_file(binary)
            self.assertEqual(validate_manifest_inputs(geometry, root), [])

            source.write_text("value = 2\n")
            stale = validate_manifest_inputs(direct, root)
            self.assertEqual(len(stale), 1)
            self.assertIn("stale recorded input: lab/example.py", stale[0])

            missing = validate_manifest_inputs({"inputs": {"lab/missing.py": digest}}, root)
            self.assertEqual(len(missing), 1)
            self.assertIn("missing recorded input: lab/missing.py", missing[0])

            nested_stale = validate_manifest_inputs(profiles, root)
            self.assertEqual(len(nested_stale), 2)
            self.assertTrue(all(err.startswith("flow: ") for err in nested_stale[:1]))
            self.assertTrue(all(err.startswith("packet: ") for err in nested_stale[1:]))

    def test_check_recorded_inputs_reads_results_manifests(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / "lab" / "example.py"
            source.parent.mkdir(parents=True)
            source.write_text("value = 1\n")
            results = root / "results"
            results.mkdir()
            digest = sha256_file(source)
            (results / "pilot.json").write_text(json.dumps({"inputs": {"lab/example.py": digest}}))
            self.assertEqual(check_recorded_inputs(root, ["pilot"]), [])

            source.write_text("value = 2\n")
            errors = check_recorded_inputs(root, ["pilot", "missing"])
            self.assertEqual(len(errors), 2)
            self.assertIn("pilot: stale recorded input: lab/example.py", errors[0])
            self.assertIn("missing: missing manifest results/missing.json", errors[1])

    def test_rejects_non_relative_recorded_input(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            errors = validate_manifest_inputs({"inputs": {"/absolute/path.py": "0" * 64}}, Path(tmp))
        self.assertEqual(len(errors), 1)
        self.assertIn("non-repo-relative recorded input", errors[0])

    def test_skips_compiled_binary_hashes_and_flags_absolute_host_paths(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            manifest = {
                "inputs": {"src/lib.rs": "0" * 64},
                "binary": {"path": "target/release/trunk", "sha256": "1" * 64},
            }
            errors = validate_manifest_inputs(manifest, root)
            self.assertEqual(len(errors), 1)
            self.assertIn("missing recorded input: src/lib.rs", errors[0])
            self.assertFalse(any("target/release/trunk" in error for error in errors))

        absolute = {"command": ["/Users/example/.venv/bin/python", "lab/trunk.py"]}
        path_errors = validate_recorded_paths(absolute)
        self.assertEqual(len(path_errors), 1)
        self.assertIn("absolute recorded path", path_errors[0])


class SharedHelperTests(unittest.TestCase):
    def test_require_raises_check_error(self) -> None:
        require(True, "unused")
        with self.assertRaises(CheckError):
            require(False, "expected failure")
        with self.assertRaises(ValueError):
            require(0, "falsy value")

    def test_path_and_command_sanitization(self) -> None:
        self.assertEqual(display_path(REPO_ROOT / "lab" / "pilot.py", REPO_ROOT), "lab/pilot.py")
        with tempfile.TemporaryDirectory() as tmp:
            outside = Path(tmp) / "nearnet-example.txt"
            self.assertEqual(display_path(outside, REPO_ROOT), "nearnet-example.txt")

            interpreter = python_command(REPO_ROOT)
            self.assertFalse(Path(interpreter).is_absolute())
            command = sanitize_command(
                [sys.executable, str(REPO_ROOT / "lab" / "replay.py"), f"--out={Path(tmp) / 'out.json'}"], REPO_ROOT
            )
        self.assertEqual(command[0], interpreter)
        self.assertEqual(command[1], "lab/replay.py")
        self.assertEqual(command[2], "--out=out.json")
        self.assertTrue(all(not Path(token).is_absolute() for token in command))

        metadata = sanitize_metadata(
            {
                "command": [str(REPO_ROOT / "lab" / "trunk.py")],
                "path": str(Path.home() / "outside.txt"),
                "nested": {"note": f"{REPO_ROOT}/lab/pilot.py"},
            },
            REPO_ROOT,
        )
        self.assertEqual(metadata["command"], ["lab/trunk.py"])
        self.assertEqual(metadata["path"], "outside.txt")
        self.assertEqual(metadata["nested"]["note"], "lab/pilot.py")

    def test_wait_until_returns_boolean_contract(self) -> None:
        self.assertTrue(wait_until(lambda: True, timeout_s=0.1, poll_s=0.005))
        self.assertFalse(wait_until(lambda: False, timeout_s=0.01, poll_s=0.002))


def _write_valid_results(root: Path, *, dirty: bool = False) -> None:
    results = root / "results"
    results.mkdir(exist_ok=True)
    inputs = {"src/lib.rs": "a" * 64}
    for name in REQUIRED_RESULT_NAMES:
        payload: Any = {"ok": True}
        if name == "profiles":
            payload = {fid: {"inputs": inputs, "git_dirty": dirty} for fid in ("flow", "packet", "aggregate")}
        elif name == "demo":
            payload = {"meta": {"git_dirty": dirty}, "summary": {"all_passed": True, "checks_passed": 13}}
        elif name == "federation":
            payload = {"git_dirty": dirty, "summary": {"all_passed": True}}
        elif name == "carriage":
            payload = {"environment": {"git_dirty": dirty}, "data": {"all_passed": True}}
        elif name == "replay":
            payload = {"git_dirty": dirty, "all_passed": True, "matches": [{} for _ in range(6)]}
        elif name == "failover":
            payload = {"git_dirty": dirty, "data": {"passed": True}}
        elif name == "trunk":
            payload = {"environment": {"git_dirty": dirty}, "summary": {"all_passed": True}}
        elif name in ("pilot", "physical"):
            payload = {"git_dirty": dirty, "data": {}}
        elif name == "censored":
            payload = {"data": {}}
        elif name == "geometry":
            payload = {"environment": {}}
        (results / f"{name}.json").write_text(json.dumps(payload))


class RecordedResultsTests(unittest.TestCase):
    def test_required_names_cover_summary_and_all_probe_manifests(self) -> None:
        self.assertEqual(len(REQUIRED_RESULT_NAMES), 12)
        self.assertEqual(REQUIRED_RESULT_NAMES, ("summary", *DEFAULT_MANIFEST_NAMES))

    def test_accepts_complete_passing_results(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_valid_results(root)
            self.assertEqual(check_recorded_results(root), [])

    def test_reports_missing_or_empty_result_file(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_valid_results(root)
            (root / "results" / "geometry.json").unlink()
            errors = check_recorded_results(root)
            self.assertEqual(len(errors), 1)
            self.assertIn("missing or empty recorded result: results/geometry.json", errors[0])

            (root / "results" / "pilot.json").write_text("")
            errors = check_recorded_results(root)
            self.assertEqual(len(errors), 2)
            self.assertTrue(any("results/pilot.json" in error for error in errors))

    def test_reports_failed_suite_statuses(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_valid_results(root)
            (root / "results" / "demo.json").write_text(
                json.dumps({"summary": {"all_passed": False, "checks_passed": 12}})
            )
            (root / "results" / "replay.json").write_text(json.dumps({"all_passed": True, "matches": []}))
            (root / "results" / "trunk.json").write_text(json.dumps({"summary": {"all_passed": False}}))
            errors = check_recorded_results(root)
            joined = "\n".join(errors)
            self.assertIn("all_passed != True", joined)
            self.assertIn("missing live carriage check", joined)
            self.assertIn("missing passing replay barriers", joined)
            self.assertIn("trunk.json all_passed != True", joined)


class ProcessHelperTests(unittest.TestCase):
    def test_run_captured_drains_both_streams_and_measures_resources(self) -> None:
        script = "import sys; sys.stdout.write('out' * 50000); sys.stderr.write('err' * 50000); sys.exit(3)"
        result = run_captured([sys.executable, "-c", script], timeout=10.0)
        self.assertEqual(result.returncode, 3)
        self.assertEqual(result.stdout, b"out" * 50000)
        self.assertEqual(result.stderr, b"err" * 50000)
        self.assertGreaterEqual(result.wall_s, 0.0)
        self.assertGreaterEqual(result.cpu_s, 0.0)
        self.assertGreater(result.rss_bytes, 0)

    def test_streamed_process_keeps_stdout_on_disk(self) -> None:
        with tempfile.TemporaryFile() as stream:
            result = run_captured(
                [sys.executable, "-c", "import sys; print('x'*200000); print('log',file=sys.stderr)"],
                stdout_file=stream,
                timeout=5,
            )
            stream.seek(0)
            self.assertEqual(stream.read(), b"x" * 200000 + b"\n")
            self.assertEqual((result.stdout, result.stderr, result.returncode), (b"", b"log\n", 0))

    def test_run_cmd_strips_and_raises_with_output(self) -> None:
        self.assertEqual(run_cmd([sys.executable, "-c", "print('  hi  ')"]), "hi")
        with self.assertRaises(sp.CalledProcessError) as ctx:
            run_cmd([sys.executable, "-c", "import sys; sys.stderr.write('bad'); sys.exit(2)"])
        self.assertEqual(ctx.exception.returncode, 2)
        self.assertIn("bad", str(ctx.exception.stderr))

    def test_run_captured_timeout_kills_child(self) -> None:
        with self.assertRaises(sp.TimeoutExpired):
            run_captured([sys.executable, "-c", "import time; time.sleep(30)"], timeout=0.1)

    def test_terminate_process_closes_all_pipes(self) -> None:
        proc = sp.Popen(
            [sys.executable, "-c", "import time; time.sleep(30)"], stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE
        )
        terminate_process(proc, timeout=0.2, kill_timeout=1.0, close_pipes=True)
        self.assertIsNotNone(proc.poll())
        for stream in (proc.stdin, proc.stdout, proc.stderr):
            self.assertTrue(stream is None or stream.closed)


class CsvExportTests(unittest.TestCase):
    def test_write_csv_uses_lf_line_endings(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sample.csv"
            write_csv(path, ["case", "value"], [{"case": "nominal", "value": 1}, {"case": "outage", "value": 2}])
            raw = path.read_bytes()
        self.assertNotIn(b"\r", raw)
        self.assertEqual(raw, b"case,value\nnominal,1\noutage,2\n")


class AnalysisAndTrunkRowTests(unittest.TestCase):
    def test_flow_samples_preserve_deadline_precision_and_age_scope(self) -> None:
        record = {
            "case": "nominal",
            "mode": "near",
            "weight": 1,
            "task_stream_sha256": "test",
            "groups": {"read": [(60_000_000, True, 2_000_000), (60_000_001, False, 3_000_000), (None, False, None)]},
            "resources": {**dict.fromkeys(RESOURCE_COUNTS, 0), "energy_j": 0.0},
        }
        samples = Samples()
        cell = extract_cell_summary(record, samples)
        self.assertEqual(cell, extract_cell_summary(record))
        self.assertEqual(cell["c60"], 1 / 3)
        self.assertEqual(cell["groups"]["read"]["c60"], 1)
        self.assertEqual(samples.local_ages, [2.0])
        self.assertEqual(samples.remote_ages, [3.0])
        self.assertEqual(samples.by_group["read"], [60.0, 60.000001, float("inf")])
        self.assertEqual(samples.waits[0].tolist(), samples.by_group["read"])

    def test_pooled_cdf_includes_exact_local_latency(self) -> None:
        record = {
            "case": "nominal",
            "mode": "near",
            "weight": 1,
            "task_stream_sha256": "test",
            "groups": {"read": [(25_000, True, None), (25_001, False, None), (None, False, None)]},
            "resources": {**dict.fromkeys(RESOURCE_COUNTS, 0), "energy_j": 0.0},
        }
        samples = Samples()
        extract_cell_summary(record, samples)
        self.assertEqual(samples.waits[0].searchsorted(0.025, side="right"), 1)
        self.assertEqual(samples.by_group["read"][0], 0.025)

    def test_report_uses_measured_rates_and_separates_timeouts_from_censoring(self) -> None:
        summary = json.loads((REPO_ROOT / "results/summary.json").read_text())
        summary["case_policy"]["shift"]["near"]["c1"] = 0.4213
        with tempfile.TemporaryDirectory() as tmp:
            report = render_evaluation_tex(summary, Path(tmp)).read_text()
        self.assertIn(r"42.13\%", report)
        self.assertIn(f"{summary['oracle']['stream_checks']} combinations", report)
        self.assertIn(r"\nncensoredWait", report)
        self.assertNotIn("nan%", report.lower())
        self.assertNotIn("held-out", report.lower())
        self.assertIn("durable forwarding", report.lower())

    def test_task_stream_detects_reordering_and_object_changes_with_equal_counts(self) -> None:
        key = ("nominal", 101, "Mars")
        recorded = hashlib.sha256(bytes([0, 5, 1, 3])).hexdigest()
        verify_task_stream([(0, 5), (1, 3)], recorded, key)
        for changed in ([(1, 3), (0, 5)], [(0, 5), (1, 4)]):
            with self.subTest(changed=changed), self.assertRaisesRegex(CheckError, "Ordered task stream mismatch"):
                verify_task_stream(changed, recorded, key)

    def test_mirror_policies_exclude_demand_proportional_modes(self) -> None:
        self.assertNotIn("predict", MIRROR_POLICIES)
        self.assertNotIn("direct", MIRROR_POLICIES)
        self.assertNotIn("cache", MIRROR_POLICIES)
        self.assertNotIn("local", MIRROR_POLICIES)
        self.assertNotIn("carrier", MIRROR_POLICIES)
        self.assertTrue(MIRROR_POLICIES.issubset(set(POLICY_ORDER)))
        for mode in ("popular", "near", "no_delta", "no_index", "no_dedup", "no_refresh", "no_adapt"):
            self.assertIn(mode, MIRROR_POLICIES)

    def test_trunk_grid_requires_each_policy_and_the_expected_demand(self) -> None:
        from trunk import verify_expected_grid

        case = {"regions": [{"users": 5, "demand_mult": 0.5}], "tasks_per_user": 1}
        cfg = {"seeds": [1], "policies": ["direct", "near"], "modes": ["shared_fifo"], "cases": {"small": case}}
        first = dict(
            case="small",
            seed=1,
            mode="shared_fifo",
            policy="direct",
            engine="cohort",
            represented_users=5,
            totals={"tasks_started": 3},
        )
        last = dict(first, policy="near")
        verify_expected_grid([first, last], cfg, None)
        for rows in ([first], [first, first], [first, dict(last, totals={"tasks_started": 2})]):
            with self.assertRaises(CheckError):
                verify_expected_grid(rows, cfg, None)

    def test_trunk_rows_uses_case_summaries_frac_1s_mean(self) -> None:
        cases = (
            "scale_2b_balanced",
            "scale_2b_asymmetric_burst",
            "scale_2b_staggered",
            "scale_2b_mixed_policy",
            "scale_2b_outage_tight",
            "scale_2b_tri_region",
        )
        svi = []
        cs = []
        for case in cases:
            policies = ["mixed"] if case == "scale_2b_mixed_policy" else ["direct", "near"]
            for pol in policies:
                svi.append(
                    {
                        "case": case,
                        "policy": pol,
                        "shared_completion_pct": 99.1 if pol == "near" else 70.0,
                        "independent_completion_pct": 98.0 if pol == "near" else 70.0,
                        "delta_completion_pp": 1.1 if pol == "near" else 0.0,
                        "shared_jain": 1.0,
                        "regions": [
                            {
                                "name": "Mars",
                                "shared_completion_pct": 60.0,
                                "shared_1s_pct": 10.0,
                                "delta_shared_minus_ind_pp": 0.0,
                            },
                            {
                                "name": "Station",
                                "shared_completion_pct": 80.0,
                                "shared_1s_pct": 90.0,
                                "delta_shared_minus_ind_pp": -11.0,
                            },
                            {
                                "name": "Luna",
                                "shared_completion_pct": 98.0,
                                "shared_1s_pct": 5.0,
                                "delta_shared_minus_ind_pp": 0.0,
                            },
                        ],
                    }
                )
                cs.append(
                    {
                        "case": case,
                        "policy": pol,
                        "mode": "shared_fifo",
                        "frac_1s_mean": 0.423 if (case == "scale_2b_tri_region" and pol == "direct") else 0.523,
                        "background_bytes_mean": 10_700_000.0,
                        "total_bytes_mean": 134_800_000_000_000.0,
                    }
                )
        trunk = {
            "shared_vs_independent": svi,
            "case_summaries": cs,
            "checks": {"shared_vs_independent_effects_verified": {}},
        }
        rows, metrics = _trunk_rows(trunk)
        tri_direct_row = next(r for r in rows if "Tri-region RTT" in r and r"\code{direct}" in r)
        self.assertIn("& 42.3 &", tri_direct_row)
        self.assertAlmostEqual(metrics["asym_near"]["shared_completion_pct"], 99.1)
        self.assertAlmostEqual(metrics["bal_near_cs"]["background_bytes_mean"], 10_700_000.0)


class PaperAndDocSyncTests(unittest.TestCase):
    def test_compiled_pdf_and_docs_match_recorded_results(self) -> None:
        self.assertEqual(check_paper_and_doc_sync(REPO_ROOT), [])

    def test_drift_check_detects_stale_pdf_and_readme_mismatch(self) -> None:
        import shutil

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copytree(REPO_ROOT / "results", root / "results")
            (root / "output" / "pdf").mkdir(parents=True)
            (root / "output" / "pdf" / "nearnet.pdf").write_bytes(b"%PDF-1.5 stale\n")
            (root / "docs").mkdir()
            (root / "paper").mkdir()
            (root / "README.md").write_text("stale readme without metrics\n", encoding="utf-8")
            (root / "docs" / "verification.md").write_text("stale doc\n", encoding="utf-8")
            (root / "paper" / "main.tex").write_text("stale tex\n", encoding="utf-8")

            errors = check_paper_and_doc_sync(root)
            joined = "\n".join(errors)
            self.assertIn("stale output/pdf/nearnet.pdf", joined)
            self.assertIn("README.md", joined)
            self.assertIn("docs/verification.md", joined)
            self.assertIn("paper/main.tex", joined)

    def test_resource_table_sync_keeps_regenerated_physical_probe_in_sync(self) -> None:
        import importlib.util
        import shutil

        spec = importlib.util.spec_from_file_location("resource_table", REPO_ROOT / "scripts" / "resource_table.py")
        assert spec and spec.loader
        rt = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(rt)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copytree(REPO_ROOT / "results", root / "results")
            (root / "docs").mkdir()
            (root / "paper" / "sections").mkdir(parents=True)
            (root / "output" / "pdf").mkdir(parents=True)
            shutil.copy2(REPO_ROOT / "README.md", root / "README.md")
            shutil.copy2(REPO_ROOT / "docs" / "trunk.md", root / "docs" / "trunk.md")
            shutil.copy2(REPO_ROOT / "docs" / "provenance.md", root / "docs" / "provenance.md")
            shutil.copy2(REPO_ROOT / "docs" / "verification.md", root / "docs" / "verification.md")
            shutil.copy2(REPO_ROOT / "paper" / "main.tex", root / "paper" / "main.tex")
            shutil.copy2(
                REPO_ROOT / "paper" / "sections" / "05_evaluation.tex",
                root / "paper" / "sections" / "05_evaluation.tex",
            )

            # Switch outcomes so the test works for either recorded timeout and host.
            phys_path = root / "results" / "physical.json"
            phys = json.loads(phys_path.read_text(encoding="utf-8"))
            if classify_probe(phys["data"]) == "browser":
                phys["data"].update(seconds=75.01, outcome="Page.goto: Timeout 75000ms exceeded.")
            else:
                phys["data"].update(seconds=30.22, outcome="Page.goto: NS_ERROR_NET_TIMEOUT")
            phys["elapsed_s"] = phys["data"]["seconds"] + 2
            phys_path.write_text(json.dumps(phys, indent=2) + "\n", encoding="utf-8")

            # Before sync, docs are stale; after sync_docs(write=True), docs pass check_paper_and_doc_sync.
            self.assertEqual(
                set(rt.sync_docs(root, write=False)), {"README.md", "docs/verification.md", "results/README.md"}
            )
            rt.sync_docs(root, write=True)
            self.assertEqual(rt.sync_docs(root, write=False), [])

            from evidence import _render_evidence_lines

            _, stamp = _render_evidence_lines(root)
            (root / "output" / "pdf" / "nearnet.pdf").write_bytes(f"%PDF-1.5 evidence:{stamp}\n".encode("ascii"))
            # Sync headline metrics in temp README/main.tex to temp CSV if parent already updated repo prose ahead of regen.
            import csv as _csv

            with (root / "results" / "case_policy_metrics.csv").open(newline="", encoding="utf-8") as stream:
                csv_rows = {(r["case"], r["mode"]): r for r in _csv.DictReader(stream)}
            readme_extra = " ".join(
                f"{float(csv_rows[(c, m)][col]) * 100:.2f}%"
                for c, m, col in (
                    ("nominal", "direct", "c1"),
                    ("nominal", "cache", "c1"),
                    ("nominal", "near", "c1"),
                    ("nominal", "no_adapt", "c1"),
                    ("short", "near", "c3600"),
                    ("short", "direct", "c3600"),
                    ("short", "no_dedup", "c3600"),
                )
            )
            (root / "README.md").write_text(
                (root / "README.md").read_text(encoding="utf-8") + "\n" + readme_extra + "\n", encoding="utf-8"
            )
            (root / "paper" / "main.tex").write_text(
                (root / "paper" / "main.tex").read_text(encoding="utf-8")
                + "\n"
                + readme_extra.replace("%", r"\%")
                + "\n",
                encoding="utf-8",
            )
            self.assertEqual(check_paper_and_doc_sync(root), [])


class AnalysisStatsAndLicenseTests(unittest.TestCase):
    def test_pillow_includes_imagemath_fix(self) -> None:
        from importlib.metadata import distribution

        from packaging.version import Version

        pillow = distribution("pillow")
        version = Version(pillow.version)
        self.assertGreater(version, Version("13.0.0"), "GHSA-rr9w-vmjp-9cg9")
        # Multiple upstream revisions share the development version. Check the installed origin too.
        if version == Version("13.1.0.dev0"):
            source = "https://github.com/python-pillow/Pillow/archive/f1d7ae17507a9131ee5f7599dd045a6ef4d40e08.tar.gz"
            metadata = json.loads(pillow.read_text("direct_url.json") or "{}")
            self.assertEqual(metadata.get("url"), source)
            requirements = (REPO_ROOT / "requirements.txt").read_text(encoding="utf-8")
            self.assertIn(
                f"pillow @ {source}#sha256=df52016021bf423b62e56a09d5feb303d3ff429c320df4b2dbe7dff6bff25e05",
                requirements.splitlines(),
            )

    def test_report_renders_without_pillow_imagemath(self) -> None:
        # GHSA-rr9w-vmjp-9cg9. Start fresh so prior imports cannot mask a dependency.
        sp.run(
            [
                sys.executable,
                "-c",
                "import sys; sys.modules['PIL.ImageMath'] = sys.modules['PIL._imagingmath'] = None; "
                "from analysis.runner import run_check; sys.exit(run_check())",
            ],
            cwd=REPO_ROOT / "lab",
            check=True,
            timeout=120,
        )

    def test_mix64_and_paired_t_ci_properties(self) -> None:
        from analysis.stats import student_t_crit_95

        self.assertEqual(mix64(0), mix64(0))
        self.assertNotEqual(mix64(1), mix64(2))
        ci = paired_t_ci([0.0, 0.0, 0.0, 0.0])
        self.assertEqual(ci["mean"], 0.0)
        self.assertEqual(ci["half_width"], 0.0)
        pos = paired_t_ci([1.0, 2.0, 3.0, 4.0])
        self.assertGreater(pos["mean"], 0.0)
        self.assertLess(pos["lo"], pos["mean"])
        self.assertGreater(pos["hi"], pos["mean"])
        # Exact Student-t critical values outside the lookup table (no silent 1.96 fallback).
        self.assertAlmostEqual(student_t_crit_95(25), 2.05953855, places=5)
        self.assertAlmostEqual(student_t_crit_95(100), 1.98397152, places=5)
        with self.assertRaises(ValueError):
            student_t_crit_95(0)

    def test_license_compatibility_and_same_row_checker(self) -> None:
        from licenses import _third_party_has_row, _verify_python_pins, is_apache_compatible

        ok, _ = is_apache_compatible("MIT OR Apache-2.0")
        self.assertTrue(ok)
        bad, _ = is_apache_compatible("GPL-3.0-only")
        self.assertFalse(bad)
        missing, _ = is_apache_compatible(None)
        self.assertFalse(missing)

        sample = "| `foo` | `1.0.0` | Direct |\n| `bar` | `2.0.0` | Direct |\n"
        self.assertTrue(_third_party_has_row(sample, "foo", "1.0.0"))
        self.assertFalse(_third_party_has_row(sample, "foo", "2.0.0"))

        errs = _verify_python_pins(
            {
                "python": {
                    "site_packages": [".venv/lib/python3.13/site-packages"],
                    "packages": [],
                    "missing_transitive_pins": [
                        {"name": "pathspec", "installed_version": "1.1.1", "required_by": "mypy==2.5.0"}
                    ],
                }
            }
        )
        self.assertEqual(len(errs), 1)
        self.assertIn("pathspec==1.1.1", errs[0])

    def test_failover_validator_rejects_nonzero_early_backup_bytes(self) -> None:
        good = {
            "passed": True,
            "denied_without_fallback": True,
            "local_withdrawal_blocked": True,
            "both_offline_blocked": True,
            "primary_reselected": True,
            "ordinary_local_without_bridge": True,
            "writes": 1,
            "lost_reply": "uncertain",
            "primary_cold_bytes": 100,
            "primary_bytes_before_loss": 200,
            "backup_cold_bytes": 0,
            "backup_bytes_before_loss": 0,
            "backup_bytes": 150,
            "primary_s": 0.2,
            "failover_s": 0.2,
            "recovery_s": 0.2,
        }
        validate_failover(good)
        for field in ("backup_cold_bytes", "backup_bytes_before_loss"):
            with self.assertRaises(ValueError):
                validate_failover({**good, field: 1})
            with self.assertRaises(ValueError):
                validate_failover({k: v for k, v in good.items() if k != field})


class AuditRegressionTests(unittest.TestCase):
    def test_empirical_cdf_uses_exact_ranks_and_guards_empty(self) -> None:
        from analysis.figures import empirical_cdf_xy

        empty_x, empty_y = empirical_cdf_xy([])
        self.assertEqual(empty_x.size, 0)
        self.assertEqual(empty_y.size, 0)

        # Simulate ties at 0: 201/624 mass at zero (packet-vs-flow audit case).
        samples = [0.0] * 201 + [0.1 * (i + 1) for i in range(624 - 201)]
        xs, ys = empirical_cdf_xy(samples)
        self.assertEqual(xs.size, 624)
        self.assertAlmostEqual(float(ys[0]), 100.0 / 624.0, places=9)
        self.assertAlmostEqual(float(ys[200]), 201.0 / 624.0 * 100.0, places=9)
        self.assertAlmostEqual(float(ys[-1]), 100.0, places=9)
        # Check aggregate ties (26/312 and 27/312).
        for zeros in (26, 27):
            ax, ay = empirical_cdf_xy([0.0] * zeros + [1.0] * (312 - zeros))
            self.assertAlmostEqual(float(ay[zeros - 1]), zeros / 312.0 * 100.0, places=9)

    def test_carriage_cli_help_unknown_flag_and_no_write_preserve_sentinel(self) -> None:
        from unittest import mock

        from carriage_suite import runner as carriage_runner

        sentinel = b'{"sentinel": "must-not-be-overwritten"}\n'
        with tempfile.TemporaryDirectory() as tmp:
            sentinel_path = Path(tmp) / "carriage.json"
            sentinel_path.write_bytes(sentinel)
            with (
                mock.patch.object(carriage_runner, "RESULTS_PATH", sentinel_path),
                mock.patch.object(carriage_runner, "ensure_binary") as mock_ensure,
                mock.patch.object(carriage_runner, "run_suite", return_value={"all_passed": True}) as mock_run,
            ):
                # 1. --help exits 0 without building or writing.
                with self.assertRaises(SystemExit) as help_exc:
                    carriage_runner.main(["--help"])
                self.assertEqual(help_exc.exception.code, 0)
                mock_ensure.assert_not_called()
                mock_run.assert_not_called()
                self.assertEqual(sentinel_path.read_bytes(), sentinel)

                # 2. Unknown flag exits 2 without building or writing.
                with self.assertRaises(SystemExit) as bad_exc:
                    carriage_runner.main(["--no-such-flag"])
                self.assertEqual(bad_exc.exception.code, 2)
                mock_ensure.assert_not_called()
                mock_run.assert_not_called()
                self.assertEqual(sentinel_path.read_bytes(), sentinel)

                # 3. --no-write runs suite but preserves sentinel bytes.
                carriage_runner.main(["--no-write"])
                mock_ensure.assert_called_once()
                mock_run.assert_called_once()
                self.assertEqual(sentinel_path.read_bytes(), sentinel)

    def test_replay_binary_selection_explicitly_uses_requested_profile(self) -> None:
        import replay

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            dbg = root / "target" / "debug" / "replay"
            rel = root / "target" / "release" / "replay"
            dbg.parent.mkdir(parents=True)
            rel.parent.mkdir(parents=True)
            dbg.write_bytes(b"fresh-debug-replay")
            rel.write_bytes(b"stale-release-replay")
            # Default profile is debug, even when both debug and release binaries exist.
            self.assertEqual(replay.resolve_replay_binary(root), dbg)
            self.assertEqual(replay.resolve_replay_binary(root, "debug"), dbg)
            self.assertEqual(replay.resolve_replay_binary(root, "release"), rel)

            dbg.unlink()
            with self.assertRaises(FileNotFoundError):
                replay.resolve_replay_binary(root, "debug")

    def test_provenance_requires_clean_manifests_and_matching_profile_inputs(self) -> None:
        from evidence import check_manifest_provenance

        inputs_a = {"src/lib.rs": "a" * 64}
        inputs_b = {"src/lib.rs": "b" * 64}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_valid_results(root, dirty=False)
            self.assertEqual(check_manifest_provenance(root), [])

            (root / "results" / "pilot.json").write_text(json.dumps({"git_dirty": True, "data": {}}))
            dirty_errors = check_manifest_provenance(root)
            self.assertTrue(any("git_dirty" in err for err in dirty_errors), dirty_errors)

            (root / "results" / "profiles.json").write_text(
                json.dumps(
                    {
                        "flow": {"inputs": inputs_a, "git_dirty": False},
                        "packet": {"inputs": inputs_b, "git_dirty": False},
                        "aggregate": {"inputs": inputs_a, "git_dirty": False},
                    }
                )
            )
            input_errors = check_manifest_provenance(root)
            self.assertTrue(any("disagree on recorded input hashes" in err for err in input_errors), input_errors)

    def test_latex_short_lifetime_narrative_adapts_when_near_succeeds_with_dedup(self) -> None:
        summary = json.loads((REPO_ROOT / "results/summary.json").read_text())
        summary["case_policy"]["short"]["near"]["c3600"] = 0.9961
        summary["case_policy"]["short"]["near"]["c1"] = 0.464
        summary["case_policy"]["short"]["near"]["energy_j_mean"] = 2388.7
        summary["case_policy"]["short"]["direct"]["c3600"] = 0.9944
        summary["case_policy"]["short"]["no_dedup"]["c3600"] = 0.2244
        with tempfile.TemporaryDirectory() as tmp:
            report = render_evaluation_tex(summary, Path(tmp)).read_text()
        self.assertIn("Short lifetimes and deduplication", report)
        self.assertIn("2389", report)
        self.assertIn(r"99.6\%", report)
        self.assertIn(r"22.4\%", report)
        self.assertIn("one scenario where direct forwarding completes more tasks", report)
        self.assertNotIn("two regimes", report)


if __name__ == "__main__":
    unittest.main()
