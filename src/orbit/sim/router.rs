//! Contact-graph routing primitives and route timing evaluation.
//!
//! All graph state is passed by immutable reference in [`RoutingContext`]; callers
//! mutate per-edge transmission state separately so earliest-arrival queries remain
//! deterministic and order-independent.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::arrival_us;
use crate::orbit::schema::ContactWindow;

/// Immutable routing graph and per-edge transmission state shared by CGR queries.
#[derive(Clone, Copy)]
pub(crate) struct RoutingContext<'a> {
    pub(crate) adj: &'a [Vec<usize>],
    pub(crate) edge_to: &'a [usize],
    pub(crate) edge_contacts: &'a [Vec<(usize, ContactWindow)>],
    pub(crate) tx_free: &'a [u64],
}

impl RoutingContext<'_> {
    pub(crate) fn num_nodes(&self) -> usize {
        self.adj.len()
    }
}

/// Linearly interpolate light time across a contact window at time t_us.
pub(crate) fn contact_light_us_at(c: &ContactWindow, t_us: u64) -> u64 {
    if c.end_us <= c.start_us || t_us <= c.start_us {
        return c.light_us_start;
    }
    if t_us >= c.end_us {
        return c.light_us_end;
    }
    let frac = (t_us - c.start_us) as f64 / (c.end_us - c.start_us) as f64;
    let val = c.light_us_start as f64 + frac * (c.light_us_end as f64 - c.light_us_start as f64);
    val.round().max(0.0) as u64
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ScheduledHop {
    pub(crate) edge_idx: usize,
    pub(crate) contact_idx: usize,
    live_at_ready: bool,
    pub(crate) tx_start_us: u64,
    pub(crate) tx_end_us: u64,
    pub(crate) arrival_us: u64,
    pub(crate) light_us: u64,
}

/// Find the earliest feasible transmission on `edge_contacts` starting at or after `earliest_tx_us`,
/// using `nearnet::arrival_us` for exact serialization and light-time arrival.
/// If `require_immediate_up` is true, only accepts a contact that is already UP at `ready_us`.
pub(crate) fn earliest_edge_tx(
    edge_idx: usize,
    edge_contacts: &[(usize, ContactWindow)],
    ready_us: u64,
    tx_free_us: u64,
    bytes: u64,
    require_immediate_up: bool,
) -> Option<ScheduledHop> {
    let earliest = ready_us.max(tx_free_us);
    let mut best: Option<ScheduledHop> = None;
    for (contact_idx, c) in edge_contacts {
        if c.end_us <= earliest {
            continue;
        }
        if let Some(ref b) = best {
            // Since contacts are sorted by start_us, no later contact can arrive earlier than b.arrival_us
            if c.start_us >= b.arrival_us {
                break;
            }
        }
        if require_immediate_up && c.start_us > ready_us {
            return best;
        }
        let tx_start = earliest.max(c.start_us);
        // Compute serialization end time via nearnet::arrival_us with light_us = 0
        let Some(tx_end) = arrival_us(tx_start, bytes, c.bps, 0, true) else {
            continue;
        };
        if tx_end <= c.end_us {
            let light_us = contact_light_us_at(c, tx_start);
            if let Some(arr) = arrival_us(tx_start, bytes, c.bps, light_us, true) {
                let cand = ScheduledHop {
                    edge_idx,
                    contact_idx: *contact_idx,
                    live_at_ready: c.start_us <= ready_us,
                    tx_start_us: tx_start,
                    tx_end_us: tx_end,
                    arrival_us: arr,
                    light_us,
                };
                if best.is_none_or(|b| cand.arrival_us < b.arrival_us) {
                    best = Some(cand);
                }
            }
            if require_immediate_up {
                return best;
            }
        } else if require_immediate_up {
            // Link does not remain up long enough to serialize the bundle immediately
            return best;
        }
    }
    best
}

/// A live hop can queue inside its current contact, but cannot wait for a new one.
/// An earlier arrival cannot dominate a later one when the next link may be down.
/// Search simple paths, excluding relays already used in this phase of the request.
pub(crate) fn direct_earliest_arrival(
    ctx: RoutingContext<'_>,
    src: usize,
    dst: usize,
    start_us: u64,
    bytes: u64,
    deadline_us: u64,
    mut visited: Vec<bool>,
) -> Option<(u64, Vec<ScheduledHop>)> {
    // Allowing custody gives a lower bound. Usually that route is already live,
    // or even the relaxed problem has no path. Both cases avoid enumeration.
    let (lower, route) = cgr_earliest_arrival(ctx, src, dst, start_us, bytes, deadline_us)?;
    if route.iter().all(|hop| hop.live_at_ready && !visited[ctx.edge_to[hop.edge_idx]]) {
        return Some((lower, route));
    }

    // Each stack frame keeps the next outgoing edge to try. Bound memory by
    // path length even on dense graphs with many distinct arrival times.
    let mut stack = vec![(src, start_us, ctx.adj[src].iter())];
    let mut path = Vec::new();
    let mut best = None;
    let mut limit = deadline_us;
    visited[src] = true;
    while let Some((u, ready, edges)) = stack.last_mut() {
        let Some(&edge) = edges.next() else {
            visited[*u] = false;
            stack.pop();
            path.pop();
            continue;
        };
        let v = ctx.edge_to[edge];
        if visited[v] || *ready >= limit {
            continue;
        }
        let Some(hop) = earliest_edge_tx(
            edge,
            &ctx.edge_contacts[edge],
            *ready,
            ctx.tx_free[edge],
            bytes,
            true,
        ) else {
            continue;
        };
        if hop.arrival_us > limit {
            continue;
        }
        path.push(hop);
        if v == dst {
            best = Some((hop.arrival_us, path.clone()));
            if hop.arrival_us == lower {
                break;
            }
            limit = hop.arrival_us.saturating_sub(1);
            path.pop();
        } else {
            visited[v] = true;
            stack.push((v, hop.arrival_us, ctx.adj[v].iter()));
        }
    }
    best
}

/// Contact Graph Routing (Time-Dependent Earliest-Arrival Dijkstra).
/// Returns the minimum-arrival-time path from `src` to `dst`, along with its arrival time.
pub(crate) fn cgr_earliest_arrival(
    ctx: RoutingContext<'_>,
    src: usize,
    dst: usize,
    start_us: u64,
    bytes: u64,
    deadline_us: u64,
) -> Option<(u64, Vec<ScheduledHop>)> {
    if src == dst {
        return Some((start_us, Vec::new()));
    }
    let num_nodes = ctx.num_nodes();
    let mut best = vec![u64::MAX; num_nodes];
    let mut parent: Vec<Option<(usize, ScheduledHop)>> = vec![None; num_nodes];
    let mut heap: BinaryHeap<Reverse<(u64, usize)>> = BinaryHeap::new();

    best[src] = start_us;
    heap.push(Reverse((start_us, src)));

    while let Some(Reverse((t, u))) = heap.pop() {
        if t > best[u] || t > deadline_us {
            continue;
        }
        if u == dst {
            break;
        }
        for &e_idx in &ctx.adj[u] {
            let v = ctx.edge_to[e_idx];
            if let Some(hop) = earliest_edge_tx(
                e_idx,
                &ctx.edge_contacts[e_idx],
                t,
                ctx.tx_free[e_idx],
                bytes,
                false,
            ) && hop.arrival_us <= deadline_us
                && hop.arrival_us < best[v]
            {
                best[v] = hop.arrival_us;
                parent[v] = Some((u, hop));
                heap.push(Reverse((hop.arrival_us, v)));
            }
        }
    }

    if best[dst] == u64::MAX {
        return None;
    }
    let mut hops = Vec::new();
    let mut cur = dst;
    while cur != src {
        let (prev, hop) = parent[cur]?;
        hops.push(hop);
        cur = prev;
    }
    hops.reverse();
    Some((best[dst], hops))
}

/// Static topological shortest path (minimum hops, tie-break by nominal edge cost).
pub(crate) fn static_shortest_next_hop(
    ctx: RoutingContext<'_>,
    edge_nominal_cost: &[u64],
    src: usize,
    dst: usize,
) -> Option<usize> {
    if src == dst {
        return None;
    }
    let num_nodes = ctx.num_nodes();
    let mut dist = vec![(usize::MAX, u64::MAX); num_nodes];
    let mut parent: Vec<Option<(usize, usize)>> = vec![None; num_nodes];
    let mut heap: BinaryHeap<Reverse<(usize, u64, usize)>> = BinaryHeap::new();

    dist[src] = (0, 0);
    heap.push(Reverse((0, 0, src)));

    while let Some(Reverse((hops, cost, u))) = heap.pop() {
        if (hops, cost) > dist[u] {
            continue;
        }
        if u == dst {
            break;
        }
        for &e_idx in &ctx.adj[u] {
            let v = ctx.edge_to[e_idx];
            let cand = (hops + 1, cost.saturating_add(edge_nominal_cost[e_idx]));
            if cand < dist[v] {
                dist[v] = cand;
                parent[v] = Some((u, e_idx));
                heap.push(Reverse((cand.0, cand.1, v)));
            }
        }
    }

    if dist[dst].0 == usize::MAX {
        return None;
    }
    let mut cur = dst;
    let mut first_edge = None;
    while cur != src {
        let (prev, e_idx) = parent[cur]?;
        first_edge = Some(e_idx);
        cur = prev;
    }
    first_edge
}
