//! Serializable scenario, contact, request, event, and simulation report schemas.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

const MAX_VALID_ECCENTRICITY: f64 = 0.999_999;
const MIN_VALID_SEMI_MAJOR_AXIS_KM: f64 = 1.0;
const MIN_VALID_MU_KM3_S2: f64 = 1e-9;
const MAX_VALID_HIERARCHY_DEPTH: usize = 16;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrbitElements {
    pub semi_major_axis_km: f64,
    pub eccentricity: f64,
    pub inclination_deg: f64,
    pub raan_deg: f64,
    pub arg_periapsis_deg: f64,
    pub mean_anomaly_deg: f64,
    pub mu_km3_s2: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BodySpec {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub parent: Option<String>,
    pub radius_km: f64,
    #[serde(default)]
    pub occult_radius_km: Option<f64>,
    #[serde(default)]
    pub rotation_period_s: f64,
    #[serde(default)]
    pub prime_meridian_deg: f64,
    #[serde(default)]
    pub obliquity_deg: f64,
    #[serde(default = "default_body_color")]
    pub color: String,
    #[serde(default)]
    pub orbit: Option<OrbitElements>,
}

fn default_body_color() -> String {
    "#4da6ff".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StationPlacement {
    Surface {
        body: String,
        lat_deg: f64,
        lon_deg: f64,
        #[serde(default)]
        alt_km: f64,
    },
    Orbit {
        parent: String,
        orbit: OrbitElements,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StationSpec {
    pub id: String,
    pub name: String,
    #[serde(default = "default_role")]
    pub role: String,
    #[serde(flatten)]
    pub placement: StationPlacement,
    #[serde(default = "default_cache_bytes")]
    pub cache_bytes: u64,
    #[serde(default = "default_station_color")]
    pub color: String,
}

fn default_role() -> String {
    "relay".to_string()
}

fn default_cache_bytes() -> u64 {
    64 * 1024 * 1024
}

fn default_station_color() -> String {
    "#00e5ff".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkSpec {
    pub id: String,
    pub from: String,
    pub to: String,
    pub bps: u64,
    #[serde(default = "default_true")]
    pub bidirectional: bool,
    #[serde(default)]
    pub max_range_km: Option<f64>,
    #[serde(default = "default_min_elev")]
    pub min_elevation_deg: f64,
    #[serde(default)]
    pub reference_distance_km: Option<f64>,
    #[serde(default)]
    pub min_bps: Option<u64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub acquisition_us: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub overhead_per_mille: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

fn default_true() -> bool {
    true
}

fn default_min_elev() -> f64 {
    5.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PopulationSpec {
    pub id: String,
    pub name: String,
    pub source_station: String,
    pub destination_station: String,
    pub request_count: u32,
    pub req_bytes: u64,
    pub resp_bytes: u64,
    #[serde(default = "default_write_fraction")]
    pub write_fraction: f64,
    #[serde(default = "default_cacheable_fraction")]
    pub cacheable_fraction: f64,
    #[serde(default = "default_catalog_size")]
    pub catalog_size: u32,
    #[serde(default = "default_ttl_s")]
    pub ttl_s: u64,
    #[serde(default = "default_deadline_s")]
    pub deadline_s: u64,
    #[serde(default)]
    pub start_offset_s: u64,
    #[serde(default)]
    pub window_s: Option<u64>,
}

fn default_write_fraction() -> f64 {
    0.15
}

fn default_cacheable_fraction() -> f64 {
    0.7
}

fn default_catalog_size() -> u32 {
    12
}

fn default_ttl_s() -> u64 {
    14400
}

fn default_deadline_s() -> u64 {
    86400
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutageSpec {
    pub id: String,
    pub link_id: String,
    pub start_s: f64,
    pub end_s: f64,
    #[serde(default = "default_outage_reason")]
    pub reason: String,
}

fn default_outage_reason() -> String {
    "injected_outage".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditAction {
    AddBody { body: BodySpec },
    UpdateBodyOrbit { body_id: String, orbit: OrbitElements },
    AddStation { station: StationSpec },
    UpdateStationOrbit { station_id: String, orbit: OrbitElements },
    AddLink { link: LinkSpec },
    AddPopulation { population: PopulationSpec },
    InjectOutage { outage: OutageSpec },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioEdit {
    pub id: String,
    #[serde(default)]
    pub recorded_at_iso: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(flatten)]
    pub action: EditAction,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scenario {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_epoch")]
    pub epoch_iso: String,
    #[serde(default = "default_seed")]
    pub seed: u64,
    pub duration_s: u64,
    #[serde(default = "default_contact_step_s")]
    pub contact_step_s: u64,
    #[serde(default = "default_trajectory_samples")]
    pub trajectory_samples: usize,
    pub bodies: Vec<BodySpec>,
    pub stations: Vec<StationSpec>,
    pub links: Vec<LinkSpec>,
    pub populations: Vec<PopulationSpec>,
    #[serde(default)]
    pub outages: Vec<OutageSpec>,
    #[serde(default)]
    pub edits: Vec<ScenarioEdit>,
}

fn default_epoch() -> String {
    "2026-01-01T00:00:00Z".to_string()
}

fn default_seed() -> u64 {
    1
}

fn default_contact_step_s() -> u64 {
    60
}

fn default_trajectory_samples() -> usize {
    180
}

impl Scenario {
    /// Apply all recorded scenario edits deterministically, rejecting invalid edit targets,
    /// then validate the resulting effective scenario.
    pub fn apply_edits_validated(&self) -> Result<Scenario, String> {
        let mut s = self.clone();
        for edit in &self.edits {
            match &edit.action {
                EditAction::AddBody { body } => {
                    if let Some(existing) = s.bodies.iter_mut().find(|b| b.id == body.id) {
                        *existing = body.clone();
                    } else {
                        s.bodies.push(body.clone());
                    }
                }
                EditAction::UpdateBodyOrbit { body_id, orbit } => {
                    let Some(b) = s.bodies.iter_mut().find(|b| b.id == *body_id) else {
                        return Err(format!(
                            "edit '{}'.body_id references unknown body '{}'",
                            edit.id, body_id
                        ));
                    };
                    b.orbit = Some(orbit.clone());
                }
                EditAction::AddStation { station } => {
                    if let Some(existing) = s.stations.iter_mut().find(|st| st.id == station.id) {
                        *existing = station.clone();
                    } else {
                        s.stations.push(station.clone());
                    }
                }
                EditAction::UpdateStationOrbit { station_id, orbit } => {
                    let Some(st) = s.stations.iter_mut().find(|st| st.id == *station_id) else {
                        return Err(format!(
                            "edit '{}'.station_id references unknown station '{}'",
                            edit.id, station_id
                        ));
                    };
                    match &mut st.placement {
                        StationPlacement::Orbit { orbit: existing_orbit, .. } => {
                            *existing_orbit = orbit.clone();
                        }
                        StationPlacement::Surface { .. } => {
                            return Err(format!(
                                "edit '{}'.station_id '{}' is a surface station, not an orbital station",
                                edit.id, station_id
                            ));
                        }
                    }
                }
                EditAction::AddLink { link } => {
                    if let Some(existing) = s.links.iter_mut().find(|l| l.id == link.id) {
                        *existing = link.clone();
                    } else {
                        s.links.push(link.clone());
                    }
                }
                EditAction::AddPopulation { population } => {
                    if let Some(existing) = s.populations.iter_mut().find(|p| p.id == population.id)
                    {
                        *existing = population.clone();
                    } else {
                        s.populations.push(population.clone());
                    }
                }
                EditAction::InjectOutage { outage } => {
                    if let Some(existing) = s.outages.iter_mut().find(|o| o.id == outage.id) {
                        *existing = outage.clone();
                    } else {
                        s.outages.push(outage.clone());
                    }
                }
            }
        }
        s.validate()?;
        Ok(s)
    }

    /// Validate orbital ranges, unique identifiers, parent references, and orbital clearance.
    pub fn validate(&self) -> Result<(), String> {
        if self.duration_s == 0 {
            return Err("scenario.duration_s must be positive".into());
        }
        if self.contact_step_s == 0 {
            return Err("scenario.contact_step_s must be positive".into());
        }

        let mut body_map: HashMap<&str, &BodySpec> = HashMap::with_capacity(self.bodies.len());
        for (idx, body) in self.bodies.iter().enumerate() {
            if body.id.trim().is_empty() {
                return Err(format!("bodies[{idx}].id must be non-empty"));
            }
            if body_map.insert(body.id.as_str(), body).is_some() {
                return Err(format!("bodies: duplicate body id '{}'", body.id));
            }
            if !body.radius_km.is_finite() || body.radius_km < 0.0 {
                return Err(format!(
                    "body '{}'.radius_km must be finite and >= 0 (got {})",
                    body.id, body.radius_km
                ));
            }
            if let Some(occ) = body.occult_radius_km
                && (!occ.is_finite() || occ < 0.0)
            {
                return Err(format!(
                    "body '{}'.occult_radius_km must be finite and >= 0 (got {})",
                    body.id, occ
                ));
            }
            for (field, val) in [
                ("rotation_period_s", body.rotation_period_s),
                ("prime_meridian_deg", body.prime_meridian_deg),
                ("obliquity_deg", body.obliquity_deg),
            ] {
                if !val.is_finite() {
                    return Err(format!("body '{}'.{} must be finite", body.id, field));
                }
            }
        }

        for body in &self.bodies {
            if let Some(pid) = &body.parent {
                if !body_map.contains_key(pid.as_str()) {
                    return Err(format!(
                        "body '{}'.parent references unknown body '{}'",
                        body.id, pid
                    ));
                }
                let mut visited: HashSet<&str> = HashSet::new();
                visited.insert(body.id.as_str());
                let mut cur = pid.as_str();
                let mut depth = 1usize;
                loop {
                    if !visited.insert(cur) {
                        return Err(format!("body '{}'.parent creates a hierarchy cycle", body.id));
                    }
                    if depth > MAX_VALID_HIERARCHY_DEPTH {
                        return Err(format!(
                            "body '{}'.parent exceeds maximum hierarchy depth ({})",
                            body.id, MAX_VALID_HIERARCHY_DEPTH
                        ));
                    }
                    let Some(parent_body) = body_map.get(cur) else {
                        return Err(format!(
                            "body '{}'.parent references unknown body '{}'",
                            body.id, cur
                        ));
                    };
                    match &parent_body.parent {
                        Some(next) => {
                            cur = next.as_str();
                            depth += 1;
                        }
                        None => break,
                    }
                }
            }
            if let Some(orb) = &body.orbit {
                let prefix = format!("body '{}'.orbit", body.id);
                validate_orbit_elements(orb, &prefix)?;
                if let Some(pid) = &body.parent
                    && let Some(parent_body) = body_map.get(pid.as_str())
                {
                    let periapsis = orb.semi_major_axis_km * (1.0 - orb.eccentricity);
                    let min_clearance = parent_body.radius_km + body.radius_km;
                    if periapsis <= min_clearance {
                        return Err(format!(
                            "{prefix}.semi_major_axis_km periapsis ({periapsis:.1} km) does not clear parent '{pid}' (minimum clearance {min_clearance:.1} km)"
                        ));
                    }
                }
            }
        }

        let mut station_ids: HashSet<&str> = HashSet::with_capacity(self.stations.len());
        for (idx, st) in self.stations.iter().enumerate() {
            if st.id.trim().is_empty() {
                return Err(format!("stations[{idx}].id must be non-empty"));
            }
            if body_map.contains_key(st.id.as_str()) {
                return Err(format!("station id '{}' is already used by a body", st.id));
            }
            if !station_ids.insert(st.id.as_str()) {
                return Err(format!("stations: duplicate station id '{}'", st.id));
            }
            match &st.placement {
                StationPlacement::Surface { body, lat_deg, lon_deg, alt_km } => {
                    let Some(_parent_body) = body_map.get(body.as_str()) else {
                        return Err(format!(
                            "station '{}'.body references unknown body '{}'",
                            st.id, body
                        ));
                    };
                    if !lat_deg.is_finite() || !(-90.0..=90.0).contains(lat_deg) {
                        return Err(format!(
                            "station '{}'.lat_deg must be finite and in [-90, 90] (got {})",
                            st.id, lat_deg
                        ));
                    }
                    if !lon_deg.is_finite() {
                        return Err(format!("station '{}'.lon_deg must be finite", st.id));
                    }
                    if !alt_km.is_finite() || *alt_km < 0.0 {
                        return Err(format!(
                            "station '{}'.alt_km must be finite and non-negative for '{}' (got {})",
                            st.id, body, alt_km
                        ));
                    }
                }
                StationPlacement::Orbit { parent, orbit } => {
                    let Some(parent_body) = body_map.get(parent.as_str()) else {
                        return Err(format!(
                            "station '{}'.parent references unknown body '{}'",
                            st.id, parent
                        ));
                    };
                    let prefix = format!("station '{}'.orbit", st.id);
                    validate_orbit_elements(orbit, &prefix)?;
                    let periapsis = orbit.semi_major_axis_km * (1.0 - orbit.eccentricity);
                    if periapsis <= parent_body.radius_km {
                        return Err(format!(
                            "{prefix}.semi_major_axis_km periapsis ({periapsis:.1} km) does not clear parent '{parent}' radius ({:.1} km)",
                            parent_body.radius_km
                        ));
                    }
                }
            }
        }

        let mut link_ids: HashSet<&str> = HashSet::with_capacity(self.links.len());
        for (idx, link) in self.links.iter().enumerate() {
            if link.id.trim().is_empty() {
                return Err(format!("links[{idx}].id must be non-empty"));
            }
            if !link_ids.insert(link.id.as_str()) {
                return Err(format!("links: duplicate link id '{}'", link.id));
            }
            if !station_ids.contains(link.from.as_str()) {
                return Err(format!(
                    "link '{}'.from references unknown station '{}'",
                    link.id, link.from
                ));
            }
            if !station_ids.contains(link.to.as_str()) {
                return Err(format!(
                    "link '{}'.to references unknown station '{}'",
                    link.id, link.to
                ));
            }
            if link.from == link.to {
                return Err(format!("link '{}' must connect two distinct stations", link.id));
            }
            if link.bps == 0 {
                return Err(format!("link '{}'.bps must be positive", link.id));
            }
            if let Some(min_b) = link.min_bps
                && min_b > link.bps
            {
                return Err(format!(
                    "link '{}'.min_bps ({min_b}) cannot exceed bps ({})",
                    link.id, link.bps
                ));
            }
            if !link.min_elevation_deg.is_finite()
                || !(-90.0..=90.0).contains(&link.min_elevation_deg)
            {
                return Err(format!(
                    "link '{}'.min_elevation_deg must be finite and in [-90, 90] (got {})",
                    link.id, link.min_elevation_deg
                ));
            }
            if let Some(max_r) = link.max_range_km
                && (!max_r.is_finite() || max_r <= 0.0)
            {
                return Err(format!(
                    "link '{}'.max_range_km must be finite and positive (got {})",
                    link.id, max_r
                ));
            }
            if let Some(ref_d) = link.reference_distance_km
                && (!ref_d.is_finite() || ref_d <= 0.0)
            {
                return Err(format!(
                    "link '{}'.reference_distance_km must be finite and positive (got {})",
                    link.id, ref_d
                ));
            }
        }

        let mut pop_ids: HashSet<&str> = HashSet::with_capacity(self.populations.len());
        for (idx, pop) in self.populations.iter().enumerate() {
            if pop.id.trim().is_empty() {
                return Err(format!("populations[{idx}].id must be non-empty"));
            }
            if !pop_ids.insert(pop.id.as_str()) {
                return Err(format!("populations: duplicate population id '{}'", pop.id));
            }
            if !station_ids.contains(pop.source_station.as_str()) {
                return Err(format!(
                    "population '{}'.source_station references unknown station '{}'",
                    pop.id, pop.source_station
                ));
            }
            if !station_ids.contains(pop.destination_station.as_str()) {
                return Err(format!(
                    "population '{}'.destination_station references unknown station '{}'",
                    pop.id, pop.destination_station
                ));
            }
            if pop.source_station == pop.destination_station {
                return Err(format!(
                    "population '{}' must use distinct source and destination stations",
                    pop.id
                ));
            }
            if !pop.write_fraction.is_finite() || !(0.0..=1.0).contains(&pop.write_fraction) {
                return Err(format!(
                    "population '{}'.write_fraction must be finite and in [0, 1] (got {})",
                    pop.id, pop.write_fraction
                ));
            }
            if !pop.cacheable_fraction.is_finite() || !(0.0..=1.0).contains(&pop.cacheable_fraction)
            {
                return Err(format!(
                    "population '{}'.cacheable_fraction must be finite and in [0, 1] (got {})",
                    pop.id, pop.cacheable_fraction
                ));
            }
            if pop.request_count > 0 {
                if pop.start_offset_s >= self.duration_s {
                    return Err(format!(
                        "population '{}'.start_offset_s ({}) must be < scenario.duration_s ({}) when request_count > 0",
                        pop.id, pop.start_offset_s, self.duration_s
                    ));
                }
                if pop.window_s == Some(0) {
                    return Err(format!(
                        "population '{}'.window_s must be positive when request_count > 0",
                        pop.id
                    ));
                }
            }
        }

        let mut outage_ids: HashSet<&str> = HashSet::with_capacity(self.outages.len());
        for (idx, outage) in self.outages.iter().enumerate() {
            if outage.id.trim().is_empty() {
                return Err(format!("outages[{idx}].id must be non-empty"));
            }
            if !outage_ids.insert(outage.id.as_str()) {
                return Err(format!("outages: duplicate outage id '{}'", outage.id));
            }
            if !link_ids.contains(outage.link_id.as_str()) {
                return Err(format!(
                    "outage '{}'.link_id references unknown link '{}'",
                    outage.id, outage.link_id
                ));
            }
            if !outage.start_s.is_finite() || outage.start_s < 0.0 {
                return Err(format!(
                    "outage '{}'.start_s must be finite and >= 0 (got {})",
                    outage.id, outage.start_s
                ));
            }
            if !outage.end_s.is_finite() || outage.end_s <= outage.start_s {
                return Err(format!(
                    "outage '{}'.end_s ({}) must be finite and greater than start_s ({})",
                    outage.id, outage.end_s, outage.start_s
                ));
            }
        }

        Ok(())
    }
}

fn validate_orbit_elements(orbit: &OrbitElements, prefix: &str) -> Result<(), String> {
    if !orbit.semi_major_axis_km.is_finite()
        || orbit.semi_major_axis_km < MIN_VALID_SEMI_MAJOR_AXIS_KM
    {
        return Err(format!(
            "{prefix}.semi_major_axis_km must be finite and >= {MIN_VALID_SEMI_MAJOR_AXIS_KM} km (got {})",
            orbit.semi_major_axis_km
        ));
    }
    if !orbit.eccentricity.is_finite()
        || orbit.eccentricity < 0.0
        || orbit.eccentricity >= 1.0
        || orbit.eccentricity > MAX_VALID_ECCENTRICITY
    {
        return Err(format!(
            "{prefix}.eccentricity must be finite and in [0, 1) (max {MAX_VALID_ECCENTRICITY}, got {})",
            orbit.eccentricity
        ));
    }
    if !orbit.inclination_deg.is_finite() || !(0.0..=180.0).contains(&orbit.inclination_deg) {
        return Err(format!(
            "{prefix}.inclination_deg must be finite and in [0, 180] (got {})",
            orbit.inclination_deg
        ));
    }
    for (field, val) in [
        ("raan_deg", orbit.raan_deg),
        ("arg_periapsis_deg", orbit.arg_periapsis_deg),
        ("mean_anomaly_deg", orbit.mean_anomaly_deg),
    ] {
        if !val.is_finite() {
            return Err(format!("{prefix}.{field} must be finite (got {val})"));
        }
    }
    if !orbit.mu_km3_s2.is_finite() || orbit.mu_km3_s2 < MIN_VALID_MU_KM3_S2 {
        return Err(format!(
            "{prefix}.mu_km3_s2 must be finite and positive (got {})",
            orbit.mu_km3_s2
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrajectorySeries {
    pub id: String,
    pub name: String,
    pub entity_type: String,
    pub parent: Option<String>,
    pub color: String,
    pub radius_km: f64,
    pub role: Option<String>,
    pub positions: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContactWindow {
    pub id: usize,
    pub link_id: String,
    pub from: String,
    pub to: String,
    pub start_us: u64,
    pub end_us: u64,
    pub bps: u64,
    pub light_us_start: u64,
    pub light_us_mid: u64,
    pub light_us_end: u64,
    pub distance_km_mid: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkDownInterval {
    pub link_id: String,
    pub from: String,
    pub to: String,
    pub start_us: u64,
    pub end_us: u64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HopTrace {
    pub phase: String,
    pub hop_index: usize,
    pub link_id: String,
    pub from: String,
    pub to: String,
    pub contact_id: usize,
    pub bytes: u64,
    pub bps: u64,
    pub ready_us: u64,
    pub tx_start_us: u64,
    pub tx_end_us: u64,
    pub arrival_us: u64,
    #[serde(default)]
    pub contact_wait_us: u64,
    pub queue_wait_us: u64,
    pub serialization_us: u64,
    pub light_us: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    Pending,
    Delivered,
    Dropped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DropReason {
    UnknownSource,
    UnknownDestination,
    DeadlineExceeded,
    ResponseExpiredInTransit,
    UnconfirmedWrite,
    HopLimit,
    PartitionNoLivePath,
    NoContactBeforeDeadline,
}

impl DropReason {
    pub fn as_str(self) -> &'static str {
        match self {
            DropReason::UnknownSource => "unknown_source",
            DropReason::UnknownDestination => "unknown_destination",
            DropReason::DeadlineExceeded => "deadline_exceeded",
            DropReason::ResponseExpiredInTransit => "response_expired_in_transit",
            DropReason::UnconfirmedWrite => "unconfirmed_write",
            DropReason::HopLimit => "hop_limit",
            DropReason::PartitionNoLivePath => "partition_no_live_path",
            DropReason::NoContactBeforeDeadline => "no_contact_before_deadline",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestTrace {
    pub id: u64,
    pub population_id: String,
    pub source: String,
    pub destination: String,
    pub object_key: String,
    pub is_write: bool,
    pub cacheable: bool,
    pub req_bytes: u64,
    pub resp_bytes: u64,
    pub created_us: u64,
    pub deadline_us: u64,
    pub completed_us: Option<u64>,
    pub latency_us: Option<u64>,
    pub status: RequestStatus,
    pub drop_reason: Option<DropReason>,
    pub cache_hit: bool,
    pub total_link_bytes: u64,
    #[serde(default)]
    pub total_contact_wait_us: u64,
    pub total_queue_wait_us: u64,
    pub total_light_us: u64,
    pub hops: Vec<HopTrace>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimEvent {
    pub seq: u64,
    pub time_us: u64,
    pub kind: String,
    pub req_id: u64,
    pub node: String,
    pub peer: Option<String>,
    pub link_id: Option<String>,
    pub bytes: Option<u64>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueSample {
    pub time_us: u64,
    pub link_id: String,
    pub from: String,
    pub to: String,
    pub backlog_us: u64,
    pub bytes_sent_cum: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CdfPoint {
    pub latency_s: f64,
    pub fraction: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicySummary {
    pub policy: String,
    pub total_requests: usize,
    pub delivered: usize,
    pub cache_hits: usize,
    pub dropped: usize,
    pub delivery_rate: f64,
    pub within_1s_rate: f64,
    pub within_60s_rate: f64,
    pub within_3600s_rate: f64,
    pub within_86400s_rate: f64,
    pub conditional_p50_s: Option<f64>,
    pub conditional_p95_s: Option<f64>,
    pub conditional_mean_s: Option<f64>,
    pub total_link_bytes: u64,
    #[serde(default)]
    pub mean_contact_wait_s: f64,
    pub mean_queue_wait_s: f64,
    pub max_queue_backlog_s: f64,
    pub cdf: Vec<CdfPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyRunResult {
    pub policy: String,
    pub summary: PolicySummary,
    pub requests: Vec<RequestTrace>,
    pub events: Vec<SimEvent>,
    pub queue_samples: Vec<QueueSample>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulationOutput {
    pub scenario: Scenario,
    pub duration_us: u64,
    pub sample_times_us: Vec<u64>,
    pub trajectories: Vec<TrajectorySeries>,
    pub contacts: Vec<ContactWindow>,
    pub down_intervals: Vec<LinkDownInterval>,
    pub policies: Vec<PolicyRunResult>,
}
