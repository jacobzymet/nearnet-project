// The JSON boundary for orbit data. Each guard defines its TypeScript type
// and validates the same fields at runtime, while allowing additional fields.
type Guard<T> = (value: unknown) => value is T;
type Checked<G> = G extends Guard<infer T> ? T : never;

function shape<T>(fields: { [K in keyof T]: Guard<T[K]> }): Guard<T> {
  const checks: [string, Guard<unknown>][] = Object.entries(fields);
  return (value): value is T =>
    isRecord(value) && checks.every(([key, valid]) => valid(value[key]));
}

function arrayOf<T>(valid: Guard<T>): Guard<T[]> {
  return (value): value is T[] => Array.isArray(value) && value.every(valid);
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

export function isString(value: unknown): value is string {
  return typeof value === "string";
}

export function isBoolean(value: unknown): value is boolean {
  return typeof value === "boolean";
}

export function isNullableString(value: unknown): value is string | null {
  return value === null || typeof value === "string";
}

export function isNullableNumber(value: unknown): value is number | null {
  return value === null || isFiniteNumber(value);
}

function isNumberTuple3(value: unknown): value is [number, number, number] {
  return (
    Array.isArray(value) &&
    value.length === 3 &&
    isFiniteNumber(value[0]) &&
    isFiniteNumber(value[1]) &&
    isFiniteNumber(value[2])
  );
}

export const isOrbitElements = shape({
  semi_major_axis_km: isFiniteNumber,
  eccentricity: isFiniteNumber,
  inclination_deg: isFiniteNumber,
  raan_deg: isFiniteNumber,
  arg_periapsis_deg: isFiniteNumber,
  mean_anomaly_deg: isFiniteNumber,
  mu_km3_s2: isFiniteNumber,
});
export type OrbitElements = Checked<typeof isOrbitElements>;

export const isOutageSpec = shape({
  id: isString,
  link_id: isString,
  start_s: isFiniteNumber,
  end_s: isFiniteNumber,
  reason: isString,
});
export type OutageSpec = Checked<typeof isOutageSpec>;

export const isTrajectorySeries = shape({
  id: isString,
  name: isString,
  entity_type: (value): value is "body" | "station" => value === "body" || value === "station",
  parent: isNullableString,
  color: isString,
  radius_km: isFiniteNumber,
  role: isNullableString,
  positions: arrayOf(isNumberTuple3),
});
export type TrajectorySeries = Checked<typeof isTrajectorySeries>;

export const isContactWindow = shape({
  id: isFiniteNumber,
  link_id: isString,
  from: isString,
  to: isString,
  start_us: isFiniteNumber,
  end_us: isFiniteNumber,
  bps: isFiniteNumber,
  light_us_start: isFiniteNumber,
  light_us_mid: isFiniteNumber,
  light_us_end: isFiniteNumber,
  distance_km_mid: isFiniteNumber,
});
export type ContactWindow = Checked<typeof isContactWindow>;

export const isLinkDownInterval = shape({
  link_id: isString,
  from: isString,
  to: isString,
  start_us: isFiniteNumber,
  end_us: isFiniteNumber,
  reason: isString,
});
export type LinkDownInterval = Checked<typeof isLinkDownInterval>;

export const isHopTrace = shape({
  phase: (value): value is "request" | "response" => value === "request" || value === "response",
  hop_index: isFiniteNumber,
  link_id: isString,
  from: isString,
  to: isString,
  contact_id: isFiniteNumber,
  bytes: isFiniteNumber,
  bps: isFiniteNumber,
  ready_us: isFiniteNumber,
  tx_start_us: isFiniteNumber,
  tx_end_us: isFiniteNumber,
  arrival_us: isFiniteNumber,
  contact_wait_us: isFiniteNumber,
  queue_wait_us: isFiniteNumber,
  serialization_us: isFiniteNumber,
  light_us: isFiniteNumber,
});
export type HopTrace = Checked<typeof isHopTrace>;

export const isRequestTrace = shape({
  id: isFiniteNumber,
  population_id: isString,
  source: isString,
  destination: isString,
  object_key: isString,
  is_write: isBoolean,
  cacheable: isBoolean,
  req_bytes: isFiniteNumber,
  resp_bytes: isFiniteNumber,
  created_us: isFiniteNumber,
  deadline_us: isFiniteNumber,
  completed_us: isNullableNumber,
  latency_us: isNullableNumber,
  status: isString,
  drop_reason: isNullableString,
  cache_hit: isBoolean,
  total_link_bytes: isFiniteNumber,
  total_contact_wait_us: isFiniteNumber,
  total_queue_wait_us: isFiniteNumber,
  total_light_us: isFiniteNumber,
  hops: arrayOf(isHopTrace),
});
export type RequestTrace = Checked<typeof isRequestTrace>;

export const isSimEvent = shape({
  seq: isFiniteNumber,
  time_us: isFiniteNumber,
  kind: isString,
  req_id: isFiniteNumber,
  node: isString,
  peer: isNullableString,
  link_id: isNullableString,
  bytes: isNullableNumber,
  detail: isString,
});
export type SimEvent = Checked<typeof isSimEvent>;

export const isQueueSample = shape({
  time_us: isFiniteNumber,
  link_id: isString,
  from: isString,
  to: isString,
  backlog_us: isFiniteNumber,
  bytes_sent_cum: isFiniteNumber,
});
export type QueueSample = Checked<typeof isQueueSample>;

export const isCdfPoint = shape({
  latency_s: isFiniteNumber,
  fraction: isFiniteNumber,
});
export type CdfPoint = Checked<typeof isCdfPoint>;

export const isPolicySummary = shape({
  policy: isString,
  total_requests: isFiniteNumber,
  delivered: isFiniteNumber,
  cache_hits: isFiniteNumber,
  dropped: isFiniteNumber,
  delivery_rate: isFiniteNumber,
  within_1s_rate: isFiniteNumber,
  within_60s_rate: isFiniteNumber,
  within_3600s_rate: isFiniteNumber,
  within_86400s_rate: isFiniteNumber,
  conditional_p50_s: isNullableNumber,
  conditional_p95_s: isNullableNumber,
  conditional_mean_s: isNullableNumber,
  total_link_bytes: isFiniteNumber,
  mean_contact_wait_s: isFiniteNumber,
  mean_queue_wait_s: isFiniteNumber,
  max_queue_backlog_s: isFiniteNumber,
  cdf: arrayOf(isCdfPoint),
});
export type PolicySummary = Checked<typeof isPolicySummary>;

export const isPolicyRunResult = shape({
  policy: isString,
  summary: isPolicySummary,
  requests: arrayOf(isRequestTrace),
  events: arrayOf(isSimEvent),
  queue_samples: arrayOf(isQueueSample),
});
export type PolicyRunResult = Checked<typeof isPolicyRunResult>;

export const isScenarioListItem = shape({
  file: isString,
  name: isString,
  description: isString,
  duration_s: isFiniteNumber,
  bodies: isFiniteNumber,
  stations: isFiniteNumber,
  links: isFiniteNumber,
});
export type ScenarioListItem = Checked<typeof isScenarioListItem>;

export const isGeometryComparison = shape({
  case: isString,
  epoch_label: isString,
  t_days: isFiniteNumber,
  horizons_distance_km: isFiniteNumber,
  nearnet_distance_km: isFiniteNumber,
  horizons_light_s: isFiniteNumber,
  nearnet_light_s: isFiniteNumber,
  position_error_km: isFiniteNumber,
  relative_position_error_pct: isFiniteNumber,
  relative_distance_error_pct: isFiniteNumber,
  flag_gt_5pct: isBoolean,
});
export type GeometryComparison = Checked<typeof isGeometryComparison>;
