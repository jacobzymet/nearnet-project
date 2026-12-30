import {
  isRecord,
  isFiniteNumber,
  isString,
  isBoolean,
  isNullableString,
  isNullableNumber,
  isOrbitElements,
  isOutageSpec,
  isTrajectorySeries,
  isContactWindow,
  isLinkDownInterval,
  isPolicyRunResult,
  isScenarioListItem,
  isGeometryComparison,
  type ScenarioListItem,
} from "./schema";
export * from "./schema";
import type {
  BodySpec,
  GeometryReport,
  LinkSpec,
  PopulationSpec,
  Scenario,
  ScenarioEdit,
  SimulationOutput,
  StationSpec,
  VerificationReport,
} from "./types";

function isNonNegativeSafeInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isOptionalNumber(value: unknown): boolean {
  return value === undefined || isFiniteNumber(value);
}

function isOptionalNullableNumber(value: unknown): boolean {
  return value === undefined || isNullableNumber(value);
}

function isArrayOf<T>(value: unknown, guard: (item: unknown) => item is T): value is T[] {
  return Array.isArray(value) && value.every(guard);
}

function hasStringFields(record: Record<string, unknown>, keys: readonly string[]): boolean {
  return keys.every((key) => isString(record[key]));
}

function hasNumberFields(record: Record<string, unknown>, keys: readonly string[]): boolean {
  return keys.every((key) => isFiniteNumber(record[key]));
}

export function requireRecord(value: unknown, label: string): Record<string, unknown> {
  if (!isRecord(value)) throw new Error(`${label} must be a JSON object`);
  return value;
}

export function requireString(record: Record<string, unknown>, key: string, label: string): string {
  const value = record[key];
  if (!isString(value)) throw new Error(`${label}.${key} must be a string`);
  return value;
}

export function requireNumber(record: Record<string, unknown>, key: string, label: string): number {
  const value = record[key];
  if (!isFiniteNumber(value)) throw new Error(`${label}.${key} must be a finite number`);
  return value;
}

export function requireBoolean(record: Record<string, unknown>, key: string, label: string): boolean {
  const value = record[key];
  if (!isBoolean(value)) throw new Error(`${label}.${key} must be a boolean`);
  return value;
}

export function requireArray(record: Record<string, unknown>, key: string, label: string): unknown[] {
  const value = record[key];
  if (!Array.isArray(value)) throw new Error(`${label}.${key} must be an array`);
  return value;
}

export function isBodySpec(value: unknown): value is BodySpec {
  if (!isRecord(value)) return false;
  if (!hasStringFields(value, ["id", "name", "color"])) return false;
  if (!isNullableString(value.parent)) return false;
  if (!isFiniteNumber(value.radius_km)) return false;
  if (!(value.orbit === null || isOrbitElements(value.orbit))) return false;
  return (
    isOptionalNullableNumber(value.occult_radius_km) &&
    isOptionalNumber(value.rotation_period_s) &&
    isOptionalNumber(value.prime_meridian_deg) &&
    isOptionalNumber(value.obliquity_deg)
  );
}

export function isStationSpec(value: unknown): value is StationSpec {
  if (!isRecord(value)) return false;
  if (!hasStringFields(value, ["id", "name", "role", "color"])) return false;
  if (!isFiniteNumber(value.cache_bytes)) return false;
  if (value.kind === "surface") {
    return (
      hasStringFields(value, ["body"]) &&
      hasNumberFields(value, ["lat_deg", "lon_deg", "alt_km"])
    );
  }
  if (value.kind === "orbit") {
    return hasStringFields(value, ["parent"]) && isOrbitElements(value.orbit);
  }
  return false;
}

export function isLinkSpec(value: unknown): value is LinkSpec {
  if (!isRecord(value)) return false;
  if (!hasStringFields(value, ["id", "from", "to"])) return false;
  if (!isFiniteNumber(value.bps) || !isBoolean(value.bidirectional)) return false;
  if (!isFiniteNumber(value.min_elevation_deg)) return false;
  return (
    isOptionalNullableNumber(value.max_range_km) &&
    isOptionalNullableNumber(value.reference_distance_km) &&
    isOptionalNullableNumber(value.min_bps) &&
    isOptionalNumber(value.acquisition_us) &&
    isOptionalNumber(value.overhead_per_mille)
  );
}

export function isPopulationSpec(value: unknown): value is PopulationSpec {
  if (!isRecord(value)) return false;
  if (
    !hasStringFields(value, ["id", "name", "source_station", "destination_station"])
  ) {
    return false;
  }
  if (
    !hasNumberFields(value, [
      "request_count",
      "req_bytes",
      "resp_bytes",
      "write_fraction",
      "cacheable_fraction",
      "catalog_size",
      "ttl_s",
      "deadline_s",
      "start_offset_s",
    ])
  ) {
    return false;
  }
  return isOptionalNullableNumber(value.window_s);
}

export function isScenarioEdit(value: unknown): value is ScenarioEdit {
  if (!isRecord(value)) return false;
  if (!hasStringFields(value, ["id", "recorded_at_iso", "op"])) return false;
  if (value.note !== undefined && !isNullableString(value.note)) return false;
  switch (value.op) {
    case "add_body":
      return isBodySpec(value.body);
    case "update_body_orbit":
      return isString(value.body_id) && isOrbitElements(value.orbit);
    case "add_station":
      return isStationSpec(value.station);
    case "update_station_orbit":
      return isString(value.station_id) && isOrbitElements(value.orbit);
    case "add_link":
      return isLinkSpec(value.link);
    case "add_population":
      return isPopulationSpec(value.population);
    case "inject_outage":
      return isOutageSpec(value.outage);
    default:
      return false;
  }
}

export function isScenario(value: unknown): value is Scenario {
  if (!isRecord(value)) return false;
  if (!hasStringFields(value, ["name", "description", "epoch_iso"])) return false;
  if (
    !isNonNegativeSafeInteger(value.seed) ||
    !isNonNegativeSafeInteger(value.duration_s) ||
    !isNonNegativeSafeInteger(value.contact_step_s) ||
    !isNonNegativeSafeInteger(value.trajectory_samples)
  ) {
    return false;
  }
  return (
    isArrayOf(value.bodies, isBodySpec) &&
    isArrayOf(value.stations, isStationSpec) &&
    isArrayOf(value.links, isLinkSpec) &&
    isArrayOf(value.populations, isPopulationSpec) &&
    isArrayOf(value.outages, isOutageSpec) &&
    isArrayOf(value.edits, isScenarioEdit)
  );
}

const RUST_SCENARIO_DEFAULTS = {
  description: "",
  epoch_iso: "2026-01-01T00:00:00Z",
  seed: 1,
  contact_step_s: 60,
  trajectory_samples: 180,
} as const;

const RUST_BODY_DEFAULTS = {
  parent: null,
  rotation_period_s: 0,
  prime_meridian_deg: 0,
  obliquity_deg: 0,
  color: "#4da6ff",
  orbit: null,
} as const;

const RUST_STATION_DEFAULTS = {
  role: "relay",
  cache_bytes: 64 * 1024 * 1024,
  color: "#00e5ff",
} as const;

const RUST_LINK_DEFAULTS = {
  bidirectional: true,
  min_elevation_deg: 5.0,
  acquisition_us: 0,
  overhead_per_mille: 0,
} as const;

const RUST_POPULATION_DEFAULTS = {
  write_fraction: 0.15,
  cacheable_fraction: 0.7,
  catalog_size: 12,
  ttl_s: 14400,
  deadline_s: 86400,
  start_offset_s: 0,
} as const;

function applyDefaults(
  value: unknown,
  defaults: Record<string, unknown>
): unknown {
  if (!isRecord(value)) return value;
  const out: Record<string, unknown> = { ...value };
  for (const [key, fallback] of Object.entries(defaults)) {
    if (out[key] === undefined) out[key] = fallback;
  }
  return out;
}

function normalizeBodyDefaults(value: unknown): unknown {
  return applyDefaults(value, RUST_BODY_DEFAULTS);
}

function normalizeStationDefaults(value: unknown): unknown {
  const base = applyDefaults(value, RUST_STATION_DEFAULTS);
  if (isRecord(base) && base.kind === "surface" && base.alt_km === undefined) {
    return { ...base, alt_km: 0 };
  }
  return base;
}

function normalizeLinkDefaults(value: unknown): unknown {
  return applyDefaults(value, RUST_LINK_DEFAULTS);
}

function normalizePopulationDefaults(value: unknown): unknown {
  return applyDefaults(value, RUST_POPULATION_DEFAULTS);
}

function normalizeOutageDefaults(value: unknown): unknown {
  return applyDefaults(value, { reason: "injected_outage" });
}

function normalizeEditDefaults(value: unknown): unknown {
  if (!isRecord(value)) return value;
  const out: Record<string, unknown> = {
    ...value,
    recorded_at_iso: value.recorded_at_iso === undefined ? "" : value.recorded_at_iso,
  };
  switch (out.op) {
    case "add_body":
      out.body = normalizeBodyDefaults(out.body);
      break;
    case "add_station":
      out.station = normalizeStationDefaults(out.station);
      break;
    case "add_link":
      out.link = normalizeLinkDefaults(out.link);
      break;
    case "add_population":
      out.population = normalizePopulationDefaults(out.population);
      break;
    case "inject_outage":
      out.outage = normalizeOutageDefaults(out.outage);
      break;
  }
  return out;
}

export function parseScenario(raw: unknown): Scenario {
  const record = requireRecord(raw, "Scenario");
  if (typeof record.seed === "number" && !isNonNegativeSafeInteger(record.seed)) {
    throw new Error(
      `Scenario.seed must be a non-negative safe integer (0 to ${Number.MAX_SAFE_INTEGER}); larger integers lose precision in the browser`
    );
  }
  for (const field of ["duration_s", "contact_step_s", "trajectory_samples"] as const) {
    const val = record[field];
    if (typeof val === "number" && !isNonNegativeSafeInteger(val)) {
      throw new Error(
        `Scenario.${field} must be a non-negative safe integer (0 to ${Number.MAX_SAFE_INTEGER})`
      );
    }
  }
  const normalized: unknown = {
    ...record,
    description:
      record.description === undefined ? RUST_SCENARIO_DEFAULTS.description : record.description,
    epoch_iso: record.epoch_iso === undefined ? RUST_SCENARIO_DEFAULTS.epoch_iso : record.epoch_iso,
    seed: record.seed === undefined ? RUST_SCENARIO_DEFAULTS.seed : record.seed,
    contact_step_s:
      record.contact_step_s === undefined
        ? RUST_SCENARIO_DEFAULTS.contact_step_s
        : record.contact_step_s,
    trajectory_samples:
      record.trajectory_samples === undefined
        ? RUST_SCENARIO_DEFAULTS.trajectory_samples
        : record.trajectory_samples,
    bodies: Array.isArray(record.bodies) ? record.bodies.map(normalizeBodyDefaults) : record.bodies,
    stations: Array.isArray(record.stations)
      ? record.stations.map(normalizeStationDefaults)
      : record.stations,
    links: Array.isArray(record.links) ? record.links.map(normalizeLinkDefaults) : record.links,
    populations: Array.isArray(record.populations)
      ? record.populations.map(normalizePopulationDefaults)
      : record.populations,
    outages:
      record.outages === undefined
        ? []
        : Array.isArray(record.outages)
          ? record.outages.map(normalizeOutageDefaults)
          : record.outages,
    edits:
      record.edits === undefined
        ? []
        : Array.isArray(record.edits)
          ? record.edits.map(normalizeEditDefaults)
          : record.edits,
  };
  if (!isScenario(normalized)) {
    throw new Error("Scenario response is missing required fields or has invalid types");
  }
  // Bodies and stations share a single trajectory map in both renderers.
  const bodyIds = new Set(normalized.bodies.map(body => body.id));
  const stationIds = new Set(normalized.stations.map(station => station.id));
  for (const edit of normalized.edits) {
    if (edit.op === "add_body") bodyIds.add(edit.body.id);
    if (edit.op === "add_station") stationIds.add(edit.station.id);
  }
  for (const id of stationIds) {
    if (bodyIds.has(id)) throw new Error(`Station ID '${id}' is already used by a body`);
  }
  return normalized;
}

export function parseScenarioJson(text: string): Scenario {
  const raw: unknown = JSON.parse(text);
  return parseScenario(raw);
}

export function parseSimulationOutput(raw: unknown): SimulationOutput {
  const record = requireRecord(raw, "Simulation output");
  const scenario = parseScenario(record.scenario);
  const durationUs = requireNumber(record, "duration_us", "Simulation output");
  const sampleTimes = requireArray(record, "sample_times_us", "Simulation output");
  if (!sampleTimes.every(isFiniteNumber)) {
    throw new Error("Simulation output.sample_times_us must contain finite numbers");
  }
  const trajectories = requireArray(record, "trajectories", "Simulation output");
  if (!trajectories.every(isTrajectorySeries)) {
    throw new Error("Simulation output.trajectories has invalid entries");
  }
  const contacts = requireArray(record, "contacts", "Simulation output");
  if (!contacts.every(isContactWindow)) {
    throw new Error("Simulation output.contacts has invalid entries");
  }
  const downIntervals = requireArray(record, "down_intervals", "Simulation output");
  if (!downIntervals.every(isLinkDownInterval)) {
    throw new Error("Simulation output.down_intervals has invalid entries");
  }
  const policies = requireArray(record, "policies", "Simulation output");
  if (!policies.every(isPolicyRunResult)) {
    throw new Error("Simulation output.policies has invalid entries");
  }
  return {
    scenario,
    duration_us: durationUs,
    sample_times_us: sampleTimes,
    trajectories,
    contacts,
    down_intervals: downIntervals,
    policies,
  };
}

export function parseScenarioList(raw: unknown): ScenarioListItem[] {
  const record = requireRecord(raw, "Scenario list response");
  const scenarios = requireArray(record, "scenarios", "Scenario list response");
  if (!scenarios.every(isScenarioListItem)) {
    throw new Error("Scenario list response has invalid entries");
  }
  return scenarios;
}

function readFields<K extends string, T>(
  record: Record<string, unknown>,
  keys: readonly K[],
  valid: (value: unknown) => value is T,
  error: string
): Record<K, T> {
  const entries = keys.map((key) => {
    const value = record[key];
    if (!valid(value)) throw new Error(error);
    return [key, value] as const;
  });
  // Object.fromEntries loses the literal keys supplied by the caller.
  return Object.fromEntries(entries) as Record<K, T>;
}

export function parseGeometryReport(raw: unknown): GeometryReport {
  const record = requireRecord(raw, "Geometry report");
  const environment = requireRecord(record.environment, "Geometry report.environment");
  const summary = requireRecord(record.summary, "Geometry report.summary");
  const comparisons = requireArray(record, "comparisons", "Geometry report");
  const provenance = requireArray(record, "provenance", "Geometry report");
  const missing = "Geometry report is missing required fields";
  const metadata = readFields(record, [
    "schema_version", "retrieved_utc", "osculating_elements_epoch",
    "epoch_iso", "reference_frame", "reference_plane",
  ], isString, missing);
  const parameters = readFields(record, ["epoch_jd", "threshold_pct"], isFiniteNumber, missing);
  const tools = readFields(environment, [
    "command", "python_version", "rustc_version", "cargo_version", "orbit_binary",
  ], isString, "Geometry report.environment is invalid");
  const invalidSummary = "Geometry report.summary is invalid";
  const metrics = readFields(summary, [
    "total_samples", "flagged_gt_5pct_count",
    "max_relative_position_error_pct", "max_relative_distance_error_pct",
  ], isFiniteNumber, invalidSummary);
  if (!isBoolean(summary.all_within_5pct) || !isString(summary.notes)) {
    throw new Error(invalidSummary);
  }
  if (!comparisons.every(isGeometryComparison)) {
    throw new Error("Geometry report.comparisons has invalid entries");
  }
  if (!provenance.every(isRecord)) {
    throw new Error("Geometry report.provenance has invalid entries");
  }
  const dataHashes = record.data_hashes;
  const invalidHashes = "Geometry report.data_hashes is invalid";
  if (!isRecord(dataHashes)) throw new Error(invalidHashes);
  return {
    ...metadata,
    ...parameters,
    environment: tools,
    data_hashes: readFields(dataHashes, Object.keys(dataHashes), isString, invalidHashes),
    summary: { ...metrics, all_within_5pct: summary.all_within_5pct, notes: summary.notes },
    provenance: provenance.map((item) => {
      const entry = requireRecord(item, "Geometry report.provenance entry");
      const purpose = requireString(entry, "purpose", "Geometry report.provenance");
      const url = requireString(entry, "url", "Geometry report.provenance");
      const header = requireString(entry, "header", "Geometry report.provenance");
      const responseSha = entry.response_sha256;
      if (responseSha !== undefined && !isString(responseSha)) {
        throw new Error("Geometry report.provenance.response_sha256 must be a string");
      }
      return responseSha === undefined
        ? { purpose, url, header }
        : { purpose, url, header, response_sha256: responseSha };
    }),
    comparisons,
  };
}

export function parseVerificationReport(raw: unknown): VerificationReport {
  const record = requireRecord(raw, "Verification report");
  const checks = requireArray(record, "checks", "Verification report");
  const invalid = "Verification report is missing required fields";
  if (!isBoolean(record.passed) || !checks.every(isVerificationCheck)) throw new Error(invalid);
  const counts = readFields(record, [
    "exhaustive_graphs_tested", "exhaustive_queries_tested", "analytic_checks_passed",
  ], isFiniteNumber, invalid);
  return { passed: record.passed, ...counts, checks };
}

function isVerificationCheck(
  value: unknown
): value is VerificationReport["checks"][number] {
  if (!isRecord(value)) return false;
  return hasStringFields(value, ["name", "detail"]) && isBoolean(value.passed);
}
