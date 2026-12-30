//! Discrete-event orbital policy simulator.
//!
//! Events are ordered by `(time_us, seq)` so equal-time ties resolve deterministically.
//! Cache, authority, queue, and contact state mutate only on popped events.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use crate::orbit::contacts::DirectedLink;
use crate::orbit::schema::{
    ContactWindow, DropReason, HopTrace, PolicyRunResult, QueueSample, RequestStatus, RequestTrace,
    Scenario, SimEvent,
};
use crate::orbit::sim::cache::{CacheKey, ObjectScope, StationCache};
use crate::orbit::sim::router::{
    RoutingContext, ScheduledHop, cgr_earliest_arrival, direct_earliest_arrival, earliest_edge_tx,
    static_shortest_next_hop,
};
use crate::orbit::sim::workload::{WorkloadRequest, is_one_way_telemetry};
use crate::orbit::sim::{LOCAL_CACHE_READ_US, summarize_policy};
use crate::sim_common::US_PER_SEC;

const CUSTODY_TX_WAIT_US: u64 = US_PER_SEC;
const MAX_EXTRA_HOPS: usize = 2;
const MICROS_PER_SEC_F64: f64 = US_PER_SEC as f64;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
enum DiscreteEventKind {
    RequestCreated,
    HopArrived {
        phase_is_resp: bool,
        hop_index: usize,
        node_idx: usize,
        bytes: u64,
        resp_generated_us: Option<u64>,
        resp_version: Option<u64>,
    },
    AuthorityDone {
        node_idx: usize,
    },
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
struct DiscreteEvent {
    time_us: u64,
    seq: u64,
    req_idx: usize,
    kind: DiscreteEventKind,
}

struct SimEventRecord<'a> {
    time_us: u64,
    kind: &'a str,
    req_id: u64,
    node: &'a str,
    peer: Option<String>,
    link_id: Option<String>,
    bytes: Option<u64>,
    detail: String,
}

struct HopRequest<'a> {
    req_idx: usize,
    req: &'a WorkloadRequest,
    cur_idx: usize,
    target_idx: usize,
    now_us: u64,
    phase_is_resp: bool,
    hop_index: usize,
    bytes: u64,
    resp_generated_us: Option<u64>,
    resp_version: Option<u64>,
}

struct Simulation<'a> {
    policy: &'a str,
    workload: &'a [WorkloadRequest],
    directed: &'a [DirectedLink],
    contacts: &'a [ContactWindow],
    station_ids: Vec<String>,
    station_index: HashMap<String, usize>,
    num_nodes: usize,
    adj: Vec<Vec<usize>>,
    edge_to: Vec<usize>,
    edge_contacts: Vec<Vec<(usize, ContactWindow)>>,
    edge_nominal_cost: Vec<u64>,
    tx_free: Vec<u64>,
    bytes_sent_edge: Vec<u64>,
    max_backlog_us: u64,
    queue_samples: Vec<QueueSample>,
    caches: Vec<StationCache>,
    authority_versions: HashMap<ObjectScope, u64>,
    traces: Vec<RequestTrace>,
    sim_events: Vec<SimEvent>,
    event_seq: u64,
    heap: BinaryHeap<Reverse<DiscreteEvent>>,
    heap_seq: u64,
    use_cache: bool,
}

impl<'a> Simulation<'a> {
    fn new(
        policy: &'a str,
        scenario: &'a Scenario,
        directed: &'a [DirectedLink],
        contacts: &'a [ContactWindow],
        workload: &'a [WorkloadRequest],
    ) -> Self {
        let station_ids: Vec<String> = scenario.stations.iter().map(|s| s.id.clone()).collect();
        let station_index: HashMap<String, usize> =
            station_ids.iter().enumerate().map(|(i, id)| (id.clone(), i)).collect();
        let num_nodes = station_ids.len();

        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); num_nodes];
        let mut edge_to: Vec<usize> = vec![0; directed.len()];
        let mut edge_contacts: Vec<Vec<(usize, ContactWindow)>> = vec![Vec::new(); directed.len()];
        let mut edge_nominal_cost: Vec<u64> = vec![u64::MAX; directed.len()];

        for (e_idx, dl) in directed.iter().enumerate() {
            if let (Some(&u), Some(&v)) = (station_index.get(&dl.from), station_index.get(&dl.to)) {
                adj[u].push(e_idx);
                edge_to[e_idx] = v;
            }
        }

        for (c_idx, c) in contacts.iter().enumerate() {
            if let Some(e_idx) = directed
                .iter()
                .position(|dl| dl.link_id == c.link_id && dl.from == c.from && dl.to == c.to)
            {
                edge_contacts[e_idx].push((c_idx, c.clone()));
            }
        }
        for (e_idx, list) in edge_contacts.iter_mut().enumerate() {
            list.sort_by_key(|(_, c)| c.start_us);
            if let Some((_, first)) = list.first() {
                edge_nominal_cost[e_idx] = first.light_us_mid.max(1);
            }
        }

        let traces: Vec<RequestTrace> = workload
            .iter()
            .map(|r| RequestTrace {
                id: r.id,
                population_id: r.population_id.clone(),
                source: r.source.clone(),
                destination: r.destination.clone(),
                object_key: r.object_key.clone(),
                is_write: r.is_write,
                cacheable: r.cacheable,
                req_bytes: r.req_bytes,
                resp_bytes: r.resp_bytes,
                created_us: r.created_us,
                deadline_us: r.deadline_us,
                completed_us: None,
                latency_us: None,
                status: RequestStatus::Pending,
                drop_reason: None,
                cache_hit: false,
                total_link_bytes: 0,
                total_contact_wait_us: 0,
                total_queue_wait_us: 0,
                total_light_us: 0,
                hops: Vec::new(),
            })
            .collect();

        let mut heap: BinaryHeap<Reverse<DiscreteEvent>> = BinaryHeap::new();
        let mut heap_seq = 0u64;
        for (idx, req) in workload.iter().enumerate() {
            heap_seq += 1;
            heap.push(Reverse(DiscreteEvent {
                time_us: req.created_us,
                seq: heap_seq,
                req_idx: idx,
                kind: DiscreteEventKind::RequestCreated,
            }));
        }

        Self {
            policy,
            workload,
            directed,
            contacts,
            station_ids,
            station_index,
            num_nodes,
            adj,
            edge_to,
            edge_contacts,
            edge_nominal_cost,
            tx_free: vec![0u64; directed.len()],
            bytes_sent_edge: vec![0u64; directed.len()],
            max_backlog_us: 0,
            queue_samples: Vec::new(),
            caches: scenario.stations.iter().map(|s| StationCache::new(s.cache_bytes)).collect(),
            authority_versions: HashMap::new(),
            traces,
            sim_events: Vec::new(),
            event_seq: 0,
            heap,
            heap_seq,
            use_cache: policy == "cache_cgr",
        }
    }

    fn run(mut self) -> PolicyRunResult {
        while let Some(Reverse(ev)) = self.heap.pop() {
            self.handle_event(ev);
        }
        let summary = summarize_policy(self.policy, &self.traces, self.max_backlog_us);
        let mut events = self.sim_events;
        events.sort_by_key(|event| (event.time_us, event.seq));
        PolicyRunResult {
            policy: self.policy.to_string(),
            summary,
            requests: self.traces,
            events,
            queue_samples: self.queue_samples,
        }
    }

    fn push_event(&mut self, record: SimEventRecord<'_>) {
        self.event_seq += 1;
        self.sim_events.push(SimEvent {
            seq: self.event_seq,
            time_us: record.time_us,
            kind: record.kind.to_string(),
            req_id: record.req_id,
            node: record.node.to_string(),
            peer: record.peer,
            link_id: record.link_id,
            bytes: record.bytes,
            detail: record.detail,
        });
    }

    fn mark_dropped(&mut self, req_idx: usize, reason: DropReason) {
        let trace = &mut self.traces[req_idx];
        trace.status = RequestStatus::Dropped;
        trace.drop_reason = Some(reason);
    }

    fn mark_delivered(&mut self, req_idx: usize, completed_us: u64, latency_us: u64) {
        let trace = &mut self.traces[req_idx];
        trace.completed_us = Some(completed_us);
        trace.latency_us = Some(latency_us);
        trace.status = RequestStatus::Delivered;
    }

    fn record_request_dropped(
        &mut self,
        time_us: u64,
        req_id: u64,
        node: &str,
        bytes: Option<u64>,
        detail: String,
    ) {
        self.push_event(SimEventRecord {
            time_us,
            kind: "request_dropped",
            req_id,
            node,
            peer: None,
            link_id: None,
            bytes,
            detail,
        });
    }

    fn dropped_event(
        &mut self,
        ev: &DiscreteEvent,
        req_id: u64,
        node: &str,
        bytes: Option<u64>,
        reason: DropReason,
        detail: String,
    ) {
        self.mark_dropped(ev.req_idx, reason);
        self.record_request_dropped(ev.time_us, req_id, node, bytes, detail);
    }

    fn handle_event(&mut self, ev: DiscreteEvent) {
        let workload = self.workload;
        let req = &workload[ev.req_idx];
        let Some(&src_idx) = self.station_index.get(&req.source) else {
            self.mark_dropped(ev.req_idx, DropReason::UnknownSource);
            return;
        };
        let Some(&dst_idx) = self.station_index.get(&req.destination) else {
            self.mark_dropped(ev.req_idx, DropReason::UnknownDestination);
            return;
        };

        match ev.kind {
            DiscreteEventKind::RequestCreated => {
                self.on_request_created(ev, req, src_idx, dst_idx);
            }
            DiscreteEventKind::HopArrived { .. } => {
                self.on_hop_arrived(ev, req, src_idx, dst_idx);
            }
            DiscreteEventKind::AuthorityDone { .. } => {
                self.on_authority_done(ev, req, src_idx);
            }
        }
    }

    fn on_request_created(
        &mut self,
        ev: DiscreteEvent,
        req: &WorkloadRequest,
        src_idx: usize,
        dst_idx: usize,
    ) {
        self.push_event(SimEventRecord {
            time_us: ev.time_us,
            kind: "request_created",
            req_id: req.id,
            node: &req.source,
            peer: Some(req.destination.clone()),
            link_id: None,
            bytes: Some(req.req_bytes),
            detail: format!(
                "{} {} ({} B)",
                if req.is_write { "WRITE" } else { "READ" },
                req.object_key,
                req.req_bytes
            ),
        });

        if ev.time_us > req.deadline_us {
            self.dropped_event(
                &ev,
                req.id,
                &req.source,
                None,
                DropReason::DeadlineExceeded,
                "Deadline exceeded at creation".to_string(),
            );
            return;
        }

        // Check local edge cache / authorized replica; enforce expiry at local read completion.
        if self.use_cache && req.cacheable && !req.is_write && req.resp_bytes > 0 {
            let done_us = ev.time_us.saturating_add(LOCAL_CACHE_READ_US);
            let cache_key = CacheKey::from_req(req);
            if done_us <= req.deadline_us
                && self.caches[src_idx].get_fresh(&cache_key, done_us, req.ttl_us)
            {
                let trace = &mut self.traces[ev.req_idx];
                trace.cache_hit = true;
                trace.completed_us = Some(done_us);
                trace.latency_us = Some(done_us - req.created_us);
                trace.status = RequestStatus::Delivered;
                self.push_event(SimEventRecord {
                    time_us: done_us,
                    kind: "cache_hit",
                    req_id: req.id,
                    node: &req.source,
                    peer: None,
                    link_id: None,
                    bytes: Some(req.resp_bytes),
                    detail: format!("Local edge cache HIT for {} (0 link bytes)", req.object_key),
                });
                return;
            }
        }

        self.schedule_next_hop(HopRequest {
            req_idx: ev.req_idx,
            req,
            cur_idx: src_idx,
            target_idx: dst_idx,
            now_us: ev.time_us,
            phase_is_resp: false,
            hop_index: 0,
            bytes: req.req_bytes,
            resp_generated_us: None,
            resp_version: None,
        });
    }

    fn on_hop_arrived(
        &mut self,
        ev: DiscreteEvent,
        req: &WorkloadRequest,
        src_idx: usize,
        dst_idx: usize,
    ) {
        let DiscreteEventKind::HopArrived {
            phase_is_resp,
            hop_index,
            node_idx,
            bytes,
            resp_generated_us,
            resp_version,
        } = ev.kind
        else {
            return;
        };
        let target_idx = if phase_is_resp { src_idx } else { dst_idx };
        let node_name = self.station_ids[node_idx].clone();

        self.push_event(SimEventRecord {
            time_us: ev.time_us,
            kind: "hop_arrived",
            req_id: req.id,
            node: &node_name,
            peer: None,
            link_id: None,
            bytes: Some(bytes),
            detail: format!(
                "{} hop {} arrived at {}",
                if phase_is_resp { "Response" } else { "Request" },
                hop_index + 1,
                node_name
            ),
        });

        if ev.time_us > req.deadline_us {
            self.dropped_event(
                &ev,
                req.id,
                &node_name,
                None,
                DropReason::DeadlineExceeded,
                "Deadline exceeded on arrival".to_string(),
            );
            return;
        }

        if !self.validate_response_freshness(&ev, req, phase_is_resp, &node_name, resp_generated_us)
        {
            return;
        }

        if node_idx == target_idx {
            if phase_is_resp {
                self.complete_response(
                    ev,
                    req,
                    src_idx,
                    &node_name,
                    resp_generated_us,
                    resp_version,
                );
            } else {
                self.handle_request_at_target(ev, req, node_idx, &node_name);
            }
        } else if hop_index >= self.num_nodes + MAX_EXTRA_HOPS {
            self.dropped_event(
                &ev,
                req.id,
                &node_name,
                Some(bytes),
                DropReason::HopLimit,
                "Dropped (hop_limit): exceeded maximum hops".to_string(),
            );
        } else {
            self.schedule_next_hop(HopRequest {
                req_idx: ev.req_idx,
                req,
                cur_idx: node_idx,
                target_idx,
                now_us: ev.time_us,
                phase_is_resp,
                hop_index: hop_index + 1,
                bytes,
                resp_generated_us,
                resp_version,
            });
        }
    }

    fn validate_response_freshness(
        &mut self,
        ev: &DiscreteEvent,
        req: &WorkloadRequest,
        phase_is_resp: bool,
        node_name: &str,
        resp_generated_us: Option<u64>,
    ) -> bool {
        if !(phase_is_resp && !req.is_write && req.cacheable) {
            return true;
        }
        let gen_us = resp_generated_us.unwrap_or(req.created_us);
        let expires_us = gen_us.saturating_add(req.ttl_us);
        if ev.time_us < expires_us {
            return true;
        }
        let detail = format!(
            "Response expired during propagation (age {:.2}s >= ttl {:.2}s)",
            ev.time_us.saturating_sub(gen_us) as f64 / MICROS_PER_SEC_F64,
            req.ttl_us as f64 / MICROS_PER_SEC_F64
        );
        self.dropped_event(
            ev,
            req.id,
            node_name,
            None,
            DropReason::ResponseExpiredInTransit,
            detail,
        );
        false
    }

    fn handle_request_at_target(
        &mut self,
        ev: DiscreteEvent,
        req: &WorkloadRequest,
        node_idx: usize,
        node_name: &str,
    ) {
        if is_one_way_telemetry(req) {
            self.mark_delivered(ev.req_idx, ev.time_us, ev.time_us - req.created_us);
            self.push_event(SimEventRecord {
                time_us: ev.time_us,
                kind: "request_completed",
                req_id: req.id,
                node: node_name,
                peer: None,
                link_id: None,
                bytes: None,
                detail: format!(
                    "One-way telemetry delivered in {:.2}s",
                    (ev.time_us - req.created_us) as f64 / MICROS_PER_SEC_F64
                ),
            });
        } else if req.is_write && req.resp_bytes == 0 {
            self.dropped_event(
                &ev,
                req.id,
                node_name,
                None,
                DropReason::UnconfirmedWrite,
                "Write unconfirmed: zero-byte response cannot confirm write".to_string(),
            );
        } else {
            let proc_done = ev.time_us.saturating_add(req.authority_proc_us);
            self.heap_seq += 1;
            self.heap.push(Reverse(DiscreteEvent {
                time_us: proc_done,
                seq: self.heap_seq,
                req_idx: ev.req_idx,
                kind: DiscreteEventKind::AuthorityDone { node_idx },
            }));
        }
    }

    fn complete_response(
        &mut self,
        ev: DiscreteEvent,
        req: &WorkloadRequest,
        src_idx: usize,
        node_name: &str,
        resp_generated_us: Option<u64>,
        resp_version: Option<u64>,
    ) {
        self.mark_delivered(ev.req_idx, ev.time_us, ev.time_us - req.created_us);

        if self.use_cache {
            let scope = ObjectScope::from_req(req);
            let gen_us = resp_generated_us.unwrap_or(req.created_us);
            let ver = resp_version.unwrap_or(0);
            if req.is_write {
                self.caches[src_idx].invalidate_scope(&scope, ver, gen_us);
            } else if req.cacheable && req.resp_bytes > 0 {
                let expires_us = gen_us.saturating_add(req.ttl_us);
                let min_read_complete_us = ev.time_us.saturating_add(LOCAL_CACHE_READ_US);
                if min_read_complete_us < expires_us {
                    self.caches[src_idx].put(
                        CacheKey { scope, resp_bytes: req.resp_bytes },
                        ver,
                        gen_us,
                        expires_us,
                        min_read_complete_us,
                    );
                }
            }
        }

        self.push_event(SimEventRecord {
            time_us: ev.time_us,
            kind: "request_completed",
            req_id: req.id,
            node: node_name,
            peer: None,
            link_id: None,
            bytes: Some(req.resp_bytes),
            detail: format!(
                "End-to-end completed in {:.2}s",
                (ev.time_us - req.created_us) as f64 / MICROS_PER_SEC_F64
            ),
        });
    }

    fn on_authority_done(&mut self, ev: DiscreteEvent, req: &WorkloadRequest, src_idx: usize) {
        let DiscreteEventKind::AuthorityDone { node_idx } = ev.kind else {
            return;
        };
        let node_name = self.station_ids[node_idx].clone();
        if ev.time_us > req.deadline_us {
            self.dropped_event(
                &ev,
                req.id,
                &node_name,
                None,
                DropReason::DeadlineExceeded,
                "Deadline exceeded during authority processing".to_string(),
            );
            return;
        }

        let scope = ObjectScope::from_req(req);
        let resp_version = if req.is_write {
            let ver = self.authority_versions.entry(scope).or_insert(0);
            *ver += 1;
            *ver
        } else {
            *self.authority_versions.get(&scope).unwrap_or(&0)
        };

        self.push_event(SimEventRecord {
            time_us: ev.time_us,
            kind: "authority_processed",
            req_id: req.id,
            node: &node_name,
            peer: Some(req.source.clone()),
            link_id: None,
            bytes: Some(req.resp_bytes),
            detail: format!("Authority {} generated {} B response", node_name, req.resp_bytes),
        });

        self.schedule_next_hop(HopRequest {
            req_idx: ev.req_idx,
            req,
            cur_idx: node_idx,
            target_idx: src_idx,
            now_us: ev.time_us,
            phase_is_resp: true,
            hop_index: 0,
            bytes: req.resp_bytes.max(1),
            resp_generated_us: Some(ev.time_us),
            resp_version: Some(resp_version),
        });
    }

    fn choose_next_hop(&self, hop: &HopRequest<'_>) -> Option<ScheduledHop> {
        let ctx = RoutingContext {
            adj: &self.adj,
            edge_to: &self.edge_to,
            edge_contacts: &self.edge_contacts,
            tx_free: &self.tx_free,
        };
        match self.policy {
            "direct" => {
                let mut visited = vec![false; self.num_nodes];
                for prior in self.traces[hop.req_idx].hops.iter().rev().take(hop.hop_index) {
                    visited[self.station_index[&prior.from]] = true;
                }
                direct_earliest_arrival(
                    ctx,
                    hop.cur_idx,
                    hop.target_idx,
                    hop.now_us,
                    hop.bytes,
                    hop.req.deadline_us,
                    visited,
                )
                .and_then(|(_, hops)| hops.into_iter().next())
            }
            "static_dtn" => {
                static_shortest_next_hop(ctx, &self.edge_nominal_cost, hop.cur_idx, hop.target_idx)
                    .and_then(|e_idx| {
                        earliest_edge_tx(
                            e_idx,
                            &self.edge_contacts[e_idx],
                            hop.now_us,
                            self.tx_free[e_idx],
                            hop.bytes,
                            false,
                        )
                    })
                    .filter(|h| h.arrival_us <= hop.req.deadline_us)
            }
            "cgr" | "cache_cgr" => cgr_earliest_arrival(
                ctx,
                hop.cur_idx,
                hop.target_idx,
                hop.now_us,
                hop.bytes,
                hop.req.deadline_us,
            )
            .and_then(|(_, hops)| hops.into_iter().next()),
            _ => None,
        }
    }

    fn record_no_route(&mut self, hop: &HopRequest<'_>) {
        let reason = if self.policy == "direct" {
            DropReason::PartitionNoLivePath
        } else {
            DropReason::NoContactBeforeDeadline
        };
        self.mark_dropped(hop.req_idx, reason);
        let node = self.station_ids[hop.cur_idx].clone();
        self.push_event(SimEventRecord {
            time_us: hop.now_us,
            kind: "request_dropped",
            req_id: hop.req.id,
            node: &node,
            peer: None,
            link_id: None,
            bytes: Some(hop.bytes),
            detail: format!("Dropped ({}): no feasible route", reason.as_str()),
        });
    }

    fn schedule_next_hop(&mut self, hop: HopRequest<'_>) {
        let Some(chosen) = self.choose_next_hop(&hop) else {
            self.record_no_route(&hop);
            return;
        };
        self.commit_scheduled_hop(&hop, chosen);
    }

    fn commit_scheduled_hop(&mut self, hop: &HopRequest<'_>, chosen: ScheduledHop) {
        let directed = self.directed;
        let contacts = self.contacts;
        let edge = &directed[chosen.edge_idx];
        let contact = &contacts[chosen.contact_idx];
        let contact_wait_us = contact.start_us.saturating_sub(hop.now_us);
        let tx_wait_us = chosen.tx_start_us.saturating_sub(hop.now_us);
        let queue_wait_us = chosen.tx_start_us.saturating_sub(hop.now_us.max(contact.start_us));
        let ser_us = chosen.tx_end_us.saturating_sub(chosen.tx_start_us);

        self.tx_free[chosen.edge_idx] = chosen.tx_end_us;
        self.bytes_sent_edge[chosen.edge_idx] =
            self.bytes_sent_edge[chosen.edge_idx].saturating_add(hop.bytes);
        let backlog = queue_wait_us.saturating_add(ser_us);
        if backlog > self.max_backlog_us {
            self.max_backlog_us = backlog;
        }

        let bytes_sent_cum = self.bytes_sent_edge[chosen.edge_idx];
        self.queue_samples.push(QueueSample {
            time_us: hop.now_us,
            link_id: edge.link_id.clone(),
            from: edge.from.clone(),
            to: edge.to.clone(),
            backlog_us: backlog,
            bytes_sent_cum,
        });

        let trace = &mut self.traces[hop.req_idx];
        trace.total_link_bytes = trace.total_link_bytes.saturating_add(hop.bytes);
        trace.total_contact_wait_us = trace.total_contact_wait_us.saturating_add(contact_wait_us);
        trace.total_queue_wait_us = trace.total_queue_wait_us.saturating_add(queue_wait_us);
        trace.total_light_us = trace.total_light_us.saturating_add(chosen.light_us);
        trace.hops.push(HopTrace {
            phase: if hop.phase_is_resp { "response".to_string() } else { "request".to_string() },
            hop_index: hop.hop_index,
            link_id: edge.link_id.clone(),
            from: edge.from.clone(),
            to: edge.to.clone(),
            contact_id: contact.id,
            bytes: hop.bytes,
            bps: contact.bps,
            ready_us: hop.now_us,
            tx_start_us: chosen.tx_start_us,
            tx_end_us: chosen.tx_end_us,
            arrival_us: chosen.arrival_us,
            contact_wait_us,
            queue_wait_us,
            serialization_us: ser_us,
            light_us: chosen.light_us,
        });

        self.push_event(SimEventRecord {
            time_us: chosen.tx_start_us,
            kind: if tx_wait_us > CUSTODY_TX_WAIT_US { "custody_tx_start" } else { "hop_tx_start" },
            req_id: hop.req.id,
            node: &edge.from,
            peer: Some(edge.to.clone()),
            link_id: Some(edge.link_id.clone()),
            bytes: Some(hop.bytes),
            detail: format!(
                "{} -> {} via {} (contact wait {:.2}s, queue {:.2}s, tx {:.3}s, light {:.2}s)",
                edge.from,
                edge.to,
                edge.link_id,
                contact_wait_us as f64 / MICROS_PER_SEC_F64,
                queue_wait_us as f64 / MICROS_PER_SEC_F64,
                ser_us as f64 / MICROS_PER_SEC_F64,
                chosen.light_us as f64 / MICROS_PER_SEC_F64
            ),
        });

        self.heap_seq += 1;
        self.heap.push(Reverse(DiscreteEvent {
            time_us: chosen.arrival_us,
            seq: self.heap_seq,
            req_idx: hop.req_idx,
            kind: DiscreteEventKind::HopArrived {
                phase_is_resp: hop.phase_is_resp,
                hop_index: hop.hop_index,
                node_idx: self.edge_to[chosen.edge_idx],
                bytes: hop.bytes,
                resp_generated_us: hop.resp_generated_us,
                resp_version: hop.resp_version,
            },
        }));
    }
}

pub(crate) fn simulate_policy(
    policy: &str,
    scenario: &Scenario,
    directed: &[DirectedLink],
    contacts: &[ContactWindow],
    workload: &[WorkloadRequest],
) -> PolicyRunResult {
    Simulation::new(policy, scenario, directed, contacts, workload).run()
}
