"""Derive the live-experiment and ephemeris tables from recorded observations."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import sys
from collections.abc import Iterator, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from _shared import REPO_ROOT, require, sha256_file

DEFAULT_MANIFEST_NAMES = (
    "profiles",
    "pilot",
    "physical",
    "censored",
    "demo",
    "federation",
    "carriage",
    "replay",
    "failover",
    "trunk",
    "geometry",
)
HISTORICAL_MANIFEST_NAMES = ("censored", "geometry")
ACTIVE_MANIFEST_NAMES = tuple(name for name in DEFAULT_MANIFEST_NAMES if name not in HISTORICAL_MANIFEST_NAMES)
REQUIRED_RESULT_NAMES = ("summary", *DEFAULT_MANIFEST_NAMES)
STUDY_PROFILE_KEYS = ("flow", "packet", "aggregate")


def classify_probe(data: dict[str, Any]) -> str:
    """Classify only the two observed outcomes of the unscaled experiment."""
    if data["completed"] is False and data["light_us"] == 182_000_000:
        elapsed = data["seconds"]
        if data["outcome"] == "Page.goto: NS_ERROR_NET_TIMEOUT" and 0 < elapsed < 75:
            return "browser"
        if data["outcome"] == "Page.goto: Timeout 75000ms exceeded." and 74.99 <= elapsed < 182:
            return "censored"
    raise ValueError("Unexpected unscaled outcome or timing. Review the probe before reporting it.")


def validate_failover(data: dict[str, Any]) -> None:
    """Require strict failover, no-duplicate-write, policy-denial, and standalone-local invariants."""
    required_true = (
        "passed",
        "denied_without_fallback",
        "local_withdrawal_blocked",
        "both_offline_blocked",
        "primary_reselected",
        "ordinary_local_without_bridge",
    )
    if (
        not all(data.get(k) is True for k in required_true)
        or data.get("writes") != 1
        or data.get("lost_reply") != "uncertain"
        or not 0 < data.get("primary_cold_bytes", 0) < data.get("primary_bytes_before_loss", 0)
        or data.get("backup_cold_bytes") != 0
        or data.get("backup_bytes_before_loss") != 0
        or data.get("backup_bytes", 0) <= 0
        or data.get("primary_s", 0) <= 0
        or data.get("failover_s", 0) <= 0
        or data.get("recovery_s", 0) <= 0
    ):
        raise ValueError("Failover probe failed recovery, isolation, or no-replay invariants")


def validate_live_archive(live: dict[str, Any]) -> None:
    """Require strict 3-process live carriage delivery and disconnected revocation invariants."""
    if not (
        live.get("pass") is True
        and live.get("separate_live_store_from_cli") is True
        and live.get("seeded_fixture_explicitly_labeled") is True
        and live.get("initial_mars_items") == 0
        and live.get("initial_mars_http_status") == 404
        and live.get("delivered_version", 0) >= 1
        and live.get("delivered_earth_to_relay_bytes", 0) > 0
        and live.get("delivered_relay_to_mars_bytes", 0) > 0
        and live.get("offline_hit_status") == 200
        and live.get("offline_hit_browser_bytes") == 0
        and live.get("offline_search_found_live_doc") is True
        and live.get("revoked_while_disconnected_relay_queued_items") == 1
        and live.get("revoked_while_disconnected_relay_queued_bytes", 0) > 0
        and live.get("revoked_while_disconnected_mars_still_served") is True
        and live.get("reconnected_relay_queued_items") == 0
        and live.get("after_reconnect_http_status") == 410
        and live.get("unlisted_audience_mars_status") == "acl_serve_denied"
        and live.get("private_markers_absent_from_live_carriage") is True
    ):
        raise ValueError("Live signed browser archive failed delivery, isolation, or revocation checks")


def validate_trunk(trunk: dict[str, Any]) -> None:
    """Require strict 2B-user conservation, determinism, bounded memory, and fidelity checks."""
    summary = trunk.get("summary", {})
    checks = trunk.get("checks", {})
    overlap = trunk.get("overlap_summary", {})
    required_checks = (
        "all_conservation_passed",
        "determinism_verified",
        "memory_bounded_2b",
        "two_billion_scale_verified",
        "overlap_fidelity_verified",
        "shared_vs_independent_effects_verified",
    )
    if not (
        summary.get("all_passed") is True
        and summary.get("max_represented_users") == 2_000_000_000
        and all(checks.get(k, {}).get("pass") is True for k in required_checks)
        and overlap.get("max_task_start_diff") == 0
        and overlap.get("pairs_evaluated", 0) >= 100
        and trunk.get("execution", {}).get("determinism_match") is True
    ):
        raise ValueError("Shared-trunk contention manifest failed conservation, scale, or fidelity checks")


def _manifest_hash_entries(manifest: Mapping[str, Any], context: str = "") -> Iterator[tuple[str, str, str]]:
    """Yield context, repo-relative path, and expected digest from a manifest."""
    direct = False
    for key in ("inputs", "input_hashes"):
        mapping = manifest.get(key)
        if isinstance(mapping, Mapping):
            direct = True
            for rel, expected in mapping.items():
                if isinstance(rel, str) and isinstance(expected, str):
                    yield context, rel, expected
    meta = manifest.get("meta")
    if isinstance(meta, Mapping) and isinstance(meta.get("input_hashes"), Mapping):
        direct = True
        for rel, expected in meta["input_hashes"].items():
            if isinstance(rel, str) and isinstance(expected, str):
                yield context, rel, expected
    environment = manifest.get("environment")
    if isinstance(environment, Mapping):
        for key in ("inputs", "input_hashes"):
            mapping = environment.get(key)
            if isinstance(mapping, Mapping):
                direct = True
                for rel, expected in mapping.items():
                    if isinstance(rel, str) and isinstance(expected, str):
                        yield context, rel, expected
    provenance = manifest.get("provenance")
    if isinstance(provenance, Mapping) and isinstance(provenance.get("inputs"), Mapping):
        direct = True
        for rel, expected in provenance["inputs"].items():
            if isinstance(rel, str) and isinstance(expected, str):
                yield context, rel, expected
    binary = manifest.get("binary")
    if isinstance(binary, Mapping):
        path = binary.get("path")
        digest = binary.get("sha256")
        if isinstance(path, str) and isinstance(digest, str):
            yield context, path, digest
    if isinstance(environment, Mapping):
        orbit_binary = environment.get("orbit_binary")
        data_hashes = manifest.get("data_hashes")
        if (
            isinstance(orbit_binary, str)
            and isinstance(data_hashes, Mapping)
            and isinstance(data_hashes.get("orbit_binary_sha256"), str)
        ):
            yield context, orbit_binary, data_hashes["orbit_binary_sha256"]
    if not direct and context == "":
        for key, value in manifest.items():
            if isinstance(value, Mapping):
                yield from _manifest_hash_entries(value, f"{key}: ")


def validate_recorded_paths(manifest: Mapping[str, Any]) -> list[str]:
    """Return error strings for absolute host paths recorded in a manifest."""
    errors: list[str] = []
    markers = ("/Users/", "/home/", "/private/var/folders/")

    def visit(value: Any, path: str) -> None:
        if isinstance(value, Mapping):
            for key, child in value.items():
                visit(child, f"{path}.{key}" if path else str(key))
        elif isinstance(value, list):
            for index, child in enumerate(value):
                visit(child, f"{path}[{index}]")
        elif isinstance(value, str):
            for marker in markers:
                if marker in value:
                    errors.append(f"absolute recorded path at {path}: {value}")
                    break

    visit(manifest, "")
    return errors


def validate_manifest_inputs(manifest: Mapping[str, Any], root: Path) -> list[str]:
    """Return error strings for recorded manifest inputs that do not match files under root."""
    root = Path(root)
    errors: list[str] = []
    seen: set[tuple[str, str]] = set()
    for context, rel, expected in _manifest_hash_entries(manifest):
        key = (context, rel)
        if key in seen:
            continue
        seen.add(key)
        if Path(rel).is_absolute() or rel.startswith(".."):
            errors.append(f"{context}non-repo-relative recorded input: {rel}")
            continue
        if rel.startswith("target/"):
            # Compiled binaries are host- and toolchain-specific build outputs, not source inputs.
            continue
        path = root / rel
        if not path.is_file():
            errors.append(f"{context}missing recorded input: {rel}")
            continue
        actual = sha256_file(path)
        if actual != expected:
            errors.append(f"{context}stale recorded input: {rel} (recorded {expected[:12]}, current {actual[:12]})")
    return errors


def check_recorded_inputs(root: Path, manifest_names: Sequence[str] | None = None) -> list[str]:
    """Check recorded result manifests against current files and return error strings."""
    root = Path(root)
    names = DEFAULT_MANIFEST_NAMES if manifest_names is None else tuple(manifest_names)
    errors: list[str] = []
    for name in names:
        filename = name if name.endswith(".json") else f"{name}.json"
        label = name[:-5] if name.endswith(".json") else name
        path = root / "results" / filename
        if not path.is_file():
            errors.append(f"{label}: missing manifest results/{filename}")
            continue
        try:
            manifest = json.loads(path.read_text())
        except (OSError, json.JSONDecodeError) as exc:
            errors.append(f"{label}: cannot read results/{filename}: {exc}")
            continue
        if not isinstance(manifest, Mapping):
            errors.append(f"{label}: manifest results/{filename} is not a JSON object")
            continue
        for error in validate_recorded_paths(manifest):
            errors.append(f"{label}: {error}")
        for error in validate_manifest_inputs(manifest, root):
            errors.append(f"{label}: {error}")
    return errors


def _extract_manifest_dirty(name: str, manifest: Mapping[str, Any]) -> list[tuple[str, object]]:
    """Return (label, git_dirty) records for an active manifest."""
    if name == "profiles":
        rows: list[tuple[str, object]] = []
        for fidelity in STUDY_PROFILE_KEYS:
            entry = manifest.get(fidelity)
            if isinstance(entry, Mapping):
                rows.append((f"profiles.{fidelity}", entry.get("git_dirty")))
            else:
                rows.append((f"profiles.{fidelity}", None))
        return rows
    if name == "demo":
        meta = manifest.get("meta")
        if isinstance(meta, Mapping):
            return [(name, meta.get("git_dirty"))]
        return [(name, None)]
    env = manifest.get("environment")
    dirty = manifest.get("git_dirty")
    if dirty is None and isinstance(env, Mapping):
        dirty = env.get("git_dirty")
    return [(name, dirty)]


def check_manifest_provenance(root: Path = REPO_ROOT) -> list[str]:
    """Validate clean working-tree flags and matching study inputs across active manifests."""
    root = Path(root)
    errors: list[str] = []

    for name in ACTIVE_MANIFEST_NAMES:
        path = root / "results" / f"{name}.json"
        if not path.is_file():
            errors.append(f"{name}: missing active manifest results/{name}.json")
            continue
        try:
            manifest = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as exc:
            errors.append(f"{name}: cannot read results/{name}.json: {exc}")
            continue
        if not isinstance(manifest, Mapping):
            errors.append(f"{name}: results/{name}.json is not a JSON object")
            continue
        for label, dirty in _extract_manifest_dirty(name, manifest):
            if dirty is not False:
                errors.append(f"{label}: git_dirty must be false for recorded provenance (got {dirty!r})")
        if name == "profiles":
            input_maps = []
            for fidelity in STUDY_PROFILE_KEYS:
                entry = manifest.get(fidelity)
                inputs = entry.get("inputs") if isinstance(entry, Mapping) else None
                if not isinstance(inputs, Mapping) or not inputs:
                    errors.append(f"profiles.{fidelity}: missing recorded input hashes")
                else:
                    input_maps.append(json.dumps(inputs, sort_keys=True))
            if len(input_maps) == len(STUDY_PROFILE_KEYS) and len(set(input_maps)) > 1:
                errors.append("profiles: study profiles disagree on recorded input hashes")

    return errors


def check_recorded_results(root: Path = REPO_ROOT) -> list[str]:
    """Return error strings for missing/empty, failed, or provenance-inconsistent recorded result manifests."""
    root = Path(root)
    errors: list[str] = []

    for name in REQUIRED_RESULT_NAMES:
        rel = f"results/{name}.json"
        path = root / rel
        if not (path.is_file() and path.stat().st_size > 0):
            errors.append(f"missing or empty recorded result: {rel}")

    def load(name: str) -> dict[str, Any] | None:
        path = root / "results" / f"{name}.json"
        if not path.is_file() or path.stat().st_size == 0:
            return None
        try:
            data = json.loads(path.read_text())
        except (OSError, json.JSONDecodeError) as exc:
            errors.append(f"results/{name}.json invalid JSON: {exc}")
            return None
        if not isinstance(data, dict):
            errors.append(f"results/{name}.json is not a JSON object")
            return None
        return data

    def require_cond(condition: bool, message: str) -> None:
        if not condition:
            errors.append(message)

    demo = load("demo")
    if demo is not None:
        summary = demo.get("summary", {})
        require_cond(summary.get("all_passed") is True, "results/demo.json all_passed != True")
        require_cond(summary.get("checks_passed", 0) >= 13, "results/demo.json missing live carriage check")

    fed = load("federation")
    if fed is not None:
        require_cond(fed.get("summary", {}).get("all_passed") is True, "results/federation.json all_passed != True")

    carriage = load("carriage")
    if carriage is not None:
        require_cond(carriage.get("data", {}).get("all_passed") is True, "results/carriage.json all_passed != True")

    replay = load("replay")
    if replay is not None:
        require_cond(
            replay.get("all_passed") is True and len(replay.get("matches", [])) == 6,
            "results/replay.json missing passing replay barriers",
        )

    failover = load("failover")
    if failover is not None:
        require_cond(failover.get("data", {}).get("passed") is True, "results/failover.json passed != True")

    trunk = load("trunk")
    if trunk is not None:
        require_cond(trunk.get("summary", {}).get("all_passed") is True, "results/trunk.json all_passed != True")

    if not errors:
        errors.extend(check_manifest_provenance(root))
    return errors


def _load_result(root: Path, name: str) -> dict[str, Any]:
    data = json.loads((root / "results" / (name + ".json")).read_text())
    if not isinstance(data, dict):
        raise ValueError(f"results/{name}.json is not a JSON object")
    return data


def _route_rows(fed: dict[str, Any]) -> list[str]:
    routes = next(
        row["details"]["routes"] for row in fed["scenarios"] if row["name"] == "largest_operator_loss_and_multihop"
    )
    rows = []
    for route, values in routes.items():
        before, after, disconnected, policy = (
            values[k]
            for k in (
                "before_delivered_pairs",
                "after_delivered_pairs",
                "physical_bottleneck_lost_pairs",
                "policy_lost_pairs",
            )
        )
        require(before == after + disconnected + policy, f"route pair conservation failed for {route}")
        rows.append(f"{route} & {before} & {after} & {disconnected} & {policy}" + r" \\")
    return rows


def _trunk_rows(trunk: dict[str, Any]) -> tuple[list[str], dict[str, Any]]:
    svi_index = {(r["case"], r["policy"]): r for r in trunk["shared_vs_independent"]}
    cs_shared = {(r["case"], r["policy"]): r for r in trunk.get("case_summaries", []) if r.get("mode") == "shared_fifo"}
    svi_chk = trunk["checks"]["shared_vs_independent_effects_verified"]
    asym_near = svi_index[("scale_2b_asymmetric_burst", "near")]
    bal_near_cs = cs_shared[("scale_2b_balanced", "near")]
    mixed_row = svi_index[("scale_2b_mixed_policy", "mixed")]
    mixed_station = next(r for r in mixed_row["regions"] if r["name"] == "Station")
    tri_direct = svi_index[("scale_2b_tri_region", "direct")]
    tri_near = svi_index[("scale_2b_tri_region", "near")]
    tri_mars = next(r for r in tri_direct["regions"] if r["name"] == "Mars")
    tri_luna = next(r for r in tri_direct["regions"] if r["name"] == "Luna")
    trunk_case_labels = {
        "scale_2b_balanced": "Balanced (2B)",
        "scale_2b_asymmetric_burst": "Asymmetric burst (2B)",
        "scale_2b_staggered": "Staggered peaks (2B)",
        "scale_2b_mixed_policy": "Mixed policy (2B)",
        "scale_2b_outage_tight": "Outage tight cap (2B)",
        "scale_2b_tri_region": "Tri-region RTT (2B)",
    }
    rows = []
    for case_key, label in trunk_case_labels.items():
        policies = ["mixed"] if case_key == "scale_2b_mixed_policy" else ["direct", "near"]
        for pol in policies:
            row = svi_index[(case_key, pol)]
            sh_c = row["shared_completion_pct"]
            in_c = row["independent_completion_pct"]
            dc = row["delta_completion_pp"]
            cs_row = cs_shared.get((case_key, pol))
            if cs_row is not None and "frac_1s_mean" in cs_row:
                sh_1s = float(cs_row["frac_1s_mean"]) * 100.0
            else:
                sh_1s = sum(r["shared_1s_pct"] for r in row["regions"]) / len(row["regions"])
            rows.append(
                f"{label} & \\code{{{pol}}} & {sh_c:.1f} & {in_c:.1f} & {dc:+.1f} "
                f"& {sh_1s:.1f} & {row['shared_jain']:.4f}" + r" \\"
            )
    metrics = {
        "svi_chk": svi_chk,
        "asym_near": asym_near,
        "bal_near_cs": bal_near_cs,
        "mixed_station": mixed_station,
        "tri_mars": tri_mars,
        "tri_luna": tri_luna,
        "tri_near": tri_near,
    }
    return rows, metrics


@dataclass
class _RecordedData:
    demo: dict[str, Any]
    fed: dict[str, Any]
    carriage: dict[str, Any]
    replay: dict[str, Any]
    geometry: dict[str, Any]
    failover: dict[str, Any]
    trunk: dict[str, Any]
    physical: dict[str, Any]
    censored: dict[str, Any]
    pilot: dict[str, Any]
    profiles: dict[str, Any]


def _load_recorded_data(root: Path) -> _RecordedData:
    demo, fed, carriage, replay, geometry, failover, trunk = (
        _load_result(root, name)
        for name in ("demo", "federation", "carriage", "replay", "geometry", "failover", "trunk")
    )
    physical = _load_result(root, "physical")
    censored = _load_result(root, "censored")
    pilot = _load_result(root, "pilot")
    profiles = _load_result(root, "profiles")
    return _RecordedData(
        demo=demo,
        fed=fed,
        carriage=carriage,
        replay=replay,
        geometry=geometry,
        failover=failover,
        trunk=trunk,
        physical=physical,
        censored=censored,
        pilot=pilot,
        profiles=profiles,
    )


def _validate_recorded_suites(data: _RecordedData) -> tuple[str, dict[str, Any], dict[str, Any], dict[str, Any]]:
    demo, fed, carriage, replay = data.demo, data.fed, data.carriage, data.replay
    require(
        all(
            (
                demo["summary"]["all_passed"],
                fed["summary"]["all_passed"],
                carriage["data"]["all_passed"],
                replay["all_passed"],
            )
        ),
        "recorded suites did not all pass",
    )
    validate_failover(data.failover["data"])
    validate_trunk(data.trunk)
    physical = data.physical["data"]
    kind = classify_probe(physical)
    if classify_probe(data.censored["data"]) != "censored":
        raise ValueError("Missing the reference observation censored by Playwright")
    pilot = data.pilot["data"]
    floor = pilot["virtual_s"]
    if not (
        floor - 0.005 <= pilot["cold_s"] <= floor + max(0.25, floor / 4)
        and pilot["blocked"]
        and pilot["cache_bytes"] == 0
        and pilot["reconnect_s"] >= 2 * pilot["light_us"] / 1e6
        and "SSL_ERROR_BAD_CERT_DOMAIN" in pilot["identity"]
    ):
        raise ValueError("Scaled probe failed timing, isolation or TLS checks")

    checks = demo["checks"]
    require(all(c["pass"] for c in checks.values()), "a demo check did not pass")
    live = checks["live_signed_carriage_delivery_and_revocation"]
    validate_live_archive(live)
    writes = checks["action_drop_ack_reconcile_duplicate_conflict"]
    require(
        writes["wrong_receipt_status"] == writes["non_ok_503_status"] == "uncertain",
        "write receipt status not uncertain",
    )
    require(
        writes["reconciliation_mutations"] == 0 and writes["earth_total_commits"] == 1,
        "write reconciliation or duplicate commit invariant failed",
    )
    require(
        writes["changed_intent_origin_http"] == 409 and writes["unknown_after_reload"] == 3,
        "changed intent or reload reconciliation invariant failed",
    )
    require(
        any(c.get("changed_304_cache_policy") == "miss" for c in checks.values()),
        "changed 304 cache policy was not observed",
    )
    peering = next(
        row["details"] for row in fed["scenarios"] if row["name"] == "fresh_mars_peering_during_earth_outage"
    )
    require(
        peering["earth_unreachable"] and peering["mars_direct_delivery"] and peering["station_to_mars_delivery"],
        "fresh peering during Earth outage failed",
    )
    cold = checks["cold_warm_and_media"]
    require(cold["warm_bytes"] == 0, "warm cache hit transferred bytes")
    require(len(replay["matches"]) == 6, "expected six replay matches")

    scans = carriage["data"]["scenarios"]
    isolation = scans["s3_public_only_and_unprotected_payload_eliminated"]
    recovery = scans["s5_signed_stale_replay_rejection_after_restart"]
    rejected = isolation["wire_unprotected_payload_denied_before_persistence"]
    require(
        rejected["nack"] == "policy_rejected" and rejected["relay_fed_items_remaining"] == 0,
        "unprotected payload rejection invariant failed",
    )
    require(
        recovery["replay_nacks"] == ["policy_rejected", "policy_rejected"], "stale replay rejection invariant failed"
    )
    return kind, live, recovery, isolation


def _build_values(
    data: _RecordedData,
    kind: str,
    live: dict[str, Any],
    recovery: dict[str, Any],
    isolation: dict[str, Any],
    trunk_metrics: dict[str, Any],
) -> dict[str, Any]:
    demo, fed, carriage, replay = data.demo, data.fed, data.carriage, data.replay
    failover, trunk, pilot, geometry = data.failover, data.trunk, data.pilot, data.geometry
    physical = data.physical["data"]
    censored = data.censored
    checks_map = demo["checks"]
    writes = checks_map["action_drop_ack_reconcile_duplicate_conflict"]
    cold = checks_map["cold_warm_and_media"]
    prediction = checks_map["optional_prediction"]
    malformed = next(row["details"] for row in fed["scenarios"] if row["name"] == "malformed_input")
    scans = carriage["data"]["scenarios"]
    marks = recovery["post_restart_watermarks"]
    svi_chk = trunk_metrics["svi_chk"]
    asym_near = trunk_metrics["asym_near"]
    bal_near_cs = trunk_metrics["bal_near_cs"]
    mixed_station = trunk_metrics["mixed_station"]
    tri_mars = trunk_metrics["tri_mars"]
    tri_luna = trunk_metrics["tri_luna"]
    tri_near = trunk_metrics["tri_near"]
    pilot_data = pilot["data"]
    fo = failover["data"]
    return dict(
        coldTime=cold["cold_ms"],
        warmTime=cold["warm_ms"],
        coldBytes=cold["cold_bytes"],
        demoCount=demo["summary"]["checks_passed"],
        demoTotal=demo["summary"]["checks_total"],
        fedCount=fed["summary"]["passed"],
        fedTotal=fed["summary"]["total_scenarios"],
        fedMalformedCount=malformed["cases_verified"],
        fedWall=f"{fed['summary']['duration_s']:.2f}",
        firefoxVer=pilot_data["firefox"],
        physicalWait=f"{physical['seconds']:.2f}",
        physicalEnd="Firefox reported a network timeout" if kind == "browser" else "Playwright ended the observation",
        censoredWait=f"{censored['data']['seconds']:.2f}",
        prefetchOnUrls=len(prediction["on_prefetched_urls"]),
        prefetchOnBytes=prediction["on_prefetch_bytes"],
        archiveSearchHits=len(checks_map["authorized_archive_and_search"]["search_hits"]),
        actionCommits=writes["earth_total_commits"],
        replayBarriers=len(replay["matches"]),
        carriageCount=sum(t["passed"] for t in scans.values()),
        carriageTotal=len(scans),
        carriageWall=f"{carriage['elapsed_s']:.2f}",
        carriageRssMB=f"{carriage['max_child_rss'] / 1e6:.1f}",
        carriageMaxVer=marks["max_bundle_version"]["earth.test"],
        carriageMaxRevSeq=marks["max_revocation_seq"]["earth.test"],
        carriageStaleRej=len(recovery["replay_nacks"]),
        carriageMarsTlsRej=isolation["untrusted_mtls_peer_rejected"]["mars_tls_rejected_count"],
        geoSamples=geometry["summary"]["total_samples"],
        geoFlags=geometry["summary"]["flagged_gt_5pct_count"],
        failoverPrimaryMs=f"{fo['primary_s'] * 1000:.0f}",
        failoverSwitchMs=f"{fo['failover_s'] * 1000:.0f}",
        failoverRecoverMs=f"{fo['recovery_s'] * 1000:.0f}",
        failoverPrimaryBytes=fo["primary_cold_bytes"],
        failoverBackupBytes=fo["backup_bytes"],
        failoverWrites=fo["writes"],
        failoverWall=f"{failover['elapsed_s']:.2f}",
        liveHopBytes=live["delivered_earth_to_relay_bytes"],
        liveRevQueueBytes=live["revoked_while_disconnected_relay_queued_bytes"],
        liveTotalBytes=live["reconnected_total_carriage_bytes"],
        liveVersion=live["delivered_version"],
        trunkRuns=trunk["summary"]["total_runs"],
        trunkChecksPassed=trunk["summary"]["checks_passed"],
        trunkChecksTotal=trunk["summary"]["checks_total"],
        trunkWall=f"{trunk['execution']['wall_s']:.2f}",
        trunkCpu=f"{trunk['execution']['cpu_s']:.2f}",
        trunkRssMB=f"{trunk['execution']['rss_bytes'] / 1e6:.1f}",
        trunkOverlapPairs=trunk["overlap_summary"]["pairs_evaluated"],
        trunkOverlapMae=f"{trunk['overlap_summary']['overall_mae_comp_pp']:.2f}",
        trunkOverlapOneSecMae=f"{trunk['overlap_summary']['overall_mae_1s_pp']:.2f}",
        trunkOverlapBytesMae=f"{trunk['overlap_summary']['overall_mae_bytes_pct']:.2f}",
        trunkOverlapMaxThousand=f"{trunk['overlap_summary']['overlap_1024_max_comp_pp']:.2f}",
        trunkOverlapMaxComp=f"{trunk['overlap_summary']['overall_max_comp_pp']:.2f}",
        trunkOverlapMaxOneHour=f"{trunk['overlap_summary']['overall_max_3600s_pp']:.2f}",
        trunkAsymStationDelta=f"{abs(svi_chk['asymmetric_station_interference_pp']):.1f}",
        trunkAsymNearAll=f"{asym_near['shared_completion_pct']:.1f}",
        trunkStaggeredDelta=f"{svi_chk['staggered_multiplexing_gain_pp']:.1f}",
        trunkBalancedOneSecGain=f"{svi_chk['balanced_2b_near_1s_gain_pp']:.1f}",
        trunkBalancedCompGain=f"{svi_chk['balanced_2b_near_comp_gain_pp']:.1f}",
        trunkBalancedByteSave=f"{svi_chk['balanced_2b_near_byte_reduction_pct']:.1f}",
        trunkBalancedPerTaskByteSave=f"{svi_chk['balanced_2b_near_bytes_per_completed_reduction_pct']:.1f}",
        trunkBalancedBgMB=f"{bal_near_cs['background_bytes_mean'] / 1e6:.1f}",
        trunkBalancedTotalTB=f"{bal_near_cs['total_bytes_mean'] / 1e12:.1f}",
        trunkMixedStationOneSec=f"{svi_chk['mixed_policy_station_1s_pct']:.1f}",
        trunkMixedStationDelta=f"{abs(mixed_station['delta_shared_minus_ind_pp']):.1f}",
        trunkTriMarsDirect=f"{tri_mars['shared_completion_pct']:.1f}",
        trunkTriLunaDirect=f"{tri_luna['shared_completion_pct']:.1f}",
        trunkTriNearAll=f"{tri_near['shared_completion_pct']:.1f}",
    )


def _append_geometry_rows(lines: list[str], geometry: dict[str, Any]) -> None:
    lines.append(r"\newcommand{\nnGeometry}{%")
    for case in dict.fromkeys(r["case"] for r in geometry["comparisons"]):
        samples = sorted((r for r in geometry["comparisons"] if r["case"] == case), key=lambda r: r["t_days"])
        end = samples[-1]
        pos = max(r["relative_position_error_pct"] for r in samples)
        dist = max(r["relative_distance_error_pct"] for r in samples)
        flags = sum(r["flag_gt_5pct"] for r in samples)
        lines.append(
            f"{case} & {end['t_days']:g} & {len(samples)} & {pos:.4f} & {dist:.4f}"
            f" & {end['horizons_light_s']:.4f} / {end['nearnet_light_s']:.4f} & {flags}" + r" \\"
        )
        geo_label = {"Earth-Mars Baseline": "EarthMars", "Moon@Earth": "Moon"}.get(case)
        if geo_label:
            # The prose refers to the radial error at the last lunar sample,
            # whereas the geometry table gives the maximum over the entire span.
            radial = end["relative_distance_error_pct"] if geo_label == "Moon" else dist
            extras = [("Days", f"{end['t_days']:g}"), ("PosErr", f"{pos:.4f}"), ("DistErr", f"{radial:.4f}")]
            if geo_label == "Moon":
                peak = max(samples, key=lambda row: row["relative_position_error_pct"])
                extras.append(("PeakDay", f"{peak['t_days']:g}"))
                extras.append(("EndPosErr", f"{end['relative_position_error_pct']:.4f}"))
                extras.append(("MaxDistErr", f"{dist:.4f}"))
            for name, value in extras:
                lines.insert(0, r"\newcommand{\nngeo" + geo_label + name + "}{" + value + "}")


def _render_evidence_lines(root: Path) -> tuple[list[str], str]:
    data = _load_recorded_data(root)
    kind, live, recovery, isolation = _validate_recorded_suites(data)
    route_rows = _route_rows(data.fed)
    trunk_rows, trunk_metrics = _trunk_rows(data.trunk)

    values = _build_values(data, kind, live, recovery, isolation, trunk_metrics)
    lines = [r"\newcommand{\nn" + k + "}{" + str(v) + "}" for k, v in values.items()]
    lines += [r"\newcommand{\nnRoutes}{%", *route_rows, "}"]
    lines += [r"\newcommand{\nnTrunkRows}{%", *trunk_rows, "}"]
    lines.append(r"\newcommand{\nnActiveProvenanceSentence}{All nine active manifests record clean inputs.}")
    lines.append(r"\newcommand{\nnManifestRows}{%")
    for name in DEFAULT_MANIFEST_NAMES:
        role = "Reference" if name in HISTORICAL_MANIFEST_NAMES else "Current"
        lines.append(r"\code{" + name + ".json} & " + role + r" \\")
    lines.append("}")
    _append_geometry_rows(lines, data.geometry)
    lines.append("}")
    stamp = hashlib.sha256("\n".join(lines).encode("utf-8")).hexdigest()[:16]
    lines.insert(0, r"\newcommand{\nnEvidenceStamp}{" + stamp + "}")
    return lines, stamp


def render_evidence(root: Path, folder: Path) -> list[Path]:
    lines, _ = _render_evidence_lines(root)
    out = folder / "evidence.tex"
    out.write_text("\n".join(lines + [""]))
    return [out]


def _study_metric_pct(root: Path, case: str, mode: str, col: str) -> str:
    csv_path = root / "results" / "case_policy_metrics.csv"
    with csv_path.open(newline="", encoding="utf-8") as stream:
        for row in csv.DictReader(stream):
            if row.get("case") == case and row.get("mode") == mode:
                return f"{float(row[col]) * 100:.2f}"
    raise ValueError(f"Missing study metric {case}/{mode}/{col} in {csv_path}")


def trunk_outage_tight_breakdown(root: Path) -> tuple[str, str, str]:
    """Return formatted (outage_pct, timeout_pct, loss_pct) for direct shared_fifo scale_2b_outage_tight."""
    trunk = _load_result(root, "trunk")
    for row in trunk.get("case_summaries", []):
        if (
            row.get("case") == "scale_2b_outage_tight"
            and row.get("policy") == "direct"
            and row.get("mode") == "shared_fifo"
        ):
            return (
                f"{float(row['drop_outage_frac_mean']) * 100:.1f}%",
                f"{float(row['timeout_frac_mean']) * 100:.1f}%",
                f"{float(row['drop_loss_frac_mean']) * 100:.1f}%",
            )
    raise ValueError("Missing scale_2b_outage_tight direct shared_fifo row in results/trunk.json")


def check_paper_and_doc_sync(root: Path = REPO_ROOT) -> list[str]:
    """Verify compiled PDF metadata, active provenance, and headline paper/doc metrics stay synced with results/."""
    root = Path(root)
    errors: list[str] = []
    errors.extend(check_manifest_provenance(root))
    _, stamp = _render_evidence_lines(root)

    pdf_path = root / "output" / "pdf" / "nearnet.pdf"
    if not pdf_path.is_file() or pdf_path.stat().st_size == 0:
        errors.append("missing or empty compiled PDF: output/pdf/nearnet.pdf (rebuild with make paper)")
    else:
        raw_pdf = pdf_path.read_bytes()
        marker = f"evidence:{stamp}"
        ascii_marker = marker.encode("ascii")
        pdf_utf16_marker = "".join(f"\\000{ch}" for ch in marker).encode("ascii")
        if ascii_marker not in raw_pdf and pdf_utf16_marker not in raw_pdf:
            errors.append(f"stale output/pdf/nearnet.pdf: missing evidence stamp {marker} (rebuild with make paper)")

    physical = _load_result(root, "physical")["data"]
    phys_wait = f"{physical['seconds']:.2f}"
    phys_kind = classify_probe(physical)
    for rel in ("README.md", "docs/verification.md", "results/README.md"):
        doc_path = root / rel
        if not doc_path.is_file():
            errors.append(f"missing doc file: {rel}")
            continue
        doc_text = doc_path.read_text(encoding="utf-8")
        if phys_wait not in doc_text:
            errors.append(f"{rel} does not cite current results/physical.json wait time ({phys_wait} s)")
        if phys_kind == "browser" and "NS_ERROR_NET_TIMEOUT" not in doc_text:
            errors.append(f"{rel} does not reflect native Firefox NS_ERROR_NET_TIMEOUT in results/physical.json")
        if phys_kind == "censored" and "Playwright" not in doc_text:
            errors.append(f"{rel} does not reflect Playwright censoring in results/physical.json")

    for rel in ("README.md", "docs/provenance.md"):
        if not (root / rel).is_file():
            errors.append(f"missing doc file: {rel}")
    eval_tex_path = root / "paper" / "sections" / "05_evaluation.tex"
    if eval_tex_path.is_file():
        eval_tex = eval_tex_path.read_text(encoding="utf-8")
        if r"\nnActiveProvenanceSentence" not in eval_tex:
            errors.append("paper/sections/05_evaluation.tex must use \\nnActiveProvenanceSentence")

    # Verify docs/trunk.md scale_2b_outage_tight direct breakdown matches results/trunk.json.
    trunk_doc = root / "docs" / "trunk.md"
    if trunk_doc.is_file():
        trunk_text = trunk_doc.read_text(encoding="utf-8")
        try:
            outage_pct, timeout_pct, loss_pct = trunk_outage_tight_breakdown(root)
            expected_phrase = f"{outage_pct} outage drops, {timeout_pct} timeouts, {loss_pct} loss"
            if expected_phrase not in trunk_text:
                errors.append(f"docs/trunk.md missing current scale_2b_outage_tight breakdown ({expected_phrase})")
        except (OSError, ValueError, json.JSONDecodeError) as exc:
            errors.append(f"cannot verify docs/trunk.md outage breakdown: {exc}")

    checks = (
        ("nominal", "direct", "c1"),
        ("nominal", "cache", "c1"),
        ("nominal", "near", "c1"),
        ("nominal", "no_adapt", "c1"),
        ("short", "near", "c3600"),
        ("short", "direct", "c3600"),
        ("short", "no_dedup", "c3600"),
    )
    readme_text = (root / "README.md").read_text(encoding="utf-8")
    paper_text = (root / "paper" / "main.tex").read_text(encoding="utf-8")
    for case, mode, col in checks:
        pct = _study_metric_pct(root, case, mode, col)
        if f"{pct}%" not in readme_text:
            errors.append(f"README.md missing headline metric {case}/{mode}/{col} = {pct}%")
        if f"{pct}\\%" not in paper_text:
            errors.append(f"paper/main.tex missing headline metric {case}/{mode}/{col} = {pct}%")

    return errors


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Nearnet recorded evidence validation.")
    parser.add_argument(
        "--check-results",
        "--check",
        dest="check_results",
        action="store_true",
        help="Verify presence, pass status, and clean consistent provenance of recorded result manifests.",
    )
    parser.add_argument(
        "--check-publication",
        action="store_true",
        help="Verify recorded results, clean publication provenance, and paper/doc sync.",
    )
    args = parser.parse_args(list(argv) if argv is not None else None)
    if not args.check_results and not args.check_publication:
        parser.print_help()
        return 2
    errors = check_recorded_results(REPO_ROOT)
    if args.check_publication:
        errors.extend(check_paper_and_doc_sync(REPO_ROOT))
    if errors:
        for error in errors:
            print(error, file=sys.stderr)
        return 1
    label = "Publication check" if args.check_publication else "Recorded results check"
    print(f"{label} OK ({len(REQUIRED_RESULT_NAMES)} files verified)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
