"""Hashing, statistics, task stream reconstruction, and exact knapsack oracle."""

from __future__ import annotations

import hashlib
import math
from typing import Any

import numpy as np

from _shared import require
from _shared import sha256_file as sha256_file

from .constants import CASE_ORDER, GROUP_ORDER, MASK64, T_CRIT_95


def mix64(n: int) -> int:
    n &= MASK64
    n = ((n ^ (n >> 30)) * 0xBF58476D1CE4E5B9) & MASK64
    n = ((n ^ (n >> 27)) * 0x94D049BB133111EB) & MASK64
    return (n ^ (n >> 31)) & MASK64


def obj_size(obj_id: int) -> int:
    return 65536 << (obj_id % 4)


def emp_quantile_inf(sorted_arr: np.ndarray, q: float) -> float | None:
    """Empirical inverse CDF F^{-1}(q) on a sorted array that may contain +inf."""
    n = len(sorted_arr)
    if n == 0:
        return None
    idx = min(max(int(math.ceil(q * n)) - 1, 0), n - 1)
    val = float(sorted_arr[idx])
    return None if math.isinf(val) else val


def _betacf(a: float, b: float, x: float) -> float:
    """Evaluate continued fraction for regularized incomplete beta I_x(a, b) via Lentz's method."""
    max_iter = 200
    eps = 3.0e-13
    fpmin = 1.0e-300
    qab = a + b
    qap = a + 1.0
    qam = a - 1.0
    c = 1.0
    d = 1.0 - qab * x / qap
    if abs(d) < fpmin:
        d = fpmin
    d = 1.0 / d
    h = d
    for m in range(1, max_iter + 1):
        m2 = 2 * m
        aa = m * (b - m) * x / ((qam + m2) * (a + m2))
        d = 1.0 + aa * d
        if abs(d) < fpmin:
            d = fpmin
        c = 1.0 + aa / c
        if abs(c) < fpmin:
            c = fpmin
        d = 1.0 / d
        h *= d * c
        aa = -(a + m) * (qab + m) * x / ((a + m2) * (qap + m2))
        d = 1.0 + aa * d
        if abs(d) < fpmin:
            d = fpmin
        c = 1.0 + aa / c
        if abs(c) < fpmin:
            c = fpmin
        d = 1.0 / d
        delta = d * c
        h *= delta
        if abs(delta - 1.0) < eps:
            return h
    raise ArithmeticError("incomplete beta continued fraction did not converge")


def _reg_inc_beta(a: float, b: float, x: float) -> float:
    if x <= 0.0:
        return 0.0
    if x >= 1.0:
        return 1.0
    bt = math.exp(math.lgamma(a + b) - math.lgamma(a) - math.lgamma(b) + a * math.log(x) + b * math.log(1.0 - x))
    if x < (a + 1.0) / (a + b + 2.0):
        return bt * _betacf(a, b, x) / a
    return 1.0 - bt * _betacf(b, a, 1.0 - x) / b


def student_t_crit_95(df: int) -> float:
    """Compute the two-sided 95% Student-t critical value t_{0.975, df} for any integer df >= 1."""
    if df < 1:
        raise ValueError(f"Student-t critical value requires df >= 1, got {df}")
    if df in T_CRIT_95:
        return T_CRIT_95[df]
    # Two-sided tail probability is I_{df / (df + t^2)}(df / 2, 1 / 2) = 0.05.
    lo, hi = 1.9, 13.0
    while _reg_inc_beta(df / 2.0, 0.5, df / (df + hi * hi)) > 0.05:
        hi *= 2.0
    for _ in range(100):
        mid = 0.5 * (lo + hi)
        tail = _reg_inc_beta(df / 2.0, 0.5, df / (df + mid * mid))
        if tail > 0.05:
            lo = mid
        else:
            hi = mid
    return 0.5 * (lo + hi)


def paired_t_ci(diffs: list[float] | np.ndarray) -> dict[str, float]:
    arr = np.asarray(diffs, dtype=np.float64)
    n = len(arr)
    mean = float(np.mean(arr))
    if n < 2:
        return {"n": n, "mean": mean, "sd": 0.0, "half_width": 0.0, "lo": mean, "hi": mean}
    sd = float(np.std(arr, ddof=1))
    tcrit = student_t_crit_95(n - 1)
    hw = tcrit * sd / math.sqrt(n)
    return {"n": n, "mean": mean, "sd": sd, "half_width": hw, "lo": mean - hw, "hi": mean + hw}


def generate_tasks(
    cfg: dict[str, Any], ranks: list[int], case_name: str, seed: int, region_idx: int
) -> list[tuple[int, int]]:
    """Exact reproduction of src/study/sim.rs task generation."""
    c = dict(cfg)
    c.update(cfg["cases"][case_name])
    tasks_n = int(c["tasks"])
    users = int(c["users"])
    shift = bool(c.get("shift", False))
    uniform = bool(c.get("uniform", False))
    external = bool(c.get("external", False))
    ranks_sum = sum(ranks)
    last: list[int | None] = [None] * users
    out: list[tuple[int, int]] = []
    for i in range(tasks_n):
        base = seed * 100000000 + region_idx * 1000000 + i * 10
        m = mix64(base + 1) % 100
        if m <= 54:
            kind = 0
        elif m <= 64:
            kind = 1
        elif m <= 74:
            kind = 2
        elif m <= 84:
            kind = 3
        elif m <= 94:
            kind = 4
        else:
            kind = 5
        user = mix64(base + 2) % users
        r3 = mix64(base + 3)
        if external:
            u = r3 % ranks_sum
            v = 0
            oid = 0
            for idx, x in enumerate(ranks):
                v += x
                if u < v:
                    oid = idx
                    break
        elif uniform:
            oid = r3 % 64
        else:
            oid = int(64.0 * ((r3 / float(MASK64)) ** 4)) % 64
        if not external and not uniform:
            if shift and i >= tasks_n // 2:
                oid = (oid + 32) % 64
            previous = last[user]
            if previous is not None and mix64(base + 4) % 4 == 0:
                oid = (previous + 1) % 64
        if kind <= 1:
            last[user] = oid
        out.append((kind, oid))
    return out


def knapsack_dp(weights: list[int], values: list[int], cap: int) -> int:
    dp = np.zeros(cap + 1, dtype=np.int64)
    for w, v in zip(weights, values, strict=False):
        if w <= cap and v > 0:
            dp[w:] = np.maximum(dp[w:], dp[:-w] + v)
    return int(dp[cap])


def knapsack_exhaustive(weights: list[int], values: list[int], cap: int) -> int:
    m = len(weights)
    w = np.asarray(weights, dtype=np.int64)
    v = np.asarray(values, dtype=np.int64)
    masks = np.arange(1 << m, dtype=np.uint32)[:, None]
    bits = (masks >> np.arange(m, dtype=np.uint32)) & 1
    tot_w = bits @ w
    tot_v = bits @ v
    return int(tot_v[tot_w <= cap].max())


def verify_task_stream(tasks: list[tuple[int, int]], recorded: str, key: tuple[str, int, str]) -> None:
    """Match Rust's ordered byte pairs (class index, catalog ID), before grouping."""
    encoded = bytes(value for pair in tasks for value in pair)
    require(hashlib.sha256(encoded).hexdigest() == recorded, f"Ordered task stream mismatch for {key}")


def compute_oracle(
    cfg: dict[str, Any], ranks: list[int], observed: dict[tuple[str, int, str], tuple[str, dict[str, int]]]
) -> dict[str, Any]:
    """Compute exact 0-1 knapsack storage oracle bounds and verify vs exhaustive on M=16."""
    w_raw = [obj_size(i) // 1024 for i in range(64)]  # Pure object size in KiB
    w_idx = [(obj_size(i) + 1024) // 1024 for i in range(64)]  # With 1 KiB index overhead
    regions = cfg["regions"]
    seeds = cfg["seeds"]

    verified_subproblems = 0
    mismatches = 0
    stream_checks = 0
    by_case: dict[str, Any] = {}

    for case in CASE_ORDER:
        c = dict(cfg)
        c.update(cfg["cases"][case])
        cap_kib = int(c["cache_bytes"]) // 1024
        small_cap = min(cap_kib, 1024)  # Binds tightly on 16-object verification slice

        raw_pub_fracs: list[float] = []
        raw_tot_fracs: list[float] = []
        idx_pub_fracs: list[float] = []
        idx_tot_fracs: list[float] = []
        two_phase_pub_fracs: list[float] = []
        two_phase_tot_fracs: list[float] = []
        auth_ceiling_fracs: list[float] = []
        small_dp_vals: list[int] = []

        for seed in seeds:
            for ridx, reg in enumerate(regions):
                ts = generate_tasks(cfg, ranks, case, seed, ridx)
                counts = {nm: 0 for nm in GROUP_ORDER}
                pub_counts = np.zeros(64, dtype=np.int64)
                pub_h1 = np.zeros(64, dtype=np.int64)
                pub_h2 = np.zeros(64, dtype=np.int64)
                half = len(ts) // 2
                for t_idx, (kind, oid) in enumerate(ts):
                    counts[GROUP_ORDER[kind]] += 1
                    if kind <= 1:
                        pub_counts[oid] += 1
                        if t_idx < half:
                            pub_h1[oid] += 1
                        else:
                            pub_h2[oid] += 1

                key = (case, seed, reg)
                require(key in observed, f"Missing task stream for {key}")
                digest, actual_counts = observed[key]
                verify_task_stream(ts, digest, key)
                require(counts == actual_counts, f"Task counts differ for {key}")
                stream_checks += 1

                n_tot = len(ts)
                n_pub = int(pub_counts.sum())
                n_srv = counts["service"]

                # Small M=16 verification against brute-force 2^16 = 65,536 exhaustive search.
                dp16 = knapsack_dp(w_idx[:16], pub_counts[:16].tolist(), small_cap)
                ex16 = knapsack_exhaustive(w_idx[:16], pub_counts[:16].tolist(), small_cap)
                verified_subproblems += 1
                if dp16 != ex16:
                    mismatches += 1
                small_dp_vals.append(dp16)

                # Full 64-object static hindsight upper bounds.
                best_raw = knapsack_dp(w_raw, pub_counts.tolist(), cap_kib)
                best_idx = knapsack_dp(w_idx, pub_counts.tolist(), cap_kib)
                best_2p = knapsack_dp(w_raw, pub_h1.tolist(), cap_kib) + knapsack_dp(w_raw, pub_h2.tolist(), cap_kib)

                raw_pub_fracs.append(best_raw / n_pub)
                raw_tot_fracs.append((best_raw + n_srv) / n_tot)
                idx_pub_fracs.append(best_idx / n_pub)
                idx_tot_fracs.append((best_idx + n_srv) / n_tot)
                two_phase_pub_fracs.append(best_2p / n_pub)
                two_phase_tot_fracs.append((best_2p + n_srv) / n_tot)
                auth_ceiling_fracs.append((n_pub + n_srv) / n_tot)

        by_case[case] = {
            "cache_kib": cap_kib,
            "small_m": 16,
            "small_cap_kib": small_cap,
            "small_subsets_checked": 1 << 16,
            "small_mean_hits": float(np.mean(small_dp_vals)),
            "static_raw_public_frac": float(np.mean(raw_pub_fracs)),
            "static_raw_total_1s_frac": float(np.mean(raw_tot_fracs)),
            "static_indexed_public_frac": float(np.mean(idx_pub_fracs)),
            "static_indexed_total_1s_frac": float(np.mean(idx_tot_fracs)),
            "two_phase_raw_public_frac": float(np.mean(two_phase_pub_fracs)),
            "two_phase_raw_total_1s_frac": float(np.mean(two_phase_tot_fracs)),
            "auth_ceiling_total_1s_frac": float(np.mean(auth_ceiling_fracs)),
        }

    require(mismatches == 0, f"Oracle DP vs exhaustive mismatches: {mismatches}")
    return {
        "small_m": 16,
        "subsets_per_instance": 1 << 16,
        "verified_subproblems": verified_subproblems,
        "mismatches": mismatches,
        "stream_checks": stream_checks,
        "catalog_raw_kib": int(sum(w_raw)),
        "catalog_indexed_kib": int(sum(w_idx)),
        "by_case": by_case,
    }


def make_cdf_grid() -> np.ndarray:
    """Log-spaced CDF evaluation grid covering [0.02, 86400] s with exact landmarks."""
    log_pts = np.geomspace(0.02, 86400.0, 180)
    landmarks = np.array(
        [
            0.024,
            0.025,
            0.026,
            0.1,
            1.0,
            10.0,
            30.0,
            60.0,
            300.0,
            600.0,
            1092.0,
            1800.0,
            2160.0,
            2880.0,
            3600.0,
            7200.0,
            14400.0,
            28800.0,
            43200.0,
            86400.0,
        ]
    )
    return np.unique(np.concatenate([log_pts, landmarks]))
