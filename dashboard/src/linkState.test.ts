import assert from "node:assert/strict";
import test from "node:test";
import { fmtSec } from "./state";
import { computeFrameStats, evaluateLinkStatus, hopProgress, partitionLinkDowntime } from "./linkState";
import type { HopTrace, PolicyRunResult, SimulationOutput } from "./types";

test("a scheduled outage replaces a contact at the exact boundary", () => {
  const link = { id: "relay", from: "a", to: "b" };
  const sim = {
    scenario: { links: [link] },
    contacts: [{ link_id: link.id, start_us: 0, end_us: 20 }],
    down_intervals: [{ link_id: link.id, start_us: 20, end_us: 30, reason: "outage:test" }],
    duration_us: 40,
  } as SimulationOutput;
  assert.equal(evaluateLinkStatus(sim, 19).get(link.id)?.state, "up");
  assert.equal(evaluateLinkStatus(sim, 20).get(link.id)?.state, "outage");
  assert.equal(evaluateLinkStatus(sim, 30).get(link.id)?.down, undefined);
  assert.equal(evaluateLinkStatus({ ...sim, duration_us: 20 }, 20).get(link.id)?.state, "up");
});

test("an instantaneous handoff does not count a bundle on two links", () => {
  const arriving = { tx_start_us: 0, arrival_us: 10 } as HopTrace;
  const departing = { tx_start_us: 10, arrival_us: 20 } as HopTrace;
  assert.equal(hopProgress(arriving, 5), 0.5);
  assert.equal(hopProgress(arriving, 10), null);
  assert.equal(hopProgress(departing, 10), 0);
  assert.equal(hopProgress(departing, 20), null);
});

test("short nonzero hops retain microsecond resolution", () => {
  assert.equal(fmtSec(.000016), "16 µs");
  assert.equal(fmtSec(.001), "1.0 ms");
});

test("computeFrameStats reports active links, down links, and in-flight hops without 3D rendering", () => {
  const sim = {
    scenario: {
      links: [
        { id: "l1", from: "a", to: "b" },
        { id: "l2", from: "b", to: "c" },
      ],
    },
    contacts: [{ link_id: "l1", start_us: 0, end_us: 100 }],
    down_intervals: [{ link_id: "l2", start_us: 0, end_us: 100, reason: "occluded:sun" }],
    duration_us: 100,
  } as SimulationOutput;
  const policy = {
    requests: [
      {
        hops: [
          { tx_start_us: 10, arrival_us: 50 },
          { tx_start_us: 50, arrival_us: 90 },
        ],
      },
    ],
  } as PolicyRunResult;
  assert.deepEqual(computeFrameStats(sim, policy, 25), {
    activeLinks: 1,
    downLinks: 1,
    inFlight: 1,
  });
  assert.deepEqual(computeFrameStats(sim, policy, 5), {
    activeLinks: 1,
    downLinks: 1,
    inFlight: 0,
  });
});

test("partitionLinkDowntime uses union for total downtime and separates outage-only vs overlapping outage", () => {
  const result = partitionLinkDowntime(
    [
      { link_id: "l1", from: "a", to: "b", start_us: 0, end_us: 50, reason: "horizon:earth" },
      { link_id: "l1", from: "a", to: "b", start_us: 30, end_us: 80, reason: "outage:shadow" },
      { link_id: "l1", from: "b", to: "a", start_us: 0, end_us: 100, reason: "outage:other_dir" },
    ],
    "l1",
    "a"
  );
  // Union of [0, 50) and [30, 80) is [0, 80) = 80 us (not 50 + 50 = 100).
  assert.equal(result.totalDownUs, 80);
  // [30, 50) is overlapping horizon + outage; [50, 80) is outage-only.
  assert.equal(result.outageOverlapUs, 20);
  assert.equal(result.outageOnlyUs, 30);
  assert.deepEqual(result.outageOverlap, [{ start_us: 30, end_us: 50 }]);
  assert.deepEqual(result.outageOnly, [{ start_us: 50, end_us: 80 }]);
});
