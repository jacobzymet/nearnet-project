import assert from "node:assert/strict";
import test from "node:test";
import { userFacingError } from "./errors";
import {
  isRecord,
  isPolicyRunResult,
  isTrajectorySeries,
  parseScenario,
  parseScenarioJson,
  parseScenarioList,
  parseVerificationReport,
  requireNumber,
  requireRecord,
} from "./validation";

const validScenario = {
  name: "Unit Test",
  description: "Scenario parsing test",
  epoch_iso: "2026-01-01T00:00:00Z",
  seed: 1,
  duration_s: 3600,
  contact_step_s: 60,
  trajectory_samples: 180,
  bodies: [],
  stations: [],
  links: [],
  populations: [],
  outages: [],
  edits: [],
};

test("validation record helpers reject bad shapes with descriptive messages", () => {
  assert.equal(isRecord({}), true);
  assert.equal(isRecord([]), false);
  assert.equal(isRecord(null), false);
  assert.throws(() => requireRecord([], "Payload"), /Payload must be a JSON object/);
  assert.throws(
    () => requireNumber({ value: Number.NaN }, "value", "Payload"),
    /Payload\.value must be a finite number/
  );
  assert.equal(requireNumber({ value: 2.5 }, "value", "Payload"), 2.5);
});

test("parseScenario validates structure and defaults missing edits/outages", () => {
  const parsed = parseScenario(validScenario);
  assert.equal(parsed.name, "Unit Test");
  assert.deepEqual(parsed.edits, []);
  assert.deepEqual(parsed.outages, []);

  const withoutOptionalArrays: Record<string, unknown> = { ...validScenario };
  delete withoutOptionalArrays.edits;
  delete withoutOptionalArrays.outages;
  const normalized = parseScenario(withoutOptionalArrays);
  assert.deepEqual(normalized.edits, []);
  assert.deepEqual(normalized.outages, []);

  assert.throws(() => parseScenario([]), /Scenario must be a JSON object/);
  assert.throws(
    () => parseScenario({ ...validScenario, duration_s: "long" }),
    /missing required fields or has invalid types/
  );
  assert.throws(
    () => parseScenario({ ...validScenario, bodies: [{ id: "earth" }] }),
    /missing required fields or has invalid types/
  );
});

test("body and station IDs cannot collide in an imported scenario or edit", () => {
  const body = { id: "earth", name: "Earth", radius_km: 6371 };
  const station = { id: "earth", name: "Ground", kind: "surface", body: "earth", lat_deg: 0, lon_deg: 0 };
  const base = { ...validScenario, bodies: [body] };
  assert.throws(() => parseScenario({ ...base, stations: [station] }), /already used by a body/);
  const edit = { id: "add", op: "add_station", station };
  assert.throws(() => parseScenario({ ...base, edits: [edit] }), /already used by a body/);
});

test("parseScenarioList and parseVerificationReport validate API boundaries", () => {
  const list = parseScenarioList({
    scenarios: [
      {
        file: "orbit_test.json",
        name: "Test",
        description: "desc",
        duration_s: 10,
        bodies: 2,
        stations: 3,
        links: 4,
      },
    ],
  });
  assert.equal(list.length, 1);
  assert.equal(list[0]?.file, "orbit_test.json");
  assert.throws(() => parseScenarioList({ scenarios: "nope" }), /must be an array/);

  const report = parseVerificationReport({
    passed: true,
    exhaustive_graphs_tested: 1,
    exhaustive_queries_tested: 2,
    analytic_checks_passed: 3,
    checks: [{ name: "check", passed: true, detail: "ok" }],
  });
  assert.equal(report.checks.length, 1);
  assert.throws(
    () =>
      parseVerificationReport({
        passed: "yes",
        exhaustive_graphs_tested: 1,
        exhaustive_queries_tested: 2,
        analytic_checks_passed: 3,
        checks: [],
      }),
    /missing required fields or invalid types|missing required fields/
  );
});

test("userFacingError extracts readable messages", () => {
  assert.equal(userFacingError(new Error("  boom  "), "fallback"), "boom");
  assert.equal(userFacingError("plain", "fallback"), "plain");
  assert.equal(userFacingError(null, "fallback"), "fallback");
  assert.equal(userFacingError(new Error("   "), "fallback"), "fallback");
});

test("trajectory coordinates must be finite triples even in later samples", () => {
  const body = {
    id: "earth", name: "Earth", color: "blue", entity_type: "body",
    parent: null, role: null, radius_km: 6371,
  };
  const point = [1, 2, 3];
  assert.ok(isTrajectorySeries({ ...body, positions: [point] }));
  for (const invalid of [[1, 2], [1, 2, 3, 4], [1, Infinity, 3], [1, "2", 3]]) {
    assert.equal(isTrajectorySeries({ ...body, positions: [point, invalid] }), false);
  }
});

test("a policy name alone does not validate a nested simulation", () => {
  assert.equal(isPolicyRunResult({ policy: "direct", summary: {}, requests: [], events: [], queue_samples: [] }), false);
});

test("parseScenario and parseScenarioJson reject unsafe integer seeds that lose precision", () => {
  const maxSafe = parseScenario({ ...validScenario, seed: Number.MAX_SAFE_INTEGER });
  assert.equal(maxSafe.seed, Number.MAX_SAFE_INTEGER);

  const unsafeJson = JSON.stringify(validScenario).replace('"seed":1', '"seed":9007199254740993');
  assert.throws(
    () => parseScenarioJson(unsafeJson),
    /safe integer/i
  );
  assert.throws(
    () => parseScenario({ ...validScenario, seed: 9007199254740992 }),
    /safe integer/i
  );
  assert.throws(
    () => parseScenario({ ...validScenario, seed: -1 }),
    /safe integer/i
  );
  assert.throws(
    () => parseScenario({ ...validScenario, seed: 1.5 }),
    /safe integer/i
  );
});

test("parseScenario normalizes Rust top-level and nested defaults for minimal scenarios", () => {
  // Minimal scenario accepted by `orbit simulate` CLI.
  const minimal = parseScenario({
    name: "Minimal",
    duration_s: 10,
    bodies: [{ id: "earth", name: "Earth", radius_km: 6371 }],
    stations: [
      { id: "gs", name: "Ground", kind: "surface", body: "earth", lat_deg: 0, lon_deg: 0 },
      { id: "gs2", name: "Ground 2", kind: "surface", body: "earth", lat_deg: 10, lon_deg: 10 },
    ],
    links: [{ id: "l1", from: "gs", to: "gs2", bps: 1000 }],
    populations: [
      {
        id: "p1",
        name: "Pop 1",
        source_station: "gs",
        destination_station: "gs2",
        request_count: 1,
        req_bytes: 100,
        resp_bytes: 200,
      },
    ],
    outages: [{ id: "o1", link_id: "l1", start_s: 1, end_s: 2 }],
    edits: [
      {
        id: "e1",
        op: "inject_outage",
        outage: { id: "o2", link_id: "l1", start_s: 3, end_s: 4 },
      },
    ],
  });
  assert.equal(minimal.description, "");
  assert.equal(minimal.epoch_iso, "2026-01-01T00:00:00Z");
  assert.equal(minimal.seed, 1);
  assert.equal(minimal.contact_step_s, 60);
  assert.equal(minimal.trajectory_samples, 180);
  assert.equal(minimal.bodies[0]?.color, "#4da6ff");
  assert.equal(minimal.bodies[0]?.parent, null);
  assert.equal(minimal.bodies[0]?.orbit, null);
  assert.equal(minimal.stations[0]?.role, "relay");
  assert.equal(minimal.stations[0]?.cache_bytes, 64 * 1024 * 1024);
  if (minimal.stations[0]?.kind === "surface") {
    assert.equal(minimal.stations[0].alt_km, 0);
  }
  assert.equal(minimal.links[0]?.bidirectional, true);
  assert.equal(minimal.links[0]?.min_elevation_deg, 5);
  assert.equal(minimal.populations[0]?.ttl_s, 14400);
  assert.equal(minimal.populations[0]?.deadline_s, 86400);
  assert.equal(minimal.populations[0]?.start_offset_s, 0);
  assert.equal(minimal.outages[0]?.reason, "injected_outage");
  assert.equal(minimal.edits[0]?.recorded_at_iso, "");
});
