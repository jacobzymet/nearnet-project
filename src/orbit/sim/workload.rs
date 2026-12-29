//! Deterministic seeded request workload generation for orbital scenarios.

use std::collections::HashMap;

use crate::orbit::schema::Scenario;
use crate::orbit::sim::Rng64;
use crate::sim_common::{SEED_SALT_GOLDEN, SPLITMIX_MUL_1, US_PER_SEC};

const POPULATION_ID_HASH_MUL: u64 = 0x0000_0100_0000_01b3;
const AUTHORITY_PROC_US: u64 = 5_000;

fn derive_population_seed(scenario_seed: u64, pop_id: &str, dup_occurrence: usize) -> u64 {
    let mut h =
        scenario_seed ^ SEED_SALT_GOLDEN ^ ((dup_occurrence as u64).wrapping_mul(SPLITMIX_MUL_1));
    for &b in pop_id.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(POPULATION_ID_HASH_MUL);
    }
    h
}

pub(crate) fn is_one_way_telemetry(req: &WorkloadRequest) -> bool {
    !req.is_write && req.resp_bytes == 0
}

#[derive(Debug, Clone)]
pub struct WorkloadRequest {
    pub id: u64,
    pub population_id: String,
    pub source: String,
    pub destination: String,
    pub created_us: u64,
    pub deadline_us: u64,
    pub req_bytes: u64,
    pub resp_bytes: u64,
    pub is_write: bool,
    pub cacheable: bool,
    pub object_key: String,
    pub ttl_us: u64,
    pub authority_proc_us: u64,
}

pub fn generate_workload(scenario: &Scenario) -> Result<Vec<WorkloadRequest>, String> {
    let mut out = Vec::new();
    let duration_us = scenario.duration_s.saturating_mul(US_PER_SEC);
    let mut next_id = 1u64;
    let mut id_counts: HashMap<String, usize> = HashMap::new();

    for pop in &scenario.populations {
        let count = pop.request_count as usize;
        let occ = id_counts.entry(pop.id.clone()).or_insert(0);
        let dup_occurrence = *occ;
        *occ += 1;
        if count == 0 {
            continue;
        }
        if pop.start_offset_s >= scenario.duration_s {
            return Err(format!(
                "population '{}'.start_offset_s ({}) must be < scenario.duration_s ({}) when request_count > 0",
                pop.id, pop.start_offset_s, scenario.duration_s
            ));
        }
        let remaining_s = scenario.duration_s - pop.start_offset_s;
        let win_s = match pop.window_s {
            Some(0) => {
                return Err(format!(
                    "population '{}'.window_s must be positive when request_count > 0",
                    pop.id
                ));
            }
            Some(w) => w.min(remaining_s),
            None => remaining_s,
        };
        let mut pop_rng =
            Rng64::new(derive_population_seed(scenario.seed, &pop.id, dup_occurrence));
        let start_us = pop.start_offset_s.saturating_mul(US_PER_SEC);
        let win_us = win_s.saturating_mul(US_PER_SEC).min(duration_us - start_us);

        for i in 0..count {
            // Draw all uniform variates unconditionally so catalog_size / fraction edits
            // never perturb arrival times or other populations.
            let u_jitter = pop_rng.next_f64();
            let u_write = pop_rng.next_f64();
            let u_cacheable = pop_rng.next_f64();
            let obj_idx = pop_rng.sample_zipf(pop.catalog_size.max(1));

            // Stratified + jittered arrival times so requests cover the whole window evenly
            let slot_us = win_us / (count as u64).max(1);
            let jitter = if slot_us > 1 { (u_jitter * (slot_us as f64 * 0.85)) as u64 } else { 0 };
            let created_us =
                (start_us + (i as u64) * slot_us + jitter).min(duration_us.saturating_sub(1));
            let is_write = u_write < pop.write_fraction.clamp(0.0, 1.0);
            let cacheable = !is_write
                && pop.resp_bytes > 0
                && (u_cacheable < pop.cacheable_fraction.clamp(0.0, 1.0));
            let object_key = format!("{}:obj-{}", pop.id, obj_idx);

            out.push(WorkloadRequest {
                id: next_id,
                population_id: pop.id.clone(),
                source: pop.source_station.clone(),
                destination: pop.destination_station.clone(),
                created_us,
                deadline_us: created_us.saturating_add(pop.deadline_s.saturating_mul(US_PER_SEC)),
                req_bytes: pop.req_bytes.max(1),
                resp_bytes: pop.resp_bytes,
                is_write,
                cacheable,
                object_key,
                ttl_us: pop.ttl_s.saturating_mul(US_PER_SEC),
                authority_proc_us: AUTHORITY_PROC_US,
            });
            next_id += 1;
        }
    }

    out.sort_by_key(|r| (r.created_us, r.id));
    for (idx, req) in out.iter_mut().enumerate() {
        req.id = (idx + 1) as u64;
    }
    Ok(out)
}
