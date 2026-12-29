// The recorded regional task experiment has different boundaries and a
// different denominator from the editable orbital contact simulation.
import { $, $select, $tbody, el, setCssPosition } from "./dom";
import { logClientError } from "./errors";
import { fetchJson } from "./state";
import { isRecord } from "./validation";

export const DEADLINE_KEYS = ["c1", "c60", "c3600", "c86400"] as const;
export type DeadlineKey = (typeof DEADLINE_KEYS)[number];

export interface StudyRow {
  case: string;
  mode: string;
  n_tasks: number;
  bytes_mean: number;
  wasted_background_bytes_mean: number;
  storage_peak_max: number;
  energy_j_mean: number;
  c1: number;
  c60: number;
  c3600: number;
  c86400: number;
}

interface TrunkRegion {
  name: string;
  shared_1s_pct: number;
}

export interface TrunkRow {
  case: string;
  policy: string;
  shared_completion_pct: number;
  independent_completion_pct: number;
  delta_completion_pp: number;
  shared_jain: number;
  regions: TrunkRegion[];
  weighted_1s_pct?: number;
}

export interface TrunkPayload {
  seeds?: number[];
  config?: { seeds?: number[] };
  summary?: { total_runs?: number; max_represented_users?: number };
  overlap_summary?: { overall_mae_comp_pp?: number; pairs_evaluated?: number };
  execution?: { rss_bytes?: number };
  shared_vs_independent?: TrunkRow[];
}

const caseLabels: Record<string, string> = {
  nominal: "Nominal",
  browser: "Browser (30 s)",
  close: "Close (182 s)",
  cold: "Cold start",
  shift: "Interest shift",
  outage: "Outage (8 h)",
  relay: "Relay (16.7 h)",
  asymmetric: "Asym. + weather",
  short: "Short TTL (10 m)",
  tail: "Uniform tail",
  tight: "Tight cap",
  rare: "High loss",
  external: "External ranks",
};

const policyLabels: Record<string, string> = {
  local: "Local (ref.)",
  direct: "Direct",
  durable: "Durable",
  cache: "HTTP cache",
  predict: "Predict",
  popular: "Static pop.",
  near: "Nearnet",
  no_delta: "No delta",
  no_index: "No index",
  no_dedup: "No dedup",
  no_refresh: "No refresh",
  no_adapt: "No adapt",
};

const trunkCaseLabels: Record<string, string> = {
  scale_2b_balanced: "Balanced (2B)",
  scale_2b_asymmetric_burst: "Asymmetric burst (2B)",
  scale_2b_staggered: "Staggered peaks (2B)",
  scale_2b_mixed_policy: "Mixed policy (2B)",
  scale_2b_outage_tight: "Outage tight cap (2B)",
  scale_2b_tri_region: "Tri-region RTT (2B)",
};

export function caseLabelFor(caseName: string): string {
  return caseLabels[caseName] ?? caseName;
}

export function policyLabelFor(mode: string): string {
  return policyLabels[mode] ?? mode;
}

const trunkPolicyLabels: Record<string, string> = {
  direct: "Direct",
  near: "Nearnet",
  mixed: "Mixed (Direct + Nearnet)",
};

export function trunkPolicyLabelFor(policy: string): string {
  return trunkPolicyLabels[policy] ?? policy;
}

export function trunkCaseLabelFor(caseName: string): string {
  return trunkCaseLabels[caseName] ?? caseName;
}

export function parseDeadlineKey(value: string): DeadlineKey {
  return DEADLINE_KEYS.find((key) => key === value) ?? "c1";
}

export function deadlineRate(row: StudyRow, deadline: DeadlineKey): number {
  return row[deadline];
}

function requireFiniteNumber(record: Record<string, unknown>, key: string, label: string): number {
  const value = record[key];
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    if (Number.isFinite(parsed)) return parsed;
  }
  throw new Error(`${label}.${key} must be a finite number`);
}

function requireString(record: Record<string, unknown>, key: string, label: string): string {
  const value = record[key];
  if (typeof value !== "string") throw new Error(`${label}.${key} must be a string`);
  return value;
}

function optionalFiniteNumber(
  record: Record<string, unknown>,
  key: string,
  label: string
): number | undefined {
  if (record[key] === undefined || record[key] === null) return undefined;
  return requireFiniteNumber(record, key, label);
}

export function parseStudyRows(raw: unknown): StudyRow[] {
  if (!Array.isArray(raw)) throw new Error("Study response is not a row list");
  const seen = new Set<string>();
  return raw.map((entry, index) => {
    const label = `Study row ${index}`;
    if (!isRecord(entry)) throw new Error(`${label} must be an object`);
    const row: StudyRow = {
      case: requireString(entry, "case", label),
      mode: requireString(entry, "mode", label),
      n_tasks: requireFiniteNumber(entry, "n_tasks", label),
      bytes_mean: requireFiniteNumber(entry, "bytes_mean", label),
      wasted_background_bytes_mean: requireFiniteNumber(
        entry,
        "wasted_background_bytes_mean",
        label
      ),
      storage_peak_max: requireFiniteNumber(entry, "storage_peak_max", label),
      energy_j_mean: requireFiniteNumber(entry, "energy_j_mean", label),
      c1: requireFiniteNumber(entry, "c1", label),
      c60: requireFiniteNumber(entry, "c60", label),
      c3600: requireFiniteNumber(entry, "c3600", label),
      c86400: requireFiniteNumber(entry, "c86400", label),
    };
    const key = JSON.stringify([row.case, row.mode]);
    if (seen.has(key)) throw new Error(`${label} duplicates a case and policy`);
    seen.add(key);
    if (!Number.isSafeInteger(row.n_tasks) || row.n_tasks <= 0) {
      throw new Error(`${label}.n_tasks must be a positive integer`);
    }
    let previous = 0;
    for (const deadline of DEADLINE_KEYS) {
      const rate = row[deadline];
      if (rate < previous || rate > 1) throw new Error(`${label} has inconsistent deadline rates`);
      previous = rate;
    }
    return row;
  });
}

function parseRegion(entry: unknown, label: string): TrunkRegion {
  if (!isRecord(entry)) throw new Error(`${label} must be an object`);
  return {
    name: requireString(entry, "name", label),
    shared_1s_pct: requireFiniteNumber(entry, "shared_1s_pct", label),
  };
}

export function parseTrunkPayload(raw: unknown): TrunkPayload {
  if (!isRecord(raw)) throw new Error("Trunk response must be an object");
  const payload: TrunkPayload = {};
  if (raw.seeds !== undefined) {
    if (!Array.isArray(raw.seeds)) throw new Error("Trunk seeds must be an array");
    payload.seeds = raw.seeds.map((value, index) => requireFiniteNumber({ value }, "value", `Trunk seed ${index}`));
  }
  if (isRecord(raw.config) && raw.config.seeds !== undefined) {
    if (!Array.isArray(raw.config.seeds)) throw new Error("Trunk config.seeds must be an array");
    payload.config = {
      seeds: raw.config.seeds.map((value, index) =>
        requireFiniteNumber({ value }, "value", `Trunk config seed ${index}`)
      ),
    };
  }
  if (isRecord(raw.summary)) {
    payload.summary = {
      total_runs: optionalFiniteNumber(raw.summary, "total_runs", "Trunk summary"),
      max_represented_users: optionalFiniteNumber(
        raw.summary,
        "max_represented_users",
        "Trunk summary"
      ),
    };
  }
  if (isRecord(raw.overlap_summary)) {
    payload.overlap_summary = {
      overall_mae_comp_pp: optionalFiniteNumber(
        raw.overlap_summary,
        "overall_mae_comp_pp",
        "Trunk overlap_summary"
      ),
      pairs_evaluated: optionalFiniteNumber(
        raw.overlap_summary,
        "pairs_evaluated",
        "Trunk overlap_summary"
      ),
    };
  }
  if (isRecord(raw.execution)) {
    payload.execution = {
      rss_bytes: optionalFiniteNumber(raw.execution, "rss_bytes", "Trunk execution"),
    };
  }
  if (raw.shared_vs_independent !== undefined) {
    if (!Array.isArray(raw.shared_vs_independent)) {
      throw new Error("Trunk shared_vs_independent must be an array");
    }
    payload.shared_vs_independent = raw.shared_vs_independent.map((entry, index) => {
      const label = `Trunk row ${index}`;
      if (!isRecord(entry)) throw new Error(`${label} must be an object`);
      if (!Array.isArray(entry.regions)) throw new Error(`${label}.regions must be an array`);
      return {
        case: requireString(entry, "case", label),
        policy: requireString(entry, "policy", label),
        shared_completion_pct: requireFiniteNumber(entry, "shared_completion_pct", label),
        independent_completion_pct: requireFiniteNumber(
          entry,
          "independent_completion_pct",
          label
        ),
        delta_completion_pp: requireFiniteNumber(entry, "delta_completion_pp", label),
        shared_jain: requireFiniteNumber(entry, "shared_jain", label),
        regions: entry.regions.map((region, regionIndex) =>
          parseRegion(region, `${label}.regions[${regionIndex}]`)
        ),
        weighted_1s_pct: optionalFiniteNumber(entry, "weighted_1s_pct", label),
      };
    });
  }
  return payload;
}

export function formatStudyInfo(reference: StudyRow): string {
  const poolNote =
    reference.n_tasks % 20 === 0
      ? ` (${(reference.n_tasks / 20).toLocaleString("en-US")} tasks per cell pooled across 10 seeds and 2 regional cells)`
      : " (pooled across 10 seeds and 2 regional cells)";
  return (
    `${reference.n_tasks.toLocaleString("en-US")} tasks per policy${poolNote}. ` +
    "Traffic and energy are per-cell means. Storage shows the highest use in any cell."
  );
}

export async function loadStudy(): Promise<void> {
  const select = $select("studyScenario");
  const deadline = $select("studyDeadline");
  const body = $tbody("studyBody");
  const info = $("studyInfo");

  try {
    const rows = parseStudyRows(await fetchJson("/api/study"));
    for (const key of new Set(rows.map((row) => row.case))) {
      select.add(new Option(caseLabelFor(key), key));
    }

    const render = (): void => {
      const filtered = rows.filter((row) => row.case === select.value);
      const reference = filtered.find((row) => row.mode === "direct");
      body.replaceChildren();
      if (!reference) {
        info.textContent = filtered.length ? "No forwarding baseline was recorded for this workload." : "No recorded tasks for this workload.";
        return;
      }
      info.textContent = formatStudyInfo(reference);
      const deadlineKey = parseDeadlineKey(deadline.value);
      const referenceRate = deadlineRate(reference, deadlineKey);
      for (const row of filtered) {
        const tr = el("tr");
        tr.dataset.case = row.case;
        tr.dataset.mode = row.mode;
        const rate = deadlineRate(row, deadlineKey);
        const change = (rate - referenceRate) * 100;
        const label = el("th", { text: policyLabelFor(row.mode) });
        label.scope = "row";
        tr.append(label);
        const valueCell = el("td", {
          className: "nn-study-rate",
          text: `${(rate * 100).toFixed(2)}%`,
        });
        setCssPosition(valueCell, "--fraction", `${100 * rate}%`);
        tr.append(valueCell);
        const cells = [
          row.mode === "direct" ? "Reference" : `${change > 0 ? "+" : ""}${change.toFixed(2)}`,
          (row.bytes_mean / 1e6).toFixed(2),
          (row.wasted_background_bytes_mean / 1e6).toFixed(2),
          (row.storage_peak_max / 1e6).toFixed(2),
          row.energy_j_mean.toFixed(1),
        ];
        for (const text of cells) tr.append(el("td", { text }));
        body.append(tr);
      }
    };
    select.addEventListener("change", render);
    deadline.addEventListener("change", render);
    render();
  } catch (error) {
    logClientError("recorded study results unavailable", error);
    info.textContent =
      "Recorded task results unavailable. Run make experiments to regenerate them.";
  }

  const trunkBody = $tbody("trunkBody");
  const trunkInfo = $("trunkInfo");
  try {
    const data = parseTrunkPayload(await fetchJson("/api/trunk"));
    const rows = (data.shared_vs_independent ?? []).filter((row) =>
      row.case.startsWith("scale_2b_")
    );
    const mae = data.overlap_summary?.overall_mae_comp_pp;
    const rss = data.execution?.rss_bytes;
    const runs = data.summary?.total_runs;
    const maxUsers = data.summary?.max_represented_users;
    const seeds = data.seeds?.length ?? data.config?.seeds?.length;
    const pairs = data.overlap_summary?.pairs_evaluated;
    const details = [];
    if (runs !== undefined && seeds !== undefined && maxUsers !== undefined) {
      details.push(`${runs} runs with ${seeds} seeds and up to ${maxUsers.toLocaleString("en-US")} represented users.`);
    }
    if (mae !== undefined && pairs !== undefined) {
      details.push(`The grouped model differed from the detailed model by ${mae.toFixed(2)} percentage points on average across ${pairs} pairs.`);
    }
    if (rss !== undefined) details.push(`Peak memory: ${(rss / 1e6).toFixed(1)} MB.`);
    trunkInfo.textContent = rows.length ? details.join(" ") : "No shared-link comparisons were recorded.";
    trunkBody.replaceChildren();
    for (const row of rows) {
      const tr = el("tr");
      tr.dataset.case = row.case;
      tr.dataset.policy = row.policy;
      const label = el("th", { text: trunkCaseLabelFor(row.case) });
      label.scope = "row";
      tr.append(label);

      // An unweighted mean of regions would change the denominator.
      const shared1s = row.weighted_1s_pct;
      const delta = row.delta_completion_pp;
      const cells = [
        trunkPolicyLabelFor(row.policy),
        `${row.shared_completion_pct.toFixed(1)}%`,
        `${row.independent_completion_pct.toFixed(1)}%`,
        `${delta >= 0 ? "+" : ""}${delta.toFixed(1)}`,
        shared1s === undefined ? "Unavailable" : `${shared1s.toFixed(1)}%`,
        row.shared_jain.toFixed(4),
      ];
      for (const text of cells) tr.append(el("td", { text }));
      trunkBody.append(tr);
    }
  } catch (error) {
    logClientError("shared-trunk results unavailable", error);
    trunkInfo.textContent =
      "Shared link results unavailable. Run make trunk to generate them.";
  }
}
