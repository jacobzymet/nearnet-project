//! Shared builders for orbit simulator tests.

pub(crate) use crate::orbit::fixtures::{
    surface_station, two_station_scenario as make_two_station_scenario,
};
pub(crate) use crate::orbit::kepler::C_KM_PER_S as C_KM_PER_S_TEST;
pub(crate) use crate::orbit::sim::workload::WorkloadRequest;

pub(crate) fn make_req(id: u64) -> WorkloadRequest {
    WorkloadRequest {
        id,
        population_id: "p1".to_string(),
        source: "A".to_string(),
        destination: "B".to_string(),
        created_us: 0,
        deadline_us: 60_000_000,
        req_bytes: 100,
        resp_bytes: 1_000,
        is_write: false,
        cacheable: true,
        object_key: "p1:obj-0".to_string(),
        ttl_us: 60_000_000,
        authority_proc_us: 5_000,
    }
}
