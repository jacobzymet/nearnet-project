"""Unit tests for gateway binary provenance, interactive lifetime, and Horizons timestamp matching."""

from __future__ import annotations

import os
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any
from unittest import mock

LAB_DIR = Path(__file__).resolve().parents[1]
if str(LAB_DIR) not in sys.path:
    sys.path.insert(0, str(LAB_DIR))

import validate_horizons  # noqa: E402
from _shared import browser, sha256_file  # noqa: E402
from demo_suite import runner  # noqa: E402


class GateBinaryResolutionAndProvenanceTests(unittest.TestCase):
    def test_resolve_gate_binary_prefers_explicit_debug_target_over_stale_release(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            debug_gate = root / "target" / "debug" / "gate"
            release_gate = root / "target" / "release" / "gate"
            debug_gate.parent.mkdir(parents=True)
            release_gate.parent.mkdir(parents=True)
            debug_gate.write_bytes(b"debug-gate-binary")
            release_gate.write_bytes(b"stale-release-gate-binary")

            with mock.patch.object(browser, "REPO_ROOT", root), mock.patch.dict(os.environ, {}, clear=False):
                os.environ.pop(browser.GATE_BINARY_ENV, None)
                self.assertEqual(browser.resolve_gate_binary("debug"), debug_gate)
                self.assertEqual(browser.resolve_gate_binary("release"), release_gate)

            override = root / "custom-gate"
            override.write_bytes(b"custom")
            with mock.patch.dict(os.environ, {browser.GATE_BINARY_ENV: str(override)}):
                self.assertEqual(browser.resolve_gate_binary("debug"), override)

    def test_collect_provenance_records_exact_binary_path_hash_and_effective_args(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            gate_bin = root / "custom_gate"
            vault_bin = root / "custom_vault"
            carriage_bin = root / "custom_carriage"
            gate_bin.write_bytes(b"gate-bytes-v1")
            vault_bin.write_bytes(b"vault-bytes-v1")
            carriage_bin.write_bytes(b"carriage-bytes-v1")

            effective_args = ["--test", "--delay-us", "75000", "--out", "tmp/demo.json"]
            meta = runner.collect_provenance_meta(
                "135.0",
                75000,
                {"schema_version": 2},
                "test-dataset",
                binaries={"gate": gate_bin, "vault": vault_bin, "carriage": carriage_bin},
                effective_args=effective_args,
            )
            self.assertEqual(meta["effective_args"], effective_args)
            self.assertIn("--delay-us 75000", meta["command"])
            self.assertEqual(meta["binaries"]["gate"]["sha256"], sha256_file(gate_bin))
            self.assertEqual(meta["binaries"]["vault"]["sha256"], sha256_file(vault_bin))
            self.assertEqual(meta["binaries"]["carriage"]["sha256"], sha256_file(carriage_bin))
            gate_key = meta["binaries"]["gate"]["path"]
            self.assertEqual(meta["input_hashes"][gate_key], sha256_file(gate_bin))


class HorizonsTimestampMatchingTests(unittest.TestCase):
    def test_expected_epoch_offsets_cover_28_recorded_samples(self) -> None:
        helio = validate_horizons.expected_epoch_offsets_s(
            validate_horizons.HELIO_START, validate_horizons.HELIO_STOP, validate_horizons.HELIO_STEP_DAYS
        )
        lunar = validate_horizons.expected_epoch_offsets_s(
            validate_horizons.LUNAR_START, validate_horizons.LUNAR_STOP, validate_horizons.LUNAR_STEP_DAYS
        )
        self.assertEqual(len(helio), 7)
        self.assertEqual(len(lunar), 7)
        self.assertEqual(3 * len(helio) + len(lunar), 28)

    def _sample(self, day: int, pos: list[float]) -> dict[str, Any]:
        return {"t_s": float(day * 86400), "epoch_label": f"A.D. 2026-DAY-{day:03d} 00:00:00.0000", "pos_km": pos}

    def test_matches_reordered_samples_by_timestamp(self) -> None:
        helio_times = [0.0, 30.0 * 86400]
        moon_times = [0.0, 4.0 * 86400]
        earth_vecs = [self._sample(0, [1.0e8, 0.0, 0.0]), self._sample(30, [0.0, 1.0e8, 0.0])]
        # Reordered Mars vectors must still pair with matching timestamps, not list index.
        mars_vecs = [self._sample(30, [0.0, 2.0e8, 0.0]), self._sample(0, [2.0e8, 0.0, 0.0])]
        moon_vecs = [self._sample(4, [0.0, 3.8e5, 0.0]), self._sample(0, [3.8e5, 0.0, 0.0])]

        def fake_ephem(
            _bin: Path, _sc: dict[str, Any], times: list[float], tag: str, _hashes: dict[str, str]
        ) -> list[dict[str, Any]]:
            if tag == "heliocentric":
                return [
                    {"t_s": 30.0 * 86400, "bodies": {"earth": [0.0, 1.0e8, 0.0], "mars": [0.0, 2.0e8, 0.0]}},
                    {"t_s": 0.0, "bodies": {"earth": [1.0e8, 0.0, 0.0], "mars": [2.0e8, 0.0, 0.0]}},
                ]
            return [
                {"t_s": 0.0, "bodies": {"earth": [1.0e8, 0.0, 0.0], "moon": [1.0e8 + 3.8e5, 0.0, 0.0]}},
                {"t_s": 4.0 * 86400, "bodies": {"earth": [1.0e8, 0.0, 0.0], "moon": [1.0e8, 3.8e5, 0.0]}},
            ]

        with mock.patch.object(validate_horizons, "run_rust_ephemeris", side_effect=fake_ephem):
            comparisons = validate_horizons.collect_comparisons(
                Path("/bin/true"),
                {},
                earth_vecs,
                mars_vecs,
                moon_vecs,
                {},
                expected_helio_times_s=helio_times,
                expected_moon_times_s=moon_times,
            )

        self.assertEqual(len(comparisons), 8)
        self.assertTrue(all(c["position_error_km"] == 0.0 for c in comparisons))
        self.assertEqual([c["t_days"] for c in comparisons[:6]], [0.0, 0.0, 0.0, 30.0, 30.0, 30.0])
        self.assertEqual([c["t_days"] for c in comparisons[6:]], [0.0, 4.0])

    def test_rejects_missing_repeated_and_unexpected_timestamps(self) -> None:
        expected = [0.0, 86400.0]
        # Missing
        with self.assertRaisesRegex(ValueError, "missing expected timestamp"):
            validate_horizons.index_samples_by_timestamp([self._sample(0, [1.0, 0.0, 0.0])], expected, label="test")
        # Repeated
        with self.assertRaisesRegex(ValueError, "repeated timestamp"):
            validate_horizons.index_samples_by_timestamp(
                [self._sample(0, [1.0, 0.0, 0.0]), self._sample(0, [1.0, 0.0, 0.0])], expected, label="test"
            )
        # Unexpected
        with self.assertRaisesRegex(ValueError, "unexpected timestamp"):
            validate_horizons.index_samples_by_timestamp(
                [self._sample(0, [1.0, 0.0, 0.0]), self._sample(2, [1.0, 0.0, 0.0])], expected, label="test"
            )


class InteractiveFixtureLifetimeAndUiTests(unittest.TestCase):
    def test_seeded_media_and_etag_inherit_interactive_lifetime_past_five_minutes(self) -> None:
        import json
        import time

        from demo_suite import assets, vault_cli

        manifest = json.loads((LAB_DIR / "fixtures" / "manifest.json").read_text(encoding="utf-8"))
        svg_bytes = (LAB_DIR / "fixtures" / "media" / "orbital-map.svg").read_bytes()
        png_bytes = (LAB_DIR / "fixtures" / "media" / "telemetry-chart.png").read_bytes()
        items = vault_cli.build_seeded_bundle_items(
            manifest, svg_bytes, png_bytes, '"etag-v1"', "etag-body", variant_max_age_s=3600
        )
        by_path = {item["path"]: item for item in items}
        for path in ("/media/orbital-map.svg", "/media/telemetry-chart.png", "/variant", "/etag-doc"):
            self.assertEqual(by_path[path]["cache_control"], "public, max-age=3600", path)

        if vault_cli.VAULT.is_file():
            with tempfile.TemporaryDirectory() as tmp:
                vault_dir = Path(tmp) / "vault"
                vault_cli.init_seeded_vault(
                    vault_dir,
                    manifest,
                    svg_bytes,
                    png_bytes,
                    '"etag-v1"',
                    "etag-body",
                    bundle_ttl_s=3600,
                    variant_max_age_s=3600,
                )
                future_now = str(int(time.time()) + 600)  # +10 minutes (beyond old 300 s default)
                for path in ("/media/orbital-map.svg", "/media/telemetry-chart.png", "/etag-doc"):
                    res = vault_cli.run_vault(
                        vault_dir,
                        "query",
                        origin="earth.test",
                        path=path,
                        audience=vault_cli.AUDIENCE,
                        now=future_now,
                        uncertainty="5",
                    )
                    self.assertEqual(res["status"], "hit", f"{path} failed at +600s: {res}")
        _ = assets

    def test_checkout_normalizer_and_queued_delivery_guard(self) -> None:
        import subprocess as sp

        actions_js = (LAB_DIR / "fixtures" / "actions.js").resolve()
        script = f"""
        import assert from 'node:assert/strict';
        import {{ normalizeCheckoutResult }} from {actions_js.as_uri()!r};
        const fromSubmit = normalizeCheckoutResult({{ action_id: 'a1', status: 'confirmed', response: {{ revision: 3, deduplicated: false }} }});
        assert.deepEqual(fromSubmit, {{ action_id: 'a1', status: 'confirmed', revision: 3, deduplicated: false }});
        const fromReconcile = normalizeCheckoutResult({{ action_id: 'a2', status: 'confirmed', data: {{ revision: 4, deduplicated: true }} }});
        assert.deepEqual(fromReconcile, {{ action_id: 'a2', status: 'confirmed', revision: 4, deduplicated: true }});
        const fromStored = normalizeCheckoutResult({{ action_id: 'a3', status: 'confirmed', committed_revision: 5, deduplicated: 1 }});
        assert.deepEqual(fromStored, {{ action_id: 'a3', status: 'confirmed', revision: 5, deduplicated: true }});
        """
        sp.run(["node", "--input-type=module", "-e", script], check=True)
        console_src = (LAB_DIR / "fixtures" / "console.js").read_text(encoding="utf-8")
        self.assertEqual(console_src.count("if (res.ok && res.delivered_to_mars)"), 3)
        self.assertNotIn("if (res.ok) await navigate('earth.test', '/docs/orbital-relay')", console_src)


if __name__ == "__main__":
    unittest.main()
