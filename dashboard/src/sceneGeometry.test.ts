import { TrajectoryTrailCache } from "./trails";
import assert from "node:assert/strict";
import test from "node:test";
import {
  clearance,
  computeVisualPositions,
  createCameraBasis,
  interpolatePosition,
  placeLabelsWithoutOverlap,
  projectScenePoint,
  type LabelCandidate,
} from "./sceneGeometry";
import type { SimulationOutput, TrajectorySeries } from "./types";

function series(
  id: string,
  parent: string | null,
  positions: [number, number, number][],
  entityType: "body" | "station" = "body"
): TrajectorySeries {
  return {
    id,
    name: id,
    entity_type: entityType,
    parent,
    color: "#ffffff",
    radius_km: 1000,
    role: null,
    positions,
  };
}

function simulation(trajectories: TrajectorySeries[], sampleTimes: number[]): SimulationOutput {
  return {
    scenario: {
      name: "test",
      description: "test",
      epoch_iso: "2026-01-01T00:00:00Z",
      seed: 1,
      duration_s: 10,
      contact_step_s: 1,
      trajectory_samples: sampleTimes.length,
      bodies: [],
      stations: [],
      links: [],
      populations: [],
      outages: [],
      edits: [],
    },
    duration_us: 10_000_000,
    sample_times_us: sampleTimes,
    trajectories,
    contacts: [],
    down_intervals: [],
    policies: [],
  };
}

test("interpolatePosition handles endpoints and midpoint interpolation", () => {
  const path = series("body", null, [
    [0, 0, 0],
    [10, 20, 30],
  ]);
  assert.deepEqual(interpolatePosition(path, [], 5), [0, 0, 0]);
  assert.deepEqual(interpolatePosition(path, [0, 10], -1), [0, 0, 0]);
  assert.deepEqual(interpolatePosition(path, [0, 10], 11), [10, 20, 30]);
  assert.deepEqual(interpolatePosition(path, [0, 10], 5), [5, 10, 15]);
});

test("computeVisualPositions preserves linear positions and compresses log scale", () => {
  const sun = series("sun", null, [
    [1_000_000, 0, 0],
    [1_000_000, 0, 0],
  ]);
  const earth = series("earth", "sun", [
    [2_000_000, 0, 0],
    [2_000_000, 0, 0],
  ]);
  const sim = simulation([sun, earth], [0, 1_000_000]);
  const linear = computeVisualPositions(sim, 0, false);
  assert.deepEqual(linear.get("sun"), [1_000_000, 0, 0]);
  assert.deepEqual(linear.get("earth"), [2_000_000, 0, 0]);

  const compressed = computeVisualPositions(sim, 0, true);
  const compressedEarth = compressed.get("earth");
  const compressedSun = compressed.get("sun");
  if (!compressedEarth || !compressedSun) throw new Error("Missing compressed positions");
  assert.ok(Math.hypot(...compressedEarth) < 2_000_000);
  assert.ok(compressedEarth[0] > compressedSun[0]);
});

test("camera projection centers the focus and preserves relative depth ordering", () => {
  const camera = createCameraBasis({
    center: [0, 0, 0],
    yaw: 0,
    pitch: 0,
    maxExtent: 1000,
    scaleNorm: 1,
    width: 800,
    height: 600,
  });
  const projected = projectScenePoint([0, 0, 0], camera);
  assert.equal(projected.x, 400);
  assert.equal(projected.y, 300);
  assert.equal(projected.scale, 1);
});

test("placeLabelsWithoutOverlap avoids overlaps and falls back inside bounds", () => {
  const candidates: LabelCandidate[] = [
    {
      id: "a",
      text: "Alpha",
      x: 100,
      y: 100,
      markerRadius: 5,
      priority: 10,
      isBody: true,
      isSelected: false,
      color: "#fff",
    },
    {
      id: "b",
      text: "Beta",
      x: 103,
      y: 102,
      markerRadius: 5,
      priority: 5,
      isBody: false,
      isSelected: false,
      color: "#fff",
    },
  ];
  const placed = placeLabelsWithoutOverlap(
    candidates,
    (text) => text.length * 5,
    { minX: 0, maxX: 200, minY: 0, maxY: 200 }
  );
  assert.equal(placed.length, 2);
  const first = placed[0];
  const second = placed[1];
  if (!first || !second) throw new Error("Expected two placed labels");
  assert.ok(first.boxX >= 0 && first.boxX + first.boxW <= 200);
  assert.ok(second.boxX >= 0 && second.boxX + second.boxW <= 200);
  const overlaps =
    !(
      first.boxX + first.boxW + 4 <= second.boxX ||
      second.boxX + second.boxW + 4 <= first.boxX ||
      first.boxY + first.boxH + 4 <= second.boxY ||
      second.boxY + second.boxH + 4 <= first.boxY
    );
  assert.equal(overlaps, false);
});

test("crowded labels yield to markers and higher priority names", () => {
  const group = Array.from({ length: 16 }, (_, i) => ({
    id: String(i), text: "Long ground station name", x: 84, y: 80,
    markerRadius: 6, priority: i, isBody: false, isSelected: i === 15, color: "#fff",
  }));
  const labels = placeLabelsWithoutOverlap(group, () => 116, { minX: 0, maxX: 168, minY: 0, maxY: 160 });
  assert.equal(labels[0]?.cand.id, "15");
  assert.ok(labels.length > 1);
  for (const [i, label] of labels.entries()) {
    assert.ok(label.boxY + label.boxH <= 74 || label.boxY >= 86);
    for (const other of labels.slice(i + 1)) {
      assert.ok(other.boxY + other.boxH <= label.boxY || label.boxY + label.boxH <= other.boxY);
    }
  }
});

test("editing orbital elements refreshes the entire path", () => {
  const cache = new TrajectoryTrailCache();
  const sim = simulation([], [0, 10]);
  const orbit = { semi_major_axis_km: 100, eccentricity:.2, inclination_deg:90,
    raan_deg:0,arg_periapsis_deg:0,mean_anomaly_deg:0,mu_km3_s2:1 };
  sim.scenario.bodies.push({id:"a",name:"a",parent:"sun",color:"blue",radius_km:1,orbit});
  const path = cache.get(sim,false).get("a")!;
  assert.equal(path[0]?.[0],80);
  assert.equal(path[128]?.[0],-120);
  assert.ok(path[64]![2]>97);
  const edited = structuredClone(sim);
  edited.scenario.bodies[0]!.orbit!.semi_major_axis_km=200;
  assert.equal(cache.get(edited,false).get("a")![0]?.[0],160);
});

test("clearance uses all three dimensions and clamps to the link endpoints", () => {
  assert.equal(clearance([-1,0,5],[1,0,5],[0,0,0]),5);
  assert.equal(clearance([3,4,0],[4,4,0],[0,0,0]),5);
  assert.equal(clearance([1,0,0],[1,0,0],[1,0,0]),0);
});

test("the polar camera agrees with the top-down ecliptic schedule", () => {
  const camera = createCameraBasis({center:[0,0,0], yaw:0, pitch:Math.PI/2, maxExtent:10,
    scaleNorm:1, width:100, height:100});
  assert.ok(projectScenePoint([0,1,0],camera).y<50);
  assert.ok(projectScenePoint([1,0,0],camera).x>50);
  assert.ok(projectScenePoint([0,0,1],camera).scale>1);
});
