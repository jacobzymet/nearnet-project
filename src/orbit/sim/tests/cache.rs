//! Cache freshness, scope isolation, and invalidation tests.

use super::common::{C_KM_PER_S_TEST, WorkloadRequest, make_req, make_two_station_scenario};
use crate::orbit::contacts::build_contact_plan;
use crate::orbit::fixtures::{direct_link, origin_body, surface_station};
use crate::orbit::kepler::EphemerisModel;
use crate::orbit::schema::{DropReason, OutageSpec, PopulationSpec, RequestStatus, Scenario};
use crate::orbit::sim::engine::simulate_policy;
use crate::orbit::sim::{ALL_POLICIES, generate_workload};

#[test]
fn local_cache_enforces_expiry_at_read_completion() {
    let scenario = make_two_station_scenario(1.0, 10_000_000, true, 120, vec![], vec![]);
    let ephem = EphemerisModel::new(&scenario);
    let (directed, contacts, _) = build_contact_plan(&scenario, &ephem).unwrap();

    // R1 populates cache:
    // req arrives at B around 1_000_080 us, AuthorityDone around 1_005_080 us.
    // ttl = 5_000_000 us -> expires around 6_005_080 us.
    // Response arrives back at A around 2_005_880 us.
    let r1 = WorkloadRequest { ttl_us: 5_000_000, ..make_req(1) };
    let probe =
        simulate_policy("cache_cgr", &scenario, &directed, &contacts, std::slice::from_ref(&r1));
    assert_eq!(probe.requests[0].status, RequestStatus::Delivered);
    let auth_gen_us = probe
        .events
        .iter()
        .find(|e| e.req_id == 1 && e.kind == "authority_processed")
        .unwrap()
        .time_us;
    let expires_us = auth_gen_us + 5_000_000;

    // Local reads take 1 ms. Only a read completed strictly before expiry may hit.
    for (id, lead_us) in [(2, 1_500), (3, 1_000), (4, 500)] {
        let next = WorkloadRequest { id, created_us: expires_us - lead_us, ..r1.clone() };
        let result =
            simulate_policy("cache_cgr", &scenario, &directed, &contacts, &[r1.clone(), next]);
        let read = &result.requests[1];
        if lead_us > 1_000 {
            assert!(read.cache_hit);
            assert_eq!(read.completed_us, Some(expires_us - 500));
        } else {
            assert!(!read.cache_hit, "a read started {lead_us} us before expiry must miss");
            assert!(!read.hops.is_empty());
        }
    }
}

#[test]
fn cache_ages_from_source_response_generation_not_receipt() {
    // 10s one-way light time, 15s TTL:
    // R1 generated at ~10.005s -> expires ~25.005s; received at A at ~20.006s.
    // If erroneously aged from receipt, it would look fresh until ~35.006s!
    let scenario = make_two_station_scenario(10.0, 10_000_000, true, 120, vec![], vec![]);
    let ephem = EphemerisModel::new(&scenario);
    let (directed, contacts, _) = build_contact_plan(&scenario, &ephem).unwrap();

    let r1 = WorkloadRequest { deadline_us: 100_000_000, ttl_us: 15_000_000, ..make_req(1) };
    // 22.001s < ~25.005s -> HIT
    let r2_still_fresh = WorkloadRequest {
        created_us: 22_000_000,
        deadline_us: 100_000_000,
        ttl_us: 15_000_000,
        ..make_req(2)
    };
    // 26.001s > ~25.005s (but < receipt 20s + 15s = 35s) -> MISS!
    let r3_expired_from_gen = WorkloadRequest {
        created_us: 26_000_000,
        deadline_us: 100_000_000,
        ttl_us: 15_000_000,
        ..make_req(3)
    };

    let res = simulate_policy(
        "cache_cgr",
        &scenario,
        &directed,
        &contacts,
        &[r1, r2_still_fresh, r3_expired_from_gen],
    );
    assert_eq!(res.requests[0].status, RequestStatus::Delivered);
    assert!(!res.requests[0].cache_hit);
    assert_eq!(res.requests[1].status, RequestStatus::Delivered);
    assert!(res.requests[1].cache_hit);
    assert_eq!(res.requests[2].status, RequestStatus::Delivered);
    assert!(
        !res.requests[2].cache_hit,
        "must expire based on authority generation time (~25s), not receipt (~35s)"
    );
}

#[test]
fn expiry_during_propagation_never_counts_as_local_or_remote_success() {
    // Case A: 10s one-way light time > 8s TTL -> response always expires in flight
    let scenario = make_two_station_scenario(10.0, 10_000_000, true, 120, vec![], vec![]);
    let ephem = EphemerisModel::new(&scenario);
    let (directed, contacts, _) = build_contact_plan(&scenario, &ephem).unwrap();

    let r1 = WorkloadRequest { deadline_us: 100_000_000, ttl_us: 8_000_000, ..make_req(1) };
    let r2 = WorkloadRequest {
        created_us: 25_000_000,
        deadline_us: 100_000_000,
        ttl_us: 8_000_000,
        ..make_req(2)
    };

    for policy in ALL_POLICIES {
        let res =
            simulate_policy(policy, &scenario, &directed, &contacts, &[r1.clone(), r2.clone()]);
        assert_eq!(
            res.summary.delivered, 0,
            "policy {} must not count expired-in-transit responses as delivered",
            policy
        );
        assert_eq!(res.summary.cache_hits, 0);
        for t in &res.requests {
            assert_eq!(t.status, RequestStatus::Dropped);
            assert_eq!(t.drop_reason, Some(DropReason::ResponseExpiredInTransit));
            assert_eq!(t.completed_us, None);
            assert_eq!(t.latency_us, None);
            assert!(!t.cache_hit);
        }
    }

    // Case B: 1s light time, 10s TTL, but custody wait during scheduled outage [1.001s, 20s]
    // delays the return response past TTL -> must expire in transit and never succeed or cache.
    let outage_scenario_ret = make_two_station_scenario(
        1.0,
        10_000_000,
        true,
        120,
        vec![OutageSpec {
            id: "o1".to_string(),
            link_id: "AB".to_string(),
            start_s: 1.001,
            end_s: 20.0,
            reason: "scheduled_blackout".to_string(),
        }],
        vec![],
    );
    let ephem_ret = EphemerisModel::new(&outage_scenario_ret);
    let (directed_ret, contacts_ret, _) =
        build_contact_plan(&outage_scenario_ret, &ephem_ret).unwrap();
    let rc0 = WorkloadRequest { deadline_us: 100_000_000, ttl_us: 10_000_000, ..make_req(1) };

    for policy in ["cgr", "cache_cgr"] {
        let res = simulate_policy(
            policy,
            &outage_scenario_ret,
            &directed_ret,
            &contacts_ret,
            std::slice::from_ref(&rc0),
        );
        assert_eq!(res.requests[0].status, RequestStatus::Dropped);
        assert_eq!(res.requests[0].drop_reason, Some(DropReason::ResponseExpiredInTransit));
        assert_eq!(res.summary.delivered, 0);
    }
}

#[test]
fn catalog_variations_and_scope_isolation() {
    // 1. Workload generation: changing catalog_size does not perturb arrival times/types,
    //    and adding/modifying a second population does not perturb the first.
    let pop1_small = PopulationSpec {
        id: "alpha".to_string(),
        name: "Alpha".to_string(),
        source_station: "A".to_string(),
        destination_station: "B".to_string(),
        request_count: 10,
        req_bytes: 256,
        resp_bytes: 4096,
        write_fraction: 0.2,
        cacheable_fraction: 0.7,
        catalog_size: 1,
        ttl_s: 600,
        deadline_s: 3600,
        start_offset_s: 0,
        window_s: Some(100),
    };
    let mut pop1_large = pop1_small.clone();
    pop1_large.catalog_size = 32;

    let pop2 = PopulationSpec {
        id: "beta".to_string(),
        name: "Beta".to_string(),
        source_station: "A".to_string(),
        destination_station: "B".to_string(),
        request_count: 8,
        req_bytes: 512,
        resp_bytes: 8192,
        write_fraction: 0.5,
        cacheable_fraction: 0.5,
        catalog_size: 4,
        ttl_s: 300,
        deadline_s: 3600,
        start_offset_s: 0,
        window_s: Some(100),
    };

    let s_small =
        make_two_station_scenario(1.0, 10_000_000, true, 200, vec![], vec![pop1_small.clone()]);
    let s_large = make_two_station_scenario(1.0, 10_000_000, true, 200, vec![], vec![pop1_large]);
    let s_both =
        make_two_station_scenario(1.0, 10_000_000, true, 200, vec![], vec![pop2, pop1_small]);

    let w_small = generate_workload(&s_small).unwrap();
    let w_large = generate_workload(&s_large).unwrap();
    assert_eq!(w_small.len(), w_large.len());
    for (a, b) in w_small.iter().zip(w_large.iter()) {
        assert_eq!(a.created_us, b.created_us);
        assert_eq!(a.is_write, b.is_write);
        assert_eq!(a.cacheable, b.cacheable);
    }

    let w_both_alpha: Vec<_> = generate_workload(&s_both)
        .unwrap()
        .into_iter()
        .filter(|r| r.population_id == "alpha")
        .collect();
    assert_eq!(w_small.len(), w_both_alpha.len());
    for (a, b) in w_small.iter().zip(w_both_alpha.iter()) {
        assert_eq!(a.created_us, b.created_us);
        assert_eq!(a.is_write, b.is_write);
        assert_eq!(a.cacheable, b.cacheable);
        assert_eq!(a.object_key, b.object_key);
    }

    // 2. Cache scope & payload-variant & TTL-variant isolation:
    let mut scenario = make_two_station_scenario(1.0, 10_000_000, true, 120, vec![], vec![]);
    scenario.stations.push(surface_station("C", "authority", 1.0 * C_KM_PER_S_TEST, 1024 * 1024));
    scenario.links.push(direct_link("AC", "A", "C", 10_000_000, true));
    let ephem = EphemerisModel::new(&scenario);
    let (directed, contacts, _) = build_contact_plan(&scenario, &ephem).unwrap();

    let shared =
        |id| WorkloadRequest { resp_bytes: 1024, object_key: "shared-obj".into(), ..make_req(id) };
    let workload = vec![
        // Seed cache at A for (dst=B, pop=p1, key=shared-obj, resp_bytes=1024, ttl=60s)
        shared(1),
        // Same dst/key/size, DIFFERENT population_id -> must MISS
        WorkloadRequest { population_id: "p2".into(), created_us: 5_000_000, ..shared(2) },
        // Same pop/key/size, DIFFERENT destination C -> must MISS
        WorkloadRequest { created_us: 5_000_000, destination: "C".into(), ..shared(3) },
        // Same dst/pop/key, DIFFERENT resp_bytes (4096 != 1024) -> must MISS
        WorkloadRequest { created_us: 5_000_000, resp_bytes: 4096, ..shared(4) },
        // Same dst/pop/key/size, STRICTER reader TTL (2s; age at 5s is ~4s >= 2s) -> must MISS without evicting 60s entry
        WorkloadRequest { created_us: 5_000_000, ttl_us: 2_000_000, ..shared(5) },
        // Same dst/pop/key/size, matching 60s TTL -> must HIT
        WorkloadRequest { created_us: 6_000_000, ..shared(6) },
        // Write to (B, p1, shared-obj) with 64B ack invalidates BOTH 1024B and 4096B variants, NOT (B, p2, shared-obj)
        WorkloadRequest {
            created_us: 10_000_000,
            resp_bytes: 64,
            is_write: true,
            cacheable: false,
            ..shared(7)
        },
        // After write confirms (~12s): (B, p1, 1024B) -> MISS; (B, p1, 4096B) -> MISS; (B, p2, 1024B) -> HIT!
        WorkloadRequest { created_us: 15_000_000, ..shared(8) },
        WorkloadRequest { created_us: 15_000_000, resp_bytes: 4096, ..shared(9) },
        WorkloadRequest { population_id: "p2".into(), created_us: 15_000_000, ..shared(10) },
    ];

    let res = simulate_policy("cache_cgr", &scenario, &directed, &contacts, &workload);
    assert!(!res.requests[1].cache_hit, "different population_id must be isolated");
    assert!(!res.requests[2].cache_hit, "different destination must be isolated");
    assert!(!res.requests[3].cache_hit, "different resp_bytes must be isolated");
    assert!(!res.requests[4].cache_hit, "stricter reader TTL must miss");
    assert!(res.requests[5].cache_hit, "original scope/size/TTL entry must still hit");
    assert_eq!(res.requests[6].status, RequestStatus::Delivered);
    assert!(!res.requests[7].cache_hit, "write must invalidate 1024B variant");
    assert!(!res.requests[8].cache_hit, "write must invalidate 4096B variant");
    assert!(res.requests[9].cache_hit, "write to p1 must not invalidate p2");
}

#[test]
fn invalidation_prevents_cache_hit_from_older_in_flight_response() {
    // Topology: A <-> B with two links:
    // - slow link AB_slow (large serialization so R1's 200KB response arrives AFTER W1's 64B ack!)
    // Wait: on a single link with FIFO queueing, let's use two parallel directed contacts or
    // a 3-node topology where R1's large response takes 15s to serialize on B->A while
    // W1's tiny ack takes a faster/unblocked route B->R->A arriving BEFORE R1's response!
    let scenario = Scenario {
        name: "in_flight_invalidation_race".to_string(),
        description: "Older in-flight read response arrives after write invalidation".to_string(),
        epoch_iso: "2026-01-01T00:00:00Z".to_string(),
        seed: 1,
        duration_s: 120,
        contact_step_s: 10,
        trajectory_samples: 16,
        bodies: vec![origin_body()],
        stations: vec![
            surface_station("A", "client", 0.0, 1024 * 1024),
            surface_station("B", "authority", 1.0 * C_KM_PER_S_TEST, 1024 * 1024),
            surface_station("R", "relay", 1.5 * C_KM_PER_S_TEST, 1024 * 1024),
        ],
        links: vec![
            // Slow direct link AB: 80 kbps (10 KB/s).
            // R1 resp = 100 KB -> takes 10s serialization + 1s light = 11s on B->A (arrives at ~12.01s).
            direct_link("AB", "A", "B", 80_000, true),
            // Fast relay links B<->R and R<->A: 10 Mbps, 0.5s + 1.5s light = 2s total.
            // W1 created at t=2s goes A->B (1s), AuthorityDone at ~3.01s, ack takes B->R->A (2s) -> arrives at A at ~5.01s!
            // Meanwhile R1 (generated at B at ~1.01s, BEFORE W1!) arrives at A at ~12.01s (AFTER W1 confirmed at ~5.01s)!
            direct_link("BR", "B", "R", 10_000_000, true),
            direct_link("RA", "R", "A", 10_000_000, true),
        ],
        populations: vec![],
        // Keep BR/RA down until t=2s so R1's 100KB response starts on AB at t~1.01s and finishes at ~12.01s,
        // while W1's tiny ack at t~3.01s uses BR->RA and arrives at A around t~5.01s!
        outages: vec![OutageSpec {
            id: "delay_relay".to_string(),
            link_id: "BR".to_string(),
            start_s: 0.0,
            end_s: 2.0,
            reason: "scheduled_setup".to_string(),
        }],
        edits: vec![],
    };
    let ephem = EphemerisModel::new(&scenario);
    let (directed, contacts, _) = build_contact_plan(&scenario, &ephem).unwrap();

    let r1_older_inflight = WorkloadRequest { resp_bytes: 100_000, ..make_req(1) };
    let w1_invalidation = WorkloadRequest {
        created_us: 2_000_000,
        resp_bytes: 64,
        is_write: true,
        cacheable: false,
        ..make_req(2)
    };
    let r2_after_race =
        WorkloadRequest { created_us: 15_000_000, resp_bytes: 100_000, ..make_req(3) };
    let r3_post_recache =
        WorkloadRequest { created_us: 30_000_000, resp_bytes: 100_000, ..make_req(4) };

    let res = simulate_policy(
        "cache_cgr",
        &scenario,
        &directed,
        &contacts,
        &[r1_older_inflight, w1_invalidation, r2_after_race, r3_post_recache],
    );

    let r1_done = res.requests[0].completed_us.expect("R1 completes");
    let w1_done = res.requests[1].completed_us.expect("W1 confirms");
    assert!(
        w1_done < r1_done,
        "test setup must have W1 confirm ({}) before older in-flight R1 arrives ({})",
        w1_done,
        r1_done
    );
    assert_eq!(res.requests[2].status, RequestStatus::Delivered);
    assert!(
        !res.requests[2].cache_hit,
        "older in-flight R1 arriving after W1 invalidation must NOT cause a stale cache hit on R2"
    );
    assert_eq!(res.requests[3].status, RequestStatus::Delivered);
    assert!(
        res.requests[3].cache_hit,
        "fresh post-invalidation R2 should repopulate cache so R3 hits"
    );
}

#[test]
fn cache_capacity_holds_at_the_u64_boundary() {
    use crate::orbit::sim::cache::{CacheKey, StationCache};

    let mut cache = StationCache::new(u64::MAX);
    let large = CacheKey::from_req(&WorkloadRequest { resp_bytes: u64::MAX, ..make_req(1) });
    let small = CacheKey::from_req(&WorkloadRequest { resp_bytes: 1, ..make_req(2) });
    cache.put(large.clone(), 1, 0, 100, 1);
    cache.put(small.clone(), 1, 0, 1, 1);
    assert!(cache.get_fresh(&large, 2, 100));
    cache.put(small.clone(), 1, 0, 100, 3);
    assert_eq!(cache.used_bytes, 1);
    assert!(!cache.get_fresh(&large, 4, 100));
    assert!(cache.get_fresh(&small, 4, 100));
}
