//! Keplerian propagation, coordinate vectors, line-of-sight checks, and light-time conversion.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::fmt;
use std::ops::{Add, Sub};

use crate::orbit::schema::{BodySpec, OrbitElements, Scenario, StationPlacement, StationSpec};
use crate::sim_common::US_PER_SEC;

pub const C_KM_PER_S: f64 = 299_792.458;

const TWO_PI: f64 = 2.0 * PI;
const KEPLER_MAX_ITERATIONS: usize = 40;
const KEPLER_TOLERANCE_RAD: f64 = 1e-13;
const HIGH_ECCENTRICITY_THRESHOLD: f64 = 0.8;
const MAX_ECCENTRICITY: f64 = 0.999_999;
const MIN_SEMI_MAJOR_AXIS_KM: f64 = 1.0;
const MIN_MU_KM3_S2: f64 = 1e-9;
const MIN_RADIUS_KM: f64 = 1e-9;
const MAX_HIERARCHY_DEPTH: usize = 16;
const SPIN_RATE_EPS: f64 = 1e-6;
const NORMAL_NORM_EPS: f64 = 1e-9;
const DISTANCE_EPS_KM: f64 = 1e-6;
const SEGMENT_EPS_SQ: f64 = 1e-12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LosBlockReason {
    RangeExceeded,
    Horizon(String),
    Occluded(String),
}

impl fmt::Display for LosBlockReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LosBlockReason::RangeExceeded => f.write_str("range_exceeded"),
            LosBlockReason::Horizon(body) => write!(f, "horizon:{body}"),
            LosBlockReason::Occluded(body) => write!(f, "occluded:{body}"),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Add for Vec3 {
    type Output = Self;

    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl Sub for Vec3 {
    type Output = Self;

    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3 { x: 0.0, y: 0.0, z: 0.0 };

    pub fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    pub fn scale(self, s: f64) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    pub fn dot(self, o: Self) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub fn norm_sq(self) -> f64 {
        self.dot(self)
    }

    pub fn norm(self) -> f64 {
        self.norm_sq().sqrt()
    }

    pub fn to_array(self) -> [f64; 3] {
        [self.x, self.y, self.z]
    }
}

/// Solve Kepler's equation M = E - e * sin(E) for eccentric anomaly E (radians).
pub fn solve_kepler(mean_anomaly_rad: f64, ecc: f64) -> f64 {
    let m = mean_anomaly_rad.rem_euclid(TWO_PI);
    let e = ecc.clamp(0.0, MAX_ECCENTRICITY);
    let mut ea = if e < HIGH_ECCENTRICITY_THRESHOLD { m } else { PI };
    for _ in 0..KEPLER_MAX_ITERATIONS {
        let f = ea - e * ea.sin() - m;
        let fp = 1.0 - e * ea.cos();
        let delta = f / fp;
        ea -= delta;
        if delta.abs() < KEPLER_TOLERANCE_RAD {
            break;
        }
    }
    ea
}

/// Propagate Keplerian elements to relative inertial position (km) and velocity (km/s) at t_s seconds after epoch.
pub fn propagate_orbit(orbit: &OrbitElements, t_s: f64) -> (Vec3, Vec3) {
    let a = orbit.semi_major_axis_km.max(MIN_SEMI_MAJOR_AXIS_KM);
    let e = orbit.eccentricity.clamp(0.0, MAX_ECCENTRICITY);
    let mu = orbit.mu_km3_s2.max(MIN_MU_KM3_S2);

    let n = (mu / (a * a * a)).sqrt();
    let m0 = orbit.mean_anomaly_deg.to_radians();
    let m = m0 + n * t_s;
    let ea = solve_kepler(m, e);

    let cos_e = ea.cos();
    let sin_e = ea.sin();
    let sqrt_1_e2 = (1.0 - e * e).sqrt();

    let xp = a * (cos_e - e);
    let yp = a * sqrt_1_e2 * sin_e;

    let r = (a * (1.0 - e * cos_e)).max(MIN_RADIUS_KM);
    let v_factor = (mu * a).sqrt() / r;
    let vxp = -v_factor * sin_e;
    let vyp = v_factor * sqrt_1_e2 * cos_e;

    let inc = orbit.inclination_deg.to_radians();
    let raan = orbit.raan_deg.to_radians();
    let argp = orbit.arg_periapsis_deg.to_radians();

    let (si, ci) = inc.sin_cos();
    let (so, co) = raan.sin_cos();
    let (sw, cw) = argp.sin_cos();

    let px = co * cw - so * sw * ci;
    let py = so * cw + co * sw * ci;
    let pz = sw * si;

    let qx = -co * sw - so * cw * ci;
    let qy = -so * sw + co * cw * ci;
    let qz = cw * si;

    let pos = Vec3::new(xp * px + yp * qx, xp * py + yp * qy, xp * pz + yp * qz);
    let vel = Vec3::new(vxp * px + vyp * qx, vxp * py + vyp * qy, vxp * pz + vyp * qz);
    (pos, vel)
}

#[derive(Debug, Clone)]
pub struct StationState {
    pub pos: Vec3,
    pub surface_body: Option<String>,
    pub surface_normal: Option<Vec3>,
}

#[derive(Debug, Clone)]
pub struct SystemSnapshot {
    pub body_positions: HashMap<String, Vec3>,
    pub station_states: HashMap<String, StationState>,
}

pub struct EphemerisModel<'a> {
    pub scenario: &'a Scenario,
    body_map: HashMap<String, &'a BodySpec>,
    station_map: HashMap<String, &'a StationSpec>,
}

impl<'a> EphemerisModel<'a> {
    pub fn new(scenario: &'a Scenario) -> Self {
        let mut body_map = HashMap::new();
        for b in &scenario.bodies {
            body_map.insert(b.id.clone(), b);
        }
        let mut station_map = HashMap::new();
        for st in &scenario.stations {
            station_map.insert(st.id.clone(), st);
        }
        Self { scenario, body_map, station_map }
    }

    pub fn body_pos(
        &self,
        body_id: &str,
        t_s: f64,
        cache: &mut HashMap<String, Vec3>,
        depth: usize,
    ) -> Result<Vec3, String> {
        if let Some(&p) = cache.get(body_id) {
            return Ok(p);
        }
        if depth > MAX_HIERARCHY_DEPTH {
            return Err(format!(
                "body hierarchy depth exceeds {MAX_HIERARCHY_DEPTH} at '{body_id}'"
            ));
        }
        let Some(body) = self.body_map.get(body_id) else {
            return Err(format!("unknown body: {body_id}"));
        };
        let parent_pos = match &body.parent {
            Some(pid) => self.body_pos(pid, t_s, cache, depth + 1)?,
            None => Vec3::ZERO,
        };
        let rel = match &body.orbit {
            Some(orb) => propagate_orbit(orb, t_s).0,
            None => Vec3::ZERO,
        };
        let pos = parent_pos.add(rel);
        cache.insert(body_id.to_string(), pos);
        Ok(pos)
    }

    pub fn station_state(
        &self,
        station_id: &str,
        t_s: f64,
        body_cache: &mut HashMap<String, Vec3>,
    ) -> Result<StationState, String> {
        let Some(st) = self.station_map.get(station_id) else {
            return Err(format!("unknown station: {station_id}"));
        };
        match &st.placement {
            StationPlacement::Surface { body, lat_deg, lon_deg, alt_km } => {
                let bpos = self.body_pos(body, t_s, body_cache, 0)?;
                let Some(body_spec) = self.body_map.get(body.as_str()) else {
                    return Err(format!("unknown body: {body}"));
                };
                let (radius, rot_p, pm_deg, obliq_deg) = (
                    body_spec.radius_km,
                    body_spec.rotation_period_s,
                    body_spec.prime_meridian_deg,
                    body_spec.obliquity_deg,
                );
                let spin_rad = if rot_p.abs() > SPIN_RATE_EPS { TWO_PI * t_s / rot_p } else { 0.0 };
                let lon = lon_deg.to_radians() + pm_deg.to_radians() + spin_rad;
                let lat = lat_deg.to_radians();
                let r = radius + *alt_km;

                let local_x = r * lat.cos() * lon.cos();
                let local_y = r * lat.cos() * lon.sin();
                let local_z = r * lat.sin();

                let ob = obliq_deg.to_radians();
                let (so, co) = ob.sin_cos();
                // Equatorial-to-ecliptic component transform R_x(-ob) (Hipparcos vol. 1 sec. 1.5):
                // maps Earth's north pole (0, 0, +1) to (0, +sin(ob), +cos(ob)) in ecliptic J2000.
                let rot_local =
                    Vec3::new(local_x, local_y * co + local_z * so, -local_y * so + local_z * co);
                let norm_len = rot_local.norm();
                let normal = if norm_len > NORMAL_NORM_EPS {
                    Some(rot_local.scale(1.0 / norm_len))
                } else {
                    None
                };

                Ok(StationState {
                    pos: bpos.add(rot_local),
                    surface_body: Some(body.clone()),
                    surface_normal: normal,
                })
            }
            StationPlacement::Orbit { parent, orbit } => {
                let ppos = self.body_pos(parent, t_s, body_cache, 0)?;
                let (rel, _) = propagate_orbit(orbit, t_s);
                Ok(StationState { pos: ppos.add(rel), surface_body: None, surface_normal: None })
            }
        }
    }

    pub fn snapshot(&self, t_s: f64) -> Result<SystemSnapshot, String> {
        let mut body_positions = HashMap::with_capacity(self.scenario.bodies.len());
        for b in &self.scenario.bodies {
            self.body_pos(&b.id, t_s, &mut body_positions, 0)?;
        }
        let mut station_states = HashMap::with_capacity(self.scenario.stations.len());
        for st in &self.scenario.stations {
            let state = self.station_state(&st.id, t_s, &mut body_positions)?;
            station_states.insert(st.id.clone(), state);
        }
        Ok(SystemSnapshot { body_positions, station_states })
    }

    /// Evaluate line-of-sight geometry between two stations at time t_s.
    /// Returns `(distance_km, light_us, Option<blocking_reason>)` or an error for unknown IDs.
    pub fn evaluate_los(
        &self,
        from_id: &str,
        to_id: &str,
        t_s: f64,
        max_range_km: Option<f64>,
        min_elevation_deg: f64,
    ) -> Result<(f64, u64, Option<LosBlockReason>), String> {
        let mut body_cache = HashMap::with_capacity(self.scenario.bodies.len());
        let st_a = self.station_state(from_id, t_s, &mut body_cache)?;
        let st_b = self.station_state(to_id, t_s, &mut body_cache)?;

        let diff = st_b.pos.sub(st_a.pos);
        let dist_km = diff.norm();
        let light_us = distance_to_light_us(dist_km);

        if let Some(max_r) = max_range_km
            && dist_km > max_r
        {
            return Ok((dist_km, light_us, Some(LosBlockReason::RangeExceeded)));
        }

        if dist_km > DISTANCE_EPS_KM {
            let min_sin = min_elevation_deg.to_radians().sin();
            if let Some(na) = st_a.surface_normal {
                let sin_el = diff.dot(na) / dist_km;
                if sin_el < min_sin {
                    let bname = st_a.surface_body.as_deref().unwrap_or("surface");
                    return Ok((
                        dist_km,
                        light_us,
                        Some(LosBlockReason::Horizon(bname.to_string())),
                    ));
                }
            }
            if let Some(nb) = st_b.surface_normal {
                let sin_el = diff.scale(-1.0).dot(nb) / dist_km;
                if sin_el < min_sin {
                    let bname = st_b.surface_body.as_deref().unwrap_or("surface");
                    return Ok((
                        dist_km,
                        light_us,
                        Some(LosBlockReason::Horizon(bname.to_string())),
                    ));
                }
            }
        }

        // Ray-sphere occlusion against all celestial bodies
        for body in &self.scenario.bodies {
            let occ_r = body.occult_radius_km.unwrap_or(body.radius_km);
            if occ_r <= 0.0 {
                continue;
            }
            // Surface stations on this body are already checked by the horizon elevation mask
            if st_a.surface_body.as_deref() == Some(body.id.as_str())
                || st_b.surface_body.as_deref() == Some(body.id.as_str())
            {
                continue;
            }
            let center = self.body_pos(&body.id, t_s, &mut body_cache, 0)?;
            if segment_intersects_sphere(st_a.pos, st_b.pos, center, occ_r) {
                return Ok((dist_km, light_us, Some(LosBlockReason::Occluded(body.id.clone()))));
            }
        }

        Ok((dist_km, light_us, None))
    }
}

pub fn distance_to_light_us(distance_km: f64) -> u64 {
    if distance_km <= 0.0 {
        return 0;
    }
    let us = (distance_km / C_KM_PER_S * US_PER_SEC as f64).round() as u64;
    us.max(1)
}

/// Exact segment-sphere intersection test (returns true if segment [a, b] enters sphere (c, r)).
pub fn segment_intersects_sphere(a: Vec3, b: Vec3, center: Vec3, radius: f64) -> bool {
    let ab = b.sub(a);
    let ab_len_sq = ab.norm_sq();
    if ab_len_sq < SEGMENT_EPS_SQ {
        return a.sub(center).norm_sq() < radius * radius;
    }
    let t = (center.sub(a).dot(ab) / ab_len_sq).clamp(0.0, 1.0);
    let closest = a.add(ab.scale(t));
    closest.sub(center).norm_sq() < radius * radius
}
