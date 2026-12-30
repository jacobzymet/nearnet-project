//! Analytic and exhaustive brute-force verification checks for orbital timing and CGR routing.

use serde::{Deserialize, Serialize};

use crate::arrival_us;
use crate::sim_common::US_PER_SEC;

use crate::orbit::fixtures::two_station_scenario;
use crate::orbit::schema::{ContactWindow, PopulationSpec};
use crate::orbit::sim::{
    Rng64, RoutingContext, cgr_earliest_arrival, direct_earliest_arrival, earliest_edge_tx,
    run_simulation,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationCheck {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationReport {
    pub passed: bool,
    pub exhaustive_graphs_tested: usize,
    pub exhaustive_queries_tested: usize,
    pub analytic_checks_passed: usize,
    pub checks: Vec<VerificationCheck>,
}

/// Exhaustive brute-force DFS over all simple paths and contact choices on a small graph.
struct BruteForceSearch<'a> {
    ctx: RoutingContext<'a>,
    dst: usize,
    bytes: u64,
    deadline_us: u64,
    live_only: bool,
    visited: Vec<bool>,
    best: u64,
}

impl BruteForceSearch<'_> {
    fn search(&mut self, cur: usize, t_us: u64) {
        if t_us >= self.best || t_us > self.deadline_us {
            return;
        }
        if cur == self.dst {
            self.best = t_us;
            return;
        }
        self.visited[cur] = true;
        let ctx = self.ctx;
        for &e_idx in &ctx.adj[cur] {
            let v = ctx.edge_to[e_idx];
            if self.visited[v] {
                continue;
            }
            // Try every individual contact on this edge, including later contacts.
            for (_, c) in &ctx.edge_contacts[e_idx] {
                let earliest = t_us.max(ctx.tx_free[e_idx]);
                if c.end_us <= earliest || (self.live_only && c.start_us > t_us) {
                    continue;
                }
                let tx_start = earliest.max(c.start_us);
                if let Some(tx_end) = arrival_us(tx_start, self.bytes, c.bps, 0, true)
                    && tx_end <= c.end_us
                {
                    let light_us = crate::orbit::sim::contact_light_us_at(c, tx_start);
                    if let Some(arr) = arrival_us(tx_start, self.bytes, c.bps, light_us, true)
                        && arr <= self.deadline_us
                        && arr < self.best
                    {
                        self.search(v, arr);
                    }
                }
            }
        }
        self.visited[cur] = false;
    }
}

pub fn run_verification_suite() -> VerificationReport {
    let mut checks = Vec::new();
    let mut analytic_passed = 0usize;

    // 1. Exact 1-tick analytic single-hop check against nearnet::arrival_us
    {
        let c = ContactWindow {
            id: 0,
            link_id: "L0".to_string(),
            from: "A".to_string(),
            to: "B".to_string(),
            start_us: 10_000,
            end_us: 5_000_000,
            bps: 1_000_000,
            light_us_start: 250_000,
            light_us_mid: 250_000,
            light_us_end: 250_000,
            distance_km_mid: 74_948.114_5,
        };
        let bytes = 12_500u64; // 100,000 bits @ 1 Mbps = 100,000 us
        let expected = arrival_us(10_000, bytes, 1_000_000, 250_000, true);
        let hop = earliest_edge_tx(0, &[(0, c)], 0, 0, bytes, false);
        let ok = matches!(
            (expected, hop),
            (Some(expected_us), Some(hop)) if hop.tx_start_us == 10_000 && hop.arrival_us == expected_us
        );
        if ok {
            analytic_passed += 1;
        }
        let detail = match (expected, hop) {
            (Some(expected_us), Some(hop)) => format!(
                "expected={} us, got={} us (diff={} us)",
                expected_us,
                hop.arrival_us,
                hop.arrival_us.abs_diff(expected_us)
            ),
            (expected_us, hop) => format!("expected={expected_us:?}, got={hop:?}"),
        };
        checks.push(VerificationCheck {
            name: "analytic_single_hop_1tick".to_string(),
            passed: ok,
            detail,
        });
    }

    // 2. Exact 1-tick finite-rate back-to-back queue serialization check
    {
        let mut scenario = two_station_scenario(
            1.0,
            80_000, // 10,000 B/s -> 10,000 B takes exactly 1,000,000 us
            true,
            100,
            vec![],
            vec![PopulationSpec {
                id: "p1".to_string(),
                name: "Analytic".to_string(),
                source_station: "A".to_string(),
                destination_station: "B".to_string(),
                request_count: 2,
                req_bytes: 10_000,
                resp_bytes: 0,
                write_fraction: 0.0, // One-way telemetry (writes require confirmation)
                cacheable_fraction: 0.0,
                catalog_size: 1,
                ttl_s: 60,
                deadline_s: 100,
                start_offset_s: 0,
                window_s: Some(1), // Both arrive within first 1 s -> second must wait in finite-rate queue!
            }],
        );
        scenario.name = "analytic_queue".to_string();
        scenario.description = "Two back-to-back bundles on finite-rate link".to_string();
        scenario.seed = 42;
        for station in &mut scenario.stations {
            station.cache_bytes = 0;
        }
        scenario.stations[0].color = "#0ff".to_string();
        scenario.stations[1].color = "#f0f".to_string();

        let (ok, detail) = match run_simulation(&scenario, Some("cgr")) {
            Ok(out) => {
                let reqs = &out.policies[0].requests;
                let r0 = &reqs[0];
                let r1 = &reqs[1];
                let expected_r0 = arrival_us(r0.created_us, 10_000, 80_000, 1_000_000, true);
                let r0_tx_end = arrival_us(r0.created_us, 10_000, 80_000, 0, true);
                let r1_tx_start = r0_tx_end.map(|tx_end| r1.created_us.max(tx_end));
                let expected_r1 = r1_tx_start
                    .and_then(|start| arrival_us(start, 10_000, 80_000, 1_000_000, true));
                let ok = expected_r0.is_some()
                    && r0.completed_us == expected_r0
                    && expected_r1.is_some()
                    && r1.completed_us == expected_r1
                    && r1_tx_start.is_some_and(|start| {
                        r1.total_queue_wait_us == start - r1.created_us
                            && r1.total_queue_wait_us > 0
                    });
                let detail = match (expected_r0, expected_r1) {
                    (Some(expected_r0), Some(expected_r1)) => format!(
                        "r0={:?} (exp {}), r1={:?} (exp {}), r1_queue_wait={} us",
                        r0.completed_us,
                        expected_r0,
                        r1.completed_us,
                        expected_r1,
                        r1.total_queue_wait_us
                    ),
                    (expected_r0, expected_r1) => format!(
                        "r0={:?} (exp {:?}), r1={:?} (exp {:?}), r1_queue_wait={} us",
                        r0.completed_us,
                        expected_r0,
                        r1.completed_us,
                        expected_r1,
                        r1.total_queue_wait_us
                    ),
                };
                (ok, detail)
            }
            Err(error) => (false, format!("simulation failed: {error}")),
        };
        if ok {
            analytic_passed += 1;
        }
        checks.push(VerificationCheck {
            name: "analytic_finite_rate_queue_1tick".to_string(),
            passed: ok,
            detail,
        });
    }

    // 3. Exhaustive brute-force small routing verification over 60 randomized + adversarial 3-to-5-node contact graphs
    let mut rng = Rng64::new(20261222);
    let mut graphs_tested = 0usize;
    let mut queries_tested = 0usize;
    let mut mismatches = [0usize; 2];

    for g in 0..60 {
        let num_nodes = 3 + (g % 3); // 3, 4, or 5 nodes
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); num_nodes];
        let mut edge_to: Vec<usize> = Vec::new();
        let mut edge_contacts: Vec<Vec<(usize, ContactWindow)>> = Vec::new();
        let mut tx_free: Vec<u64> = Vec::new();
        let mut cid = 0usize;

        for (u, adj_u) in adj.iter_mut().enumerate() {
            for v in 0..num_nodes {
                if u == v {
                    continue;
                }
                // Include ~70% of directed edges
                if rng.next_f64() > 0.72 && !(u == 0 && v == 1) {
                    continue;
                }
                let e_idx = edge_to.len();
                adj_u.push(e_idx);
                edge_to.push(v);

                let num_contacts = 1 + (rng.next_u64() % 4) as usize;
                let mut contacts = Vec::new();
                let mut cursor = (rng.next_u64() % 300) * US_PER_SEC;
                for _ in 0..num_contacts {
                    let dur = (20 + (rng.next_u64() % 200)) * US_PER_SEC;
                    let bps = match rng.next_u64() % 4 {
                        0 => 64_000,
                        1 => 256_000,
                        2 => 1_000_000,
                        _ => 4_000_000,
                    };
                    let light = (5 + (rng.next_u64() % 180)) * US_PER_SEC;
                    let c = ContactWindow {
                        id: cid,
                        link_id: format!("e{}_{}", u, v),
                        from: format!("n{}", u),
                        to: format!("n{}", v),
                        start_us: cursor,
                        end_us: cursor + dur,
                        bps,
                        light_us_start: light,
                        light_us_mid: light,
                        light_us_end: light,
                        distance_km_mid: 0.0,
                    };
                    contacts.push((cid, c));
                    cid += 1;
                    cursor += dur + (10 + (rng.next_u64() % 250)) * US_PER_SEC;
                }
                edge_contacts.push(contacts);
                // Random pre-existing queue occupancy
                tx_free.push((rng.next_u64() % 120) * US_PER_SEC);
            }
        }

        let ctx = RoutingContext {
            adj: &adj,
            edge_to: &edge_to,
            edge_contacts: &edge_contacts,
            tx_free: &tx_free,
        };
        graphs_tested += 1;
        for q in 0..4 {
            let src = q % num_nodes;
            let dst = (q + num_nodes - 1) % num_nodes;
            if src == dst {
                continue;
            }
            let start_us = (rng.next_u64() % 150) * US_PER_SEC;
            let bytes = match rng.next_u64() % 3 {
                0 => 10_000,
                1 => 250_000,
                _ => 1_500_000,
            };
            let deadline_us = 2_000_000_000;

            let answers = [
                cgr_earliest_arrival(ctx, src, dst, start_us, bytes, deadline_us),
                direct_earliest_arrival(
                    ctx,
                    src,
                    dst,
                    start_us,
                    bytes,
                    deadline_us,
                    vec![false; num_nodes],
                ),
            ];
            for (index, answer) in answers.into_iter().enumerate() {
                let mut search = BruteForceSearch {
                    ctx,
                    dst,
                    bytes,
                    deadline_us,
                    live_only: index == 1,
                    visited: vec![false; num_nodes],
                    best: u64::MAX,
                };
                search.search(src, start_us);
                let brute_ans = (search.best != u64::MAX).then_some(search.best);
                if answer.map(|(arrival, _)| arrival) != brute_ans {
                    mismatches[index] += 1;
                }
            }
            queries_tested += 1;
        }
    }

    for (policy, errors) in ["cgr", "direct"].into_iter().zip(mismatches) {
        checks.push(VerificationCheck {
            name: format!("exhaustive_small_routing_{policy}_vs_bruteforce"),
            passed: errors == 0,
            detail: format!(
                "Tested {graphs_tested} graphs ({queries_tested} queries, 3-5 nodes, finite queues & multi-contact schedules): {errors} mismatches"
            ),
        });
    }

    let all_passed = checks.iter().all(|c| c.passed);
    VerificationReport {
        passed: all_passed,
        exhaustive_graphs_tested: graphs_tested,
        exhaustive_queries_tested: queries_tested * mismatches.len(),
        analytic_checks_passed: analytic_passed,
        checks,
    }
}
