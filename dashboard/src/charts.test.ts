import assert from "node:assert/strict";
import test from "node:test";
import {
  POLICY_LABELS,
  buildCdfStepPoints,
  buildEmpiricalCdf,
  clampedFraction,
  logLatencyFraction,
  logLatencyX,
} from "./charts";
import type { RequestTrace } from "./types";

test("latency log scale helpers clamp and map endpoints", () => {
  assert.equal(clampedFraction(-0.5), 0);
  assert.equal(clampedFraction(1.5), 1);
  assert.equal(clampedFraction(0.25), 0.25);
  assert.ok(Math.abs(logLatencyFraction(0.001)) < 1e-12);
  assert.ok(Math.abs(logLatencyFraction(86_400) - 1) < 1e-12);
  assert.ok(logLatencyFraction(1) > logLatencyFraction(0.1));
  assert.equal(logLatencyX(0.001, 44, 100), 44);
  assert.ok(Math.abs(logLatencyX(86_400, 44, 100) - 144) < 1e-9);
});

test("buildCdfStepPoints creates stepwise points from CDF samples", () => {
  const points = buildCdfStepPoints(
    [
      { latency_s: 1, fraction: 0.25 },
      { latency_s: 10, fraction: 0.75 },
    ],
    (seconds) => seconds,
    (fraction) => 100 - fraction * 100
  );
  assert.deepEqual(points, [
    [1, 75],
    [10, 75],
    [10, 25],
  ]);
});

test("cdf step points handle an empty series", () => {
  assert.deepEqual(
    buildCdfStepPoints(
      [],
      (seconds) => seconds,
      (fraction) => fraction
    ),
    []
  );
});

test("policy labels cover all dashboard policies", () => {
  assert.equal(POLICY_LABELS["cache_cgr"], "Cache + Contact Routing");
  assert.equal(POLICY_LABELS.cgr, "Contact Routing");
  assert.equal(POLICY_LABELS.static_dtn, "Static DTN");
});

test("buildEmpiricalCdf steps at actual delivery latencies with all scheduled requests in denominator", () => {
  const requests: RequestTrace[] = [];
  // 17 delivered by 3,000 s, 5 more by 3,133.63 s, 34 dropped (total 56)
  for (let i = 0; i < 17; i++) {
    requests.push({ latency_us: (2_100 + i * 50) * 1_000_000 } as RequestTrace);
  }
  for (let i = 0; i < 5; i++) {
    requests.push({ latency_us: Math.round((3_050 + i * 20.9) * 1_000_000) } as RequestTrace);
  }
  for (let i = 0; i < 34; i++) {
    requests.push({ latency_us: null } as RequestTrace);
  }
  const cdf = buildEmpiricalCdf(requests, 56);
  const at3000 = [...cdf].reverse().find((point) => point.latency_s <= 3_000);
  if (!at3000) throw new Error("expected CDF point <= 3000s");
  assert.ok(Math.abs(at3000.fraction - 17 / 56) < 1e-12);
  const at3600 = [...cdf].reverse().find((point) => point.latency_s <= 3_600);
  if (!at3600) throw new Error("expected CDF point <= 3600s");
  assert.ok(Math.abs(at3600.fraction - 22 / 56) < 1e-12);
  assert.equal(cdf[0]?.latency_s, 0.001);
  assert.equal(cdf[0]?.fraction, 0);
  assert.equal(cdf[cdf.length - 1]?.latency_s, 86_400);
  assert.ok(Math.abs((cdf[cdf.length - 1]?.fraction ?? 0) - 22 / 56) < 1e-12);
});
