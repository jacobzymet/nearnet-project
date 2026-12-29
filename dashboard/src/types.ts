import type {
  OrbitElements,
  OutageSpec,
  TrajectorySeries,
  ContactWindow,
  LinkDownInterval,
  PolicyRunResult,
  GeometryComparison,
} from "./schema";
export type {
  OrbitElements,
  OutageSpec,
  TrajectorySeries,
  ContactWindow,
  LinkDownInterval,
  HopTrace,
  RequestTrace,
  SimEvent,
  QueueSample,
  CdfPoint,
  PolicySummary,
  PolicyRunResult,
  ScenarioListItem,
  GeometryComparison,
} from "./schema";

export interface BodySpec {
  id: string;
  name: string;
  parent: string | null;
  radius_km: number;
  occult_radius_km?: number | null;
  rotation_period_s?: number;
  prime_meridian_deg?: number;
  obliquity_deg?: number;
  color: string;
  orbit: OrbitElements | null;
}

export interface SurfaceStationSpec {
  id: string;
  name: string;
  role: string;
  kind: "surface";
  body: string;
  lat_deg: number;
  lon_deg: number;
  alt_km: number;
  cache_bytes: number;
  color: string;
}

export interface OrbitStationSpec {
  id: string;
  name: string;
  role: string;
  kind: "orbit";
  parent: string;
  orbit: OrbitElements;
  cache_bytes: number;
  color: string;
}

export type StationSpec = SurfaceStationSpec | OrbitStationSpec;

export interface LinkSpec {
  id: string;
  from: string;
  to: string;
  bps: number;
  bidirectional: boolean;
  max_range_km?: number | null;
  min_elevation_deg: number;
  reference_distance_km?: number | null;
  min_bps?: number | null;
  acquisition_us?: number;
  overhead_per_mille?: number;
}

export interface PopulationSpec {
  id: string;
  name: string;
  source_station: string;
  destination_station: string;
  request_count: number;
  req_bytes: number;
  resp_bytes: number;
  write_fraction: number;
  cacheable_fraction: number;
  catalog_size: number;
  ttl_s: number;
  deadline_s: number;
  start_offset_s: number;
  window_s?: number | null;
}

export type ScenarioEditPayload =
  | { op: "add_body"; body: BodySpec }
  | { op: "update_body_orbit"; body_id: string; orbit: OrbitElements }
  | { op: "add_station"; station: StationSpec }
  | { op: "update_station_orbit"; station_id: string; orbit: OrbitElements }
  | { op: "add_link"; link: LinkSpec }
  | { op: "add_population"; population: PopulationSpec }
  | { op: "inject_outage"; outage: OutageSpec };

export type ScenarioEdit = ScenarioEditPayload & {
  id: string;
  recorded_at_iso: string;
  note?: string | null;
};

export interface Scenario {
  name: string;
  description: string;
  epoch_iso: string;
  seed: number;
  duration_s: number;
  contact_step_s: number;
  trajectory_samples: number;
  bodies: BodySpec[];
  stations: StationSpec[];
  links: LinkSpec[];
  populations: PopulationSpec[];
  outages: OutageSpec[];
  edits: ScenarioEdit[];
}

export interface SimulationOutput {
  scenario: Scenario;
  duration_us: number;
  sample_times_us: number[];
  trajectories: TrajectorySeries[];
  contacts: ContactWindow[];
  down_intervals: LinkDownInterval[];
  policies: PolicyRunResult[];
}

export interface GeometryReport {
  schema_version: string;
  retrieved_utc: string;
  osculating_elements_epoch: string;
  epoch_iso: string;
  epoch_jd: number;
  reference_frame: string;
  reference_plane: string;
  threshold_pct: number;
  environment: {
    command: string;
    python_version: string;
    rustc_version: string;
    cargo_version: string;
    orbit_binary: string;
  };
  data_hashes: Record<string, string>;
  summary: {
    total_samples: number;
    flagged_gt_5pct_count: number;
    all_within_5pct: boolean;
    max_relative_position_error_pct: number;
    max_relative_distance_error_pct: number;
    notes: string;
  };
  provenance: Array<{
    purpose: string;
    url: string;
    response_sha256?: string;
    header: string;
  }>;
  comparisons: GeometryComparison[];
}

export interface VerificationReport {
  passed: boolean;
  exhaustive_graphs_tested: number;
  exhaustive_queries_tested: number;
  analytic_checks_passed: number;
  checks: Array<{ name: string; passed: boolean; detail: string }>;
}
