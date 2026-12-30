//! Deterministic discrete-event orbital routing simulator.
//!
//! Workloads are generated once from the scenario seed, then simulated against
//! contact windows with exact microsecond arrival arithmetic and no wall-clock reads.

pub(crate) mod cache;
pub(crate) mod engine;
pub(crate) mod router;
pub(crate) mod workload;

use crate::orbit::contacts::build_contact_plan;
use crate::orbit::kepler::EphemerisModel;
use crate::orbit::sampling::sample_scenario_positions;
use crate::orbit::schema::{
    CdfPoint, PolicySummary, RequestTrace, Scenario, SimulationOutput, TrajectorySeries,
};
use crate::orbit::sim::engine::simulate_policy;
use crate::sim_common::{SPLITMIX_GAMMA, US_PER_SEC, next_splitmix64, u01};

pub(crate) use router::{
    RoutingContext, cgr_earliest_arrival, contact_light_us_at, direct_earliest_arrival,
    earliest_edge_tx,
};
pub(crate) use workload::generate_workload;

pub const ALL_POLICIES: [&str; 4] = ["direct", "static_dtn", "cgr", "cache_cgr"];

const TRAJECTORY_MIN_SAMPLES: usize = 16;
const TRAJECTORY_MAX_SAMPLES: usize = 720;
const CDF_MIN_LATENCY_S: f64 = 0.001;
const CDF_MAX_LATENCY_S: f64 = 86_400.0;
const P95_FRACTION: f64 = 0.95;
const MICROS_PER_SEC_F64: f64 = US_PER_SEC as f64;

/// Deterministic SplitMix64 PRNG for 100% reproducible workloads with zero external dependencies.
#[derive(Debug, Clone)]
pub struct Rng64 {
    state: u64,
}

impl Rng64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed.wrapping_add(SPLITMIX_GAMMA) }
    }

    pub fn next_u64(&mut self) -> u64 {
        next_splitmix64(&mut self.state)
    }

    pub fn next_f64(&mut self) -> f64 {
        u01(self.next_u64())
    }

    pub fn sample_zipf(&mut self, n: u32) -> u32 {
        let u = self.next_f64();
        Self::zipf_from_unit(n, u)
    }

    fn zipf_from_unit(n: u32, u: f64) -> u32 {
        if n <= 1 {
            return 0;
        }
        // Harmonic weights w_k = 1 / (k + 1)^0.9
        let mut total = 0.0;
        for k in 0..n {
            total += 1.0 / ((k + 1) as f64).powf(0.9);
        }
        let target = u * total;
        let mut acc = 0.0;
        for k in 0..n {
            acc += 1.0 / ((k + 1) as f64).powf(0.9);
            if acc >= target {
                return k;
            }
        }
        n - 1
    }
}

pub(crate) const LOCAL_CACHE_READ_US: u64 = 1_000;

pub(crate) fn summarize_policy(
    policy: &str,
    traces: &[RequestTrace],
    max_backlog_us: u64,
) -> PolicySummary {
    let total = traces.len();
    let mut delivered_lat_s: Vec<f64> = Vec::new();
    let mut cache_hits = 0usize;
    let mut total_link_bytes = 0u64;
    let mut total_contact_wait_us = 0u64;
    let mut total_queue_wait_us = 0u64;
    let mut within_1s = 0usize;
    let mut within_60s = 0usize;
    let mut within_3600s = 0usize;
    let mut within_86400s = 0usize;

    for t in traces {
        total_link_bytes = total_link_bytes.saturating_add(t.total_link_bytes);
        total_contact_wait_us = total_contact_wait_us.saturating_add(t.total_contact_wait_us);
        total_queue_wait_us = total_queue_wait_us.saturating_add(t.total_queue_wait_us);
        if t.cache_hit {
            cache_hits += 1;
        }
        if let Some(lat_us) = t.latency_us {
            let lat_s = lat_us as f64 / MICROS_PER_SEC_F64;
            delivered_lat_s.push(lat_s);
            if lat_s <= 1.0 {
                within_1s += 1;
            }
            if lat_s <= 60.0 {
                within_60s += 1;
            }
            if lat_s <= 3600.0 {
                within_3600s += 1;
            }
            if lat_s <= 86400.0 {
                within_86400s += 1;
            }
        }
    }

    delivered_lat_s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let delivered = delivered_lat_s.len();
    let dropped = total.saturating_sub(delivered);
    let denom = total.max(1) as f64;

    let conditional_p50_s = if delivered > 0 {
        // Use the same empirical inverse CDF as p95 and the regional study.
        Some(delivered_lat_s[(delivered - 1) / 2])
    } else {
        None
    };
    let conditional_p95_s = if delivered > 0 {
        let idx = ((delivered as f64 * P95_FRACTION).ceil() as usize)
            .saturating_sub(1)
            .min(delivered - 1);
        Some(delivered_lat_s[idx])
    } else {
        None
    };
    let conditional_mean_s = if delivered > 0 {
        Some(delivered_lat_s.iter().sum::<f64>() / delivered as f64)
    } else {
        None
    };

    // Build exact empirical CDF over all scheduled requests (dropped requests = infinity -> plateau < 1.0)
    // anchored at [CDF_MIN_LATENCY_S, CDF_MAX_LATENCY_S] with steps at each distinct delivered latency.
    let mut cdf = Vec::new();
    let initial_count = delivered_lat_s.iter().filter(|&&v| v <= CDF_MIN_LATENCY_S).count();
    cdf.push(CdfPoint { latency_s: CDF_MIN_LATENCY_S, fraction: initial_count as f64 / denom });
    let mut idx = initial_count;
    while idx < delivered_lat_s.len() {
        let lat = delivered_lat_s[idx];
        while idx + 1 < delivered_lat_s.len() && delivered_lat_s[idx + 1] == lat {
            idx += 1;
        }
        cdf.push(CdfPoint { latency_s: lat, fraction: (idx + 1) as f64 / denom });
        idx += 1;
    }
    if cdf.last().is_none_or(|last| last.latency_s < CDF_MAX_LATENCY_S) {
        cdf.push(CdfPoint { latency_s: CDF_MAX_LATENCY_S, fraction: delivered as f64 / denom });
    }

    PolicySummary {
        policy: policy.to_string(),
        total_requests: total,
        delivered,
        cache_hits,
        dropped,
        delivery_rate: delivered as f64 / denom,
        within_1s_rate: within_1s as f64 / denom,
        within_60s_rate: within_60s as f64 / denom,
        within_3600s_rate: within_3600s as f64 / denom,
        within_86400s_rate: within_86400s as f64 / denom,
        conditional_p50_s,
        conditional_p95_s,
        conditional_mean_s,
        total_link_bytes,
        mean_contact_wait_s: (total_contact_wait_us as f64 / MICROS_PER_SEC_F64) / denom,
        mean_queue_wait_s: (total_queue_wait_us as f64 / MICROS_PER_SEC_F64) / denom,
        max_queue_backlog_s: max_backlog_us as f64 / MICROS_PER_SEC_F64,
        cdf,
    }
}

pub fn run_simulation(
    raw_scenario: &Scenario,
    policy_filter: Option<&str>,
) -> Result<SimulationOutput, String> {
    if let Some(policy) = policy_filter
        && policy != "all"
        && !ALL_POLICIES.contains(&policy)
    {
        return Err(format!("unknown orbit policy: {policy}"));
    }
    let scenario = raw_scenario.apply_edits_validated()?;
    let duration_us = scenario
        .duration_s
        .checked_mul(US_PER_SEC)
        .ok_or("duration exceeds microsecond clock range")?;
    let ephem = EphemerisModel::new(&scenario);

    // Sample trajectories for 3D/2D rendering
    let num_samples =
        scenario.trajectory_samples.clamp(TRAJECTORY_MIN_SAMPLES, TRAJECTORY_MAX_SAMPLES);
    let mut sample_times_us = Vec::with_capacity(num_samples);
    for i in 0..num_samples {
        let t = (duration_us as f64 * i as f64 / (num_samples - 1) as f64).round() as u64;
        sample_times_us.push(t);
    }

    let mut body_trajs: Vec<Vec<[f64; 3]>> =
        vec![Vec::with_capacity(num_samples); scenario.bodies.len()];
    let mut station_trajs: Vec<Vec<[f64; 3]>> =
        vec![Vec::with_capacity(num_samples); scenario.stations.len()];

    for &t_us in &sample_times_us {
        let sample =
            sample_scenario_positions(&ephem, &scenario, t_us as f64 / MICROS_PER_SEC_F64)?;
        for (i, pos) in sample.bodies.into_iter().enumerate() {
            body_trajs[i].push(pos);
        }
        for (i, pos) in sample.stations.into_iter().enumerate() {
            station_trajs[i].push(pos);
        }
    }

    let mut trajectories = Vec::with_capacity(scenario.bodies.len() + scenario.stations.len());
    for (i, b) in scenario.bodies.iter().enumerate() {
        trajectories.push(TrajectorySeries {
            id: b.id.clone(),
            name: b.name.clone(),
            entity_type: "body".to_string(),
            parent: b.parent.clone(),
            color: b.color.clone(),
            radius_km: b.radius_km,
            role: None,
            positions: body_trajs[i].clone(),
        });
    }
    for (i, st) in scenario.stations.iter().enumerate() {
        let parent = match &st.placement {
            crate::orbit::schema::StationPlacement::Surface { body, .. } => Some(body.clone()),
            crate::orbit::schema::StationPlacement::Orbit { parent, .. } => Some(parent.clone()),
        };
        trajectories.push(TrajectorySeries {
            id: st.id.clone(),
            name: st.name.clone(),
            entity_type: "station".to_string(),
            parent,
            color: st.color.clone(),
            radius_km: 0.0,
            role: Some(st.role.clone()),
            positions: station_trajs[i].clone(),
        });
    }

    let (directed, contacts, down_intervals) = build_contact_plan(&scenario, &ephem)?;
    let workload = generate_workload(&scenario)?;

    let selected_policies: Vec<&str> = match policy_filter {
        Some("all") | None => ALL_POLICIES.to_vec(),
        Some(p) => ALL_POLICIES.iter().copied().filter(|&x| x == p).collect(),
    };

    let policies = selected_policies
        .into_iter()
        .map(|p| simulate_policy(p, &scenario, &directed, &contacts, &workload))
        .collect();

    Ok(SimulationOutput {
        scenario,
        duration_us,
        sample_times_us,
        trajectories,
        contacts,
        down_intervals,
        policies,
    })
}

#[cfg(test)]
mod tests;
