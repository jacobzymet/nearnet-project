#!/usr/bin/env python3
"""
Validate Nearnet's Rust Keplerian orbital geometry against NASA/JPL Horizons REST API.

Fetches:
  1. Osculating orbital elements at epoch 2026-Jan-01 00:00 TDB (JD 2461041.5),
     referenced to ICRF / Ecliptic J2000, for Earth (399 @ Sun 10), Mars (499 @ Sun 10),
     and Moon (301 @ Earth 399).
  2. Reference Horizons state vectors (X, Y, Z in km) across representative multi-epoch windows.
  3. Runs the compiled Rust `orbit ephemeris` binary on the exact same osculating elements.
  4. Computes position error (km), inter-body distance error (km & %), one-way light-time
     error (s & %), flags any relative error > 5%, and writes results/geometry.json with
     full provenance (command, Python/Rust versions, API URLs, and SHA-256 hashes).
"""

from __future__ import annotations

import datetime
import json
import math
import platform
import re
import subprocess as sp
import sys
import tempfile
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

from _shared import BUILD_TIMEOUT_S, DEFAULT_CMD_TIMEOUT_S, REPO_ROOT, python_command, run_cmd, sha256_bytes

RESULTS_PATH = REPO_ROOT / "results" / "geometry.json"
C_KM_PER_S = 299_792.458
EPOCH_ISO = "2026-01-01T00:00:00Z"
EPOCH_TDB_LABEL = "2026-Jan-01 00:00 TDB"
EPOCH_JD = 2461041.5
REFERENCE_FRAME = "ICRF"
REFERENCE_PLANE = "Ecliptic J2000"
FLAG_THRESHOLD_PCT = 5.0


def run_version_cmd(cmd: list[str]) -> str:
    try:
        return run_cmd(cmd, cwd=REPO_ROOT, timeout=DEFAULT_CMD_TIMEOUT_S)
    except (OSError, sp.SubprocessError) as exc:
        return f"unavailable ({exc})"


def find_orbit_binary() -> Path:
    for rel in ("target/release/orbit", "target/debug/orbit"):
        p = REPO_ROOT / rel
        if p.exists():
            return p
    run_cmd(["cargo", "build", "--bin", "orbit"], cwd=REPO_ROOT, timeout=BUILD_TIMEOUT_S)
    return REPO_ROOT / "target/debug/orbit"


def fetch_horizons(params: dict[str, str]) -> tuple[str, dict[str, Any], str]:
    qs = urllib.parse.urlencode(params, safe="'@:-")
    url = f"https://ssd.jpl.nasa.gov/api/horizons.api?{qs}"
    req = urllib.request.Request(url, headers={"User-Agent": "nearnet-orbit-validator/0.1"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        raw_bytes = resp.read()
    digest = sha256_bytes(raw_bytes)
    data = json.loads(raw_bytes.decode("utf-8"))
    if "error" in data:
        raise RuntimeError(f"Horizons API error: {data['error']}")
    return url, data, digest


def parse_elements(result_text: str) -> dict[str, float]:
    m = re.search(r"\$\$SOE(.*?)\$\$EOE", result_text, re.S)
    if not m:
        raise RuntimeError("Could not find $$SOE..$$EOE block in Horizons ELEMENTS response")
    block = m.group(1)

    def grab(label: str) -> float:
        pat = rf"\b{re.escape(label)}\s*=\s*([+-]?\d+\.\d+E[+-]?\d+|[+-]?\d+(?:\.\d+)?)"
        mm = re.search(pat, block)
        if not mm:
            raise RuntimeError(f"Could not parse orbital element {label} from:\n{block[:500]}")
        return float(mm.group(1))

    # Use the same relative gravitational parameter as the element conversion.
    gm = re.search(r"Keplerian GM\s*:\s*([\d.+Ee-]+)\s+km\^3/s\^2", result_text)
    if not gm or not math.isfinite(mu := float(gm.group(1))) or mu <= 0:
        raise ValueError("Missing or invalid Horizons Keplerian GM in km^3/s^2")
    return {
        "mu_km3_s2": mu,
        "eccentricity": grab("EC"),
        "semi_major_axis_km": grab("A"),
        "inclination_deg": grab("IN"),
        "raan_deg": grab("OM"),
        "arg_periapsis_deg": grab("W"),
        "mean_anomaly_deg": grab("MA"),
    }


def parse_vectors(result_text: str) -> list[dict[str, Any]]:
    m = re.search(r"\$\$SOE(.*?)\$\$EOE", result_text, re.S)
    if not m:
        raise RuntimeError("Could not find $$SOE..$$EOE block in Horizons VECTORS response")
    block = m.group(1).strip()
    entries: list[dict[str, Any]] = []
    lines = [ln.strip() for ln in block.splitlines() if ln.strip()]
    i = 0
    while i < len(lines):
        jd_match = re.match(r"^(\d+\.\d+)\s*=\s*(A\.D\.\s+[^ ]+\s+[^ ]+)", lines[i])
        if jd_match and i + 1 < len(lines):
            jd = float(jd_match.group(1))
            label = jd_match.group(2)
            vec_line = lines[i + 1]
            xm = re.search(r"X\s*=\s*([+-]?\d+\.\d+E[+-]?\d+)", vec_line)
            ym = re.search(r"Y\s*=\s*([+-]?\d+\.\d+E[+-]?\d+)", vec_line)
            zm = re.search(r"Z\s*=\s*([+-]?\d+\.\d+E[+-]?\d+)", vec_line)
            if xm and ym and zm:
                entries.append(
                    {
                        "jd": jd,
                        "epoch_label": label,
                        "t_s": round((jd - EPOCH_JD) * 86400.0, 3),
                        "pos_km": [float(xm.group(1)), float(ym.group(1)), float(zm.group(1))],
                    }
                )
            i += 2
            continue
        i += 1
    return entries


def extract_kernel_source(result_text: str) -> str:
    m = re.search(r"Target body name:.*", result_text)
    c = re.search(r"Center body name:.*", result_text)
    parts = []
    if m:
        parts.append(m.group(0).strip())
    if c:
        parts.append(c.group(0).strip())
    return " | ".join(parts)


def vec_norm(v: list[float]) -> float:
    return math.sqrt(v[0] ** 2 + v[1] ** 2 + v[2] ** 2)


def vec_sub(a: list[float], b: list[float]) -> list[float]:
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def fetch_elements(
    provenance_queries: list[dict[str, Any]],
    data_hashes: dict[str, str],
    *,
    command: str,
    center: str,
    name: str,
    key: str,
) -> dict[str, float]:
    url, data, digest = fetch_horizons(
        {
            "format": "json",
            "COMMAND": f"'{command}'",
            "OBJ_DATA": "'NO'",
            "MAKE_EPHEM": "'YES'",
            "EPHEM_TYPE": "'ELEMENTS'",
            "CENTER": f"'{center}'",
            "OUT_UNITS": "'KM-S'",
            "REF_PLANE": "'ECLIPTIC'",
            "REF_SYSTEM": "'ICRF'",
            "START_TIME": "'2026-01-01'",
            "STOP_TIME": "'2026-01-02'",
            "STEP_SIZE": "'1d'",
        }
    )
    data_hashes[f"horizons_{key}_sha256"] = digest
    provenance_queries.append(
        {
            "purpose": f"{name} osculating elements at epoch {EPOCH_TDB_LABEL} (plane: {REFERENCE_PLANE})",
            "url": url,
            "response_sha256": digest,
            "signature": data.get("signature", {}),
            "header": extract_kernel_source(data["result"]),
        }
    )
    return parse_elements(data["result"])


def fetch_vectors(
    provenance_queries: list[dict[str, Any]],
    data_hashes: dict[str, str],
    *,
    command: str,
    center: str,
    start: str,
    stop: str,
    step: str,
    name: str,
    key: str,
) -> list[dict[str, Any]]:
    url, data, digest = fetch_horizons(
        {
            "format": "json",
            "COMMAND": f"'{command}'",
            "OBJ_DATA": "'NO'",
            "MAKE_EPHEM": "'YES'",
            "EPHEM_TYPE": "'VECTORS'",
            "CENTER": f"'{center}'",
            "OUT_UNITS": "'KM-S'",
            "REF_PLANE": "'ECLIPTIC'",
            "REF_SYSTEM": "'ICRF'",
            "VEC_TABLE": "'1'",
            "START_TIME": f"'{start}'",
            "STOP_TIME": f"'{stop}'",
            "STEP_SIZE": f"'{step}'",
        }
    )
    data_hashes[f"horizons_{key}_sha256"] = digest
    provenance_queries.append(
        {
            "purpose": f"{name} reference vectors ({start}..{stop}, step {step}, plane: {REFERENCE_PLANE})",
            "url": url,
            "response_sha256": digest,
            "signature": data.get("signature", {}),
            "header": extract_kernel_source(data["result"]),
        }
    )
    return parse_vectors(data["result"])


def build_validation_scenario(
    earth_el: dict[str, float], mars_el: dict[str, float], moon_el: dict[str, float]
) -> dict[str, Any]:
    return {
        "name": "horizons_validation_model",
        "description": (
            "Two-body Keplerian validation model seeded from NASA JPL Horizons osculating elements "
            "at epoch 2026-Jan-01 00:00 TDB, reference plane Ecliptic J2000 (ICRF)"
        ),
        "epoch_iso": EPOCH_ISO,
        "seed": 1,
        "duration_s": 86400,
        "contact_step_s": 3600,
        "trajectory_samples": 16,
        "bodies": [
            {"id": "sun", "name": "Sun", "parent": None, "radius_km": 695700.0, "color": "#ffd54f", "orbit": None},
            {
                "id": "earth",
                "name": "Earth",
                "parent": "sun",
                "radius_km": 6371.0,
                "color": "#4da6ff",
                "orbit": earth_el,
            },
            {"id": "mars", "name": "Mars", "parent": "sun", "radius_km": 3389.5, "color": "#ff7043", "orbit": mars_el},
            {
                "id": "moon",
                "name": "Moon",
                "parent": "earth",
                "radius_km": 1737.4,
                "color": "#cfd8dc",
                "orbit": moon_el,
            },
        ],
        "stations": [],
        "links": [],
        "populations": [],
    }


def run_rust_ephemeris(
    orbit_bin: Path, validation_scenario: dict[str, Any], times_s: list[float], tag: str, data_hashes: dict[str, str]
) -> list[dict[str, Any]]:
    with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as tf:
        json.dump(validation_scenario, tf)
        tmp_path = tf.name
    try:
        cmd = [str(orbit_bin), "ephemeris", "--scenario", tmp_path, "--times-s", ",".join(f"{t:.3f}" for t in times_s)]
        out = run_cmd(cmd, cwd=REPO_ROOT, timeout=DEFAULT_CMD_TIMEOUT_S, strip=False)
        data_hashes[f"rust_ephemeris_{tag}_sha256"] = sha256_bytes(out.encode("utf-8"))
        return json.loads(out)
    finally:
        Path(tmp_path).unlink(missing_ok=True)


def compare_vectors(
    case: str, epoch_label: str, t_s: float, horizons_vec: list[float], nearnet_vec: list[float]
) -> dict[str, Any]:
    err_km = vec_norm(vec_sub(nearnet_vec, horizons_vec))
    dist_h = vec_norm(horizons_vec)
    dist_n = vec_norm(nearnet_vec)
    rel_pos_pct = 100.0 * err_km / dist_h
    rel_dist_pct = 100.0 * abs(dist_n - dist_h) / dist_h
    return {
        "case": case,
        "epoch_label": epoch_label,
        "t_days": round(t_s / 86400.0, 2),
        "horizons_vec_km": [round(x, 3) for x in horizons_vec],
        "nearnet_vec_km": [round(x, 3) for x in nearnet_vec],
        "horizons_distance_km": round(dist_h, 3),
        "nearnet_distance_km": round(dist_n, 3),
        "horizons_light_s": round(dist_h / C_KM_PER_S, 4),
        "nearnet_light_s": round(dist_n / C_KM_PER_S, 4),
        "position_error_km": round(err_km, 3),
        "relative_position_error_pct": round(rel_pos_pct, 5),
        "relative_distance_error_pct": round(rel_dist_pct, 5),
        "flag_gt_5pct": (rel_pos_pct > FLAG_THRESHOLD_PCT) or (rel_dist_pct > FLAG_THRESHOLD_PCT),
    }


HELIO_START = "2026-01-01"
HELIO_STOP = "2026-07-01"
HELIO_STEP_DAYS = 30
LUNAR_START = "2026-01-01"
LUNAR_STOP = "2026-01-25"
LUNAR_STEP_DAYS = 4


def expected_epoch_offsets_s(start_iso: str, stop_iso: str, step_days: int) -> list[float]:
    """Return expected t_s offsets (seconds from EPOCH_ISO) for an inclusive date grid."""
    if step_days <= 0:
        raise ValueError(f"step_days must be positive, got {step_days}")
    epoch = datetime.date.fromisoformat(EPOCH_ISO[:10])
    start = datetime.date.fromisoformat(start_iso)
    stop = datetime.date.fromisoformat(stop_iso)
    if stop < start:
        raise ValueError(f"stop date {stop_iso} precedes start date {start_iso}")
    offsets: list[float] = []
    cur = start
    delta = datetime.timedelta(days=step_days)
    while cur <= stop:
        offsets.append(round((cur - epoch).days * 86400.0, 3))
        cur += delta
    return offsets


def index_samples_by_timestamp(
    samples: list[dict[str, Any]], expected_times_s: list[float], *, label: str
) -> dict[float, dict[str, Any]]:
    """Index samples by rounded timestamp t_s, requiring every expected epoch exactly once."""
    if not expected_times_s:
        raise ValueError(f"{label}: expected_times_s must be non-empty")
    expected_keys = [round(float(t), 3) for t in expected_times_s]
    expected_set = set(expected_keys)
    indexed: dict[float, dict[str, Any]] = {}
    duplicates: list[float] = []
    unexpected: list[float] = []

    for sample in samples:
        raw_t = sample.get("t_s")
        if not isinstance(raw_t, (int, float)) or isinstance(raw_t, bool) or not math.isfinite(raw_t):
            raise ValueError(f"{label}: sample has non-finite timestamp {raw_t!r}")
        key = round(float(raw_t), 3)
        if key in indexed:
            duplicates.append(key)
            continue
        if key not in expected_set:
            unexpected.append(key)
            continue
        indexed[key] = sample

    if duplicates:
        raise ValueError(f"{label}: repeated timestamp(s) {duplicates}")
    if unexpected:
        raise ValueError(f"{label}: unexpected timestamp(s) {unexpected}")
    missing = [key for key in expected_keys if key not in indexed]
    if missing:
        raise ValueError(f"{label}: missing expected timestamp(s) {missing}")
    return indexed


def collect_comparisons(
    orbit_bin: Path,
    validation_scenario: dict[str, Any],
    earth_vecs: list[dict[str, Any]],
    mars_vecs: list[dict[str, Any]],
    moon_vecs: list[dict[str, Any]],
    data_hashes: dict[str, str],
    *,
    expected_helio_times_s: list[float] | None = None,
    expected_moon_times_s: list[float] | None = None,
) -> list[dict[str, Any]]:
    helio_expected = (
        list(expected_helio_times_s)
        if expected_helio_times_s is not None
        else expected_epoch_offsets_s(HELIO_START, HELIO_STOP, HELIO_STEP_DAYS)
    )
    moon_expected = (
        list(expected_moon_times_s)
        if expected_moon_times_s is not None
        else expected_epoch_offsets_s(LUNAR_START, LUNAR_STOP, LUNAR_STEP_DAYS)
    )

    earth_by_t = index_samples_by_timestamp(earth_vecs, helio_expected, label="Horizons Earth@Sun")
    mars_by_t = index_samples_by_timestamp(mars_vecs, helio_expected, label="Horizons Mars@Sun")
    moon_by_t = index_samples_by_timestamp(moon_vecs, moon_expected, label="Horizons Moon@Earth")

    helio_rust = run_rust_ephemeris(orbit_bin, validation_scenario, helio_expected, "heliocentric", data_hashes)
    helio_rust_by_t = index_samples_by_timestamp(helio_rust, helio_expected, label="Rust heliocentric ephemeris")

    moon_rust = run_rust_ephemeris(orbit_bin, validation_scenario, moon_expected, "lunar", data_hashes)
    moon_rust_by_t = index_samples_by_timestamp(moon_rust, moon_expected, label="Rust lunar ephemeris")

    comparisons: list[dict[str, Any]] = []
    for t_s in helio_expected:
        ev = earth_by_t[t_s]
        mv = mars_by_t[t_s]
        rs = helio_rust_by_t[t_s]
        if ev.get("epoch_label") != mv.get("epoch_label"):
            raise ValueError(
                f"Mismatched Horizons epoch labels at t_s={t_s}: "
                f"Earth={ev.get('epoch_label')!r} vs Mars={mv.get('epoch_label')!r}"
            )

        h_e = ev["pos_km"]
        n_e = rs["bodies"]["earth"]
        comparisons.append(compare_vectors("Earth@Sun", ev["epoch_label"], t_s, h_e, n_e))

        h_m = mv["pos_km"]
        n_m = rs["bodies"]["mars"]
        comparisons.append(compare_vectors("Mars@Sun", mv["epoch_label"], t_s, h_m, n_m))

        # Earth-Mars interplanetary baseline
        h_em_vec = vec_sub(h_m, h_e)
        n_em_vec = vec_sub(n_m, n_e)
        comparisons.append(compare_vectors("Earth-Mars Baseline", ev["epoch_label"], t_s, h_em_vec, n_em_vec))

    # Moon @ Earth geocentric baseline
    for t_s in moon_expected:
        mv = moon_by_t[t_s]
        rs = moon_rust_by_t[t_s]
        h_mn = mv["pos_km"]
        n_mn = vec_sub(rs["bodies"]["moon"], rs["bodies"]["earth"])
        comparisons.append(compare_vectors("Moon@Earth", mv["epoch_label"], t_s, h_mn, n_mn))

    expected_total = 3 * len(helio_expected) + len(moon_expected)
    if len(comparisons) != expected_total:
        raise ValueError(f"Expected {expected_total} comparisons, produced {len(comparisons)}")
    return comparisons


def build_report(
    *,
    retrieved_utc: str,
    command_str: str,
    python_version: str,
    rustc_version: str,
    cargo_version: str,
    orbit_bin: Path,
    data_hashes: dict[str, str],
    provenance_queries: list[dict[str, Any]],
    earth_el: dict[str, float],
    mars_el: dict[str, float],
    moon_el: dict[str, float],
    comparisons: list[dict[str, Any]],
) -> dict[str, Any]:
    max_rel_pos = max(c["relative_position_error_pct"] for c in comparisons)
    max_rel_dist = max(c["relative_distance_error_pct"] for c in comparisons)
    flagged = [c for c in comparisons if c["flag_gt_5pct"]]
    data_hashes["comparisons_sha256"] = sha256_bytes(json.dumps(comparisons, sort_keys=True).encode("utf-8"))
    return {
        "schema_version": "1.1",
        "retrieved_utc": retrieved_utc,
        "osculating_elements_epoch": EPOCH_TDB_LABEL,
        "epoch_iso": EPOCH_ISO,
        "epoch_jd": EPOCH_JD,
        "reference_frame": REFERENCE_FRAME,
        "reference_plane": REFERENCE_PLANE,
        "speed_of_light_km_s": C_KM_PER_S,
        "threshold_pct": FLAG_THRESHOLD_PCT,
        "environment": {
            "command": command_str,
            "python_version": python_version,
            "rustc_version": rustc_version,
            "cargo_version": cargo_version,
            "orbit_binary": str(orbit_bin.relative_to(REPO_ROOT)),
        },
        "data_hashes": data_hashes,
        "summary": {
            "total_samples": len(comparisons),
            "flagged_gt_5pct_count": len(flagged),
            "all_within_5pct": len(flagged) == 0,
            "max_relative_position_error_pct": round(max_rel_pos, 5),
            "max_relative_distance_error_pct": round(max_rel_dist, 5),
            "notes": (
                "Two-body Keplerian propagation from NASA JPL Horizons osculating elements "
                "at epoch 2026-Jan-01 00:00 TDB (reference plane Ecliptic J2000, ICRF) compared "
                "against Horizons vectors using each element set's Keplerian GM. "
                "The Earth-Mars baseline is derived from the two heliocentric vectors. "
                "Kernel identifiers are recorded in the query headers."
            ),
        },
        "osculating_elements_2026_jan_01_tdb": {
            "epoch": EPOCH_TDB_LABEL,
            "reference_frame": REFERENCE_FRAME,
            "reference_plane": REFERENCE_PLANE,
            "earth_at_sun": earth_el,
            "mars_at_sun": mars_el,
            "moon_at_earth": moon_el,
        },
        "provenance": provenance_queries,
        "comparisons": comparisons,
    }


def main() -> int:
    orbit_bin = find_orbit_binary()
    retrieved_utc = datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ")
    provenance_queries: list[dict[str, Any]] = []
    data_hashes: dict[str, str] = {}

    rustc_version = run_version_cmd(["rustc", "--version"])
    cargo_version = run_version_cmd(["cargo", "--version"])
    python_version = f"{platform.python_implementation()} {platform.python_version()}"
    command_str = f"{python_command(REPO_ROOT)} lab/validate_horizons.py"

    print("Fetching osculating elements & DE441 vectors from NASA JPL Horizons API...")
    earth_el = fetch_elements(
        provenance_queries, data_hashes, command="399", center="500@10", name="Earth@Sun", key="earth_elements"
    )
    mars_el = fetch_elements(
        provenance_queries, data_hashes, command="499", center="500@10", name="Mars@Sun", key="mars_elements"
    )
    moon_el = fetch_elements(
        provenance_queries, data_hashes, command="301", center="500@399", name="Moon@Earth", key="moon_elements"
    )

    earth_vecs = fetch_vectors(
        provenance_queries,
        data_hashes,
        command="399",
        center="500@10",
        start=HELIO_START,
        stop=HELIO_STOP,
        step=f"{HELIO_STEP_DAYS}d",
        name="Earth@Sun",
        key="earth_vectors",
    )
    mars_vecs = fetch_vectors(
        provenance_queries,
        data_hashes,
        command="499",
        center="500@10",
        start=HELIO_START,
        stop=HELIO_STOP,
        step=f"{HELIO_STEP_DAYS}d",
        name="Mars@Sun",
        key="mars_vectors",
    )
    moon_vecs = fetch_vectors(
        provenance_queries,
        data_hashes,
        command="301",
        center="500@399",
        start=LUNAR_START,
        stop=LUNAR_STOP,
        step=f"{LUNAR_STEP_DAYS}d",
        name="Moon@Earth",
        key="moon_vectors",
    )

    validation_scenario = build_validation_scenario(earth_el, mars_el, moon_el)
    data_hashes["orbit_binary_sha256"] = sha256_bytes(orbit_bin.read_bytes())
    data_hashes["validation_scenario_sha256"] = sha256_bytes(
        json.dumps(validation_scenario, sort_keys=True).encode("utf-8")
    )

    comparisons = collect_comparisons(orbit_bin, validation_scenario, earth_vecs, mars_vecs, moon_vecs, data_hashes)
    report = build_report(
        retrieved_utc=retrieved_utc,
        command_str=command_str,
        python_version=python_version,
        rustc_version=rustc_version,
        cargo_version=cargo_version,
        orbit_bin=orbit_bin,
        data_hashes=data_hashes,
        provenance_queries=provenance_queries,
        earth_el=earth_el,
        mars_el=mars_el,
        moon_el=moon_el,
        comparisons=comparisons,
    )

    RESULTS_PATH.parent.mkdir(parents=True, exist_ok=True)
    RESULTS_PATH.write_text(json.dumps(report, indent=2) + "\n")
    print(f"Wrote {RESULTS_PATH}")
    print(
        f"Summary: {len(comparisons)} samples, max pos err={report['summary']['max_relative_position_error_pct']:.4f}%, "
        f"max dist err={report['summary']['max_relative_distance_error_pct']:.4f}%, "
        f"flagged >5%={report['summary']['flagged_gt_5pct_count']}"
    )
    return 1 if report["summary"]["flagged_gt_5pct_count"] > 0 else 0


if __name__ == "__main__":
    sys.exit(main())
