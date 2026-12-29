import assert from "node:assert/strict";
import test from "node:test";
import { chronologicalEvents, selectActiveEventIndex } from "./workbenchEvents";
import type { SimEvent } from "./types";

test("playback sorts reservations by time without changing the recorded sequence", () => {
  const events = [
    { seq: 1, time_us: 50 },
    { seq: 2, time_us: 10 },
    { seq: 3, time_us: 50 },
  ] as SimEvent[];
  assert.deepEqual(chronologicalEvents(events).map(event => event.seq), [2, 1, 3]);
  assert.deepEqual(events.map(event => event.seq), [1, 2, 3]);
});

test("selectActiveEventIndex preserves clicked sequence number among simultaneous events", () => {
  const events = [
    { seq: 10, time_us: 1_070_000_000, kind: "request_created" },
    { seq: 11, time_us: 1_070_000_000, kind: "request_dropped" },
    { seq: 12, time_us: 2_000_000_000, kind: "request_created" },
  ] as SimEvent[];
  assert.equal(selectActiveEventIndex(events, 1_070_000_000, 10), 0);
  assert.equal(selectActiveEventIndex(events, 1_070_000_000, 11), 1);
  assert.equal(selectActiveEventIndex(events, 1_070_000_000, null), 1);
  assert.equal(selectActiveEventIndex(events, 2_000_000_000, null), 2);
});
