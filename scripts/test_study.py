"""Regression tests for the study design checks."""

import unittest
from typing import Any

from check_study import check_profiles_provenance, check_trace


class TraceTests(unittest.TestCase):
    config = {
        "cases": {"nominal": {}},
        "policies": ["direct"],
        "regions": ["Mars"],
        "seeds": [101],
        "tasks": 1,
        "users": 8,
    }
    row = {
        "case": "nominal",
        "mode": "direct",
        "region": "Mars",
        "seed": 101,
        "weight": 1,
        "groups": {"read": [[None, False, None]]},
    }

    def check(self, rows: list[dict[str, Any]]) -> None:
        check_trace(rows, self.config, {"seeds": [101], "weight": 1}, "flow")

    def test_accepts_unfinished_task(self) -> None:
        self.check([self.row])

    def test_rejects_duplicate_or_missing_cells(self) -> None:
        for rows in ([], [self.row, self.row], [dict(self.row, seed=102)]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                self.check(rows)

    def test_rejects_bad_counts_weights_and_measurements(self) -> None:
        changes: list[dict[str, object]] = [{"weight": 2}, {"groups": {}}, {"groups": {"read": [[-1, True, 0]]}}]
        for change in changes:
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.check([{**self.row, **change}])

    def test_rejects_indivisible_or_overridden_aggregate_users(self) -> None:
        bad_users = {**self.config, "users": 3}
        with self.assertRaises(ValueError):
            check_trace(
                [{**self.row, "weight": 333_333_333}], bad_users, {"seeds": [101], "weight": 333_333_333}, "aggregate"
            )
        overridden = {**self.config, "cases": {"nominal": {"users": 10}}}
        with self.assertRaises(ValueError):
            check_trace(
                [{**self.row, "weight": 125_000_000}], overridden, {"seeds": [101], "weight": 125_000_000}, "aggregate"
            )

    def test_rejects_broken_update_counter_conservation(self) -> None:
        good_res = {
            "updates": 5,
            "updates_attempted": 8,
            "updates_received": 7,
            "updates_installed": 5,
            "updates_rejected": 2,
        }
        self.check([{**self.row, "resources": good_res}])
        for bad in (
            {**good_res, "updates": 6},
            {**good_res, "updates_rejected": 1},
            {**good_res, "updates_received": 9},
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.check([{**self.row, "resources": bad}])

    def test_profiles_provenance_requires_clean_matching_inputs(self) -> None:
        inputs_a = {"src/lib.rs": "a" * 64}
        inputs_b = {"src/lib.rs": "b" * 64}
        good = {fid: {"inputs": inputs_a, "git_dirty": False} for fid in ("flow", "packet", "aggregate")}
        check_profiles_provenance(good)
        with self.assertRaisesRegex(ValueError, "git_dirty"):
            check_profiles_provenance({**good, "packet": {"inputs": inputs_a, "git_dirty": True}})
        with self.assertRaisesRegex(ValueError, "disagree"):
            check_profiles_provenance({**good, "packet": {"inputs": inputs_b, "git_dirty": False}})


if __name__ == "__main__":
    unittest.main()
