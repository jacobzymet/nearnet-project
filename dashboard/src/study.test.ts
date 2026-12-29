import assert from "node:assert/strict";
import test from "node:test";
import {
  caseLabelFor,
  deadlineRate,
  formatStudyInfo,
  parseDeadlineKey,
  parseStudyRows,
  parseTrunkPayload,
  policyLabelFor,
  trunkCaseLabelFor,
} from "./study";

const validStudyEntry: Record<string, unknown> = {
  case: "nominal",
  mode: "near",
  n_tasks: "12000",
  bytes_mean: "10.5",
  wasted_background_bytes_mean: "0",
  storage_peak_max: "1.5",
  energy_j_mean: "100",
  c1: "0.5",
  c60: "0.75",
  c3600: "0.9",
  c86400: "1",
};

test("parseStudyRows parses CSV string numbers and validates finite values", () => {
  const rows = parseStudyRows([validStudyEntry]);
  assert.equal(rows.length, 1);
  const row = rows[0];
  if (!row) throw new Error("Missing parsed study row");
  assert.equal(row.case, "nominal");
  assert.equal(row.n_tasks, 12000);
  assert.equal(row.c1, 0.5);
  assert.equal(deadlineRate(row, "c60"), 0.75);
  assert.equal(parseDeadlineKey("c86400"), "c86400");
  assert.equal(parseDeadlineKey("bogus"), "c1");
  assert.equal(
    formatStudyInfo(row),
    "12,000 tasks per policy (600 tasks per cell pooled across 10 seeds and 2 regional cells). Traffic and energy are per-cell means. Storage shows the highest use in any cell."
  );

  assert.throws(() => parseStudyRows("not-a-list"), /not a row list/);
  assert.throws(
    () => parseStudyRows([{ ...validStudyEntry, c1: "NaN" }]),
    /c1 must be a finite number/
  );
  assert.throws(
    () => parseStudyRows([{ ...validStudyEntry, n_tasks: "" }]),
    /n_tasks must be a finite number/
  );
  assert.throws(() => parseStudyRows([{ ...validStudyEntry, case: 7 }]), /case must be a string/);
});

test("study rows preserve unique policies, task counts and cumulative rates", () => {
  assert.throws(() => parseStudyRows([validStudyEntry, validStudyEntry]), /duplicates/);
  assert.throws(() => parseStudyRows([{ ...validStudyEntry, n_tasks: 0.5 }]), /positive integer/);
  for (const change of [{ c1: -0.1 }, { c60: 0.4 }, { c86400: 1.01 }]) {
    assert.throws(() => parseStudyRows([{ ...validStudyEntry, ...change }]), /deadline rates/);
  }
});

test("label helpers fall back to raw identifiers", () => {
  assert.equal(caseLabelFor("short"), "Short TTL (10 m)");
  assert.equal(caseLabelFor("custom"), "custom");
  assert.equal(policyLabelFor("near"), "Nearnet");
  assert.equal(policyLabelFor("other"), "other");
  assert.equal(trunkCaseLabelFor("scale_2b_balanced"), "Balanced (2B)");
  assert.equal(trunkCaseLabelFor("other"), "other");
});

test("parseTrunkPayload validates rows and regions", () => {
  const payload = parseTrunkPayload({
    seeds: [1, 2],
    config: { seeds: [1, 2, 3] },
    summary: { total_runs: 10, max_represented_users: 2_000_000_000 },
    overlap_summary: { overall_mae_comp_pp: 0.5, pairs_evaluated: 4 },
    execution: { rss_bytes: 1024 },
    shared_vs_independent: [
      {
        case: "scale_2b_balanced",
        policy: "near",
        shared_completion_pct: 80,
        independent_completion_pct: 81,
        delta_completion_pp: -1,
        shared_jain: 0.95,
        weighted_1s_pct: 50,
        regions: [{ name: "Mars", shared_1s_pct: 50 }],
      },
    ],
  });
  assert.deepEqual(payload.seeds, [1, 2]);
  assert.equal(payload.config?.seeds?.length, 3);
  assert.equal(payload.summary?.total_runs, 10);
  assert.equal(payload.overlap_summary?.pairs_evaluated, 4);
  assert.equal(payload.execution?.rss_bytes, 1024);
  const row = payload.shared_vs_independent?.[0];
  if (!row) throw new Error("Missing parsed trunk row");
  assert.equal(row.weighted_1s_pct, 50);
  assert.equal(row.regions[0]?.name, "Mars");

  assert.throws(() => parseTrunkPayload([]), /must be an object/);
  assert.throws(
    () => parseTrunkPayload({ seeds: "bad" }),
    /Trunk seeds must be an array/
  );
  assert.throws(
    () =>
      parseTrunkPayload({
        shared_vs_independent: [
          {
            case: "scale_2b_balanced",
            policy: "near",
            shared_completion_pct: 80,
            independent_completion_pct: 81,
            delta_completion_pp: -1,
            shared_jain: 0.95,
            regions: [{ name: "Mars", shared_1s_pct: "not-a-number" }],
          },
        ],
      }),
    /shared_1s_pct must be a finite number/
  );
});
