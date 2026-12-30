//! Trunk simulation state, event queue, seeded scheduling helpers, and task-start handling.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::sim_common::{NUM_OBJECTS, SEED_SALT_GOLDEN, TaskClass, US_PER_SEC, mix_u64, u01};
use crate::trunk::cache::{Cache, LatencyHist, RegionStats};
use crate::trunk::channel::{Net, NetBudget};
use crate::trunk::config::{
    CaseConfig, Engine, TrunkMode, apportion, object_weights, partition_u64,
};

const SLOT_WEIGHT_SEED_MUL: u64 = 1_000_003;
const SLOT_WEIGHT_REGION_MUL: u64 = 100_003;
const SLOT_APPOINTMENT_SALT: u64 = 0x1111;

#[derive(Ord, PartialOrd, Eq, PartialEq, Debug)]
pub(crate) enum Event {
    Fill {
        region: usize,
        id: usize,
        born: u64,
        charge: u64,
        stored: u64,
        base: u64,
    },
    Pull {
        region: usize,
        id: usize,
        payload: u64,
        stored: u64,
        base: u64,
    },
    Tick {
        region: usize,
    },
    Subslot {
        slot: usize,
        sub: usize,
    },
    StartTask {
        region: usize,
        kind: TaskClass,
        obj_id: usize,
        seq: u64,
    },
    Leg {
        order: u64,
        region: usize,
        kind: TaskClass,
        size_tier: usize,
        leg: u64,
        count: u64,
        origin_start: u64,
        deadline_us: u64,
    },
}

pub(crate) struct Sim {
    pub(crate) c: CaseConfig,
    pub(crate) seed: u64,
    pub(crate) engine: Engine,
    pub(crate) mode: TrunkMode,
    pub(crate) region_policies: Vec<String>,
    pub(crate) region_lights: Vec<u64>,
    pub(crate) nets: Vec<Net>, // len 1 for SharedFifo, len R for MatchedIndependent
    pub(crate) caches: Vec<Cache>,
    pub(crate) scores: Vec<[u64; NUM_OBJECTS]>,
    pub(crate) stats: Vec<RegionStats>,
    pub(crate) events: BinaryHeap<Reverse<(u64, Event)>>,
    pub(crate) slot_totals: Vec<Vec<u64>>, // [region][slot]
    pub(crate) obj_weights: [f64; NUM_OBJECTS],
    pub(crate) num_slots: usize,
    pub(crate) max_event_queue_len: usize,
    pub(crate) next_seq: u64,
}

impl Sim {
    pub(crate) fn new(
        c: CaseConfig,
        seed: u64,
        policy: &str,
        mode: TrunkMode,
        engine: Engine,
    ) -> Result<Self, String> {
        if let Some(field) = c.first_invalid_field() {
            return Err(format!("config parameters out of range: {field}"));
        }
        let num_regions = c.regions.len();
        let num_slots = (c.horizon_s / c.slot_s) as usize;
        if num_slots == 0 {
            return Err("simulation horizon yields zero slots".into());
        }

        let region_policies: Vec<String> = c
            .regions
            .iter()
            .map(|r| {
                if policy == "mixed" {
                    r.policy.clone().unwrap_or_else(|| "direct".to_string())
                } else {
                    policy.to_string()
                }
            })
            .collect();

        let region_lights: Vec<u64> =
            c.regions.iter().map(|r| r.light_s.unwrap_or(c.light_s) * US_PER_SEC).collect();

        let max_energy_bytes = (c.energy_j / c.joules_byte).floor() as u64;
        let nets = match mode {
            TrunkMode::SharedFifo => vec![Net::new(
                NetBudget {
                    up_bps: c.up_bps,
                    down_bps: c.down_bps,
                    queue_bytes: c.queue_bytes,
                    energy_j: c.energy_j,
                    max_energy_bytes,
                },
                num_regions,
            )],
            TrunkMode::MatchedIndependent => {
                let total_users: f64 = c.regions.iter().map(|r| r.users as f64).sum();
                let shares: Vec<f64> = c
                    .regions
                    .iter()
                    .map(|r| r.capacity_share.unwrap_or(r.users as f64 / total_users))
                    .collect();
                let ups = partition_u64(c.up_bps, &shares)?;
                let downs = partition_u64(c.down_bps, &shares)?;
                let queues = partition_u64(c.queue_bytes, &shares)?;
                let ebytes = partition_u64(max_energy_bytes, &shares)?;
                if ups.contains(&0) || downs.contains(&0) {
                    return Err(
                        "matched_independent capacity partition assigned 0 bps to a region".into(),
                    );
                }
                if ups.iter().sum::<u64>() != c.up_bps {
                    return Err("up_bps partition did not conserve capacity".into());
                }
                if downs.iter().sum::<u64>() != c.down_bps {
                    return Err("down_bps partition did not conserve capacity".into());
                }
                if queues.iter().sum::<u64>() != c.queue_bytes {
                    return Err("queue_bytes partition did not conserve capacity".into());
                }
                if ebytes.iter().sum::<u64>() != max_energy_bytes {
                    return Err("energy partition did not conserve capacity".into());
                }
                (0..num_regions)
                    .map(|r| {
                        Net::new(
                            NetBudget {
                                up_bps: ups[r],
                                down_bps: downs[r],
                                queue_bytes: queues[r],
                                energy_j: ebytes[r] as f64 * c.joules_byte,
                                max_energy_bytes: ebytes[r],
                            },
                            num_regions,
                        )
                    })
                    .collect()
            }
        };

        // Precompute deterministic per-region per-slot task counts (identical for detailed & cohort).
        let mut slot_totals = Vec::with_capacity(num_regions);
        for (r, spec) in c.regions.iter().enumerate() {
            let total_tasks =
                ((spec.users as f64) * (c.tasks_per_user as f64) * spec.demand_mult).round() as u64;
            let mut weights = Vec::with_capacity(num_slots);
            for s in 0..num_slots {
                let t_s = s as u64 * c.slot_s;
                let mut w = 1.0f64;
                if let Some(burst) = &spec.burst
                    && t_s >= burst.start_s
                    && t_s < burst.end_s
                {
                    w *= burst.mult;
                }
                // Mild deterministic slot-level Poisson-scaled fluctuation (decays as 1/sqrt(mu)).
                let mu = (total_tasks as f64 / num_slots as f64).max(1.0);
                let cv = (1.0 / mu.sqrt()).min(0.30);
                let z = u01(mix_u64(
                    seed * SLOT_WEIGHT_SEED_MUL + r as u64 * SLOT_WEIGHT_REGION_MUL + s as u64,
                )) * 2.0
                    - 1.0;
                w *= (1.0 + cv * z).max(0.05);
                weights.push(w);
            }
            let counts = apportion(
                total_tasks,
                &weights,
                seed.wrapping_mul(SEED_SALT_GOLDEN) ^ ((r as u64) << 32) ^ SLOT_APPOINTMENT_SALT,
            )?;
            if counts.iter().sum::<u64>() != total_tasks {
                return Err("slot task apportionment did not conserve tasks".into());
            }
            slot_totals.push(counts);
        }

        let obj_weights = object_weights(&c)?;
        let hist = LatencyHist::new(c.local_ms * 1000);
        let mut sim = Self {
            c,
            seed,
            engine,
            mode,
            region_policies,
            region_lights,
            nets,
            caches: (0..num_regions).map(|_| Cache::default()).collect(),
            scores: vec![[0u64; NUM_OBJECTS]; num_regions],
            stats: (0..num_regions)
                .map(|_| RegionStats { hist: hist.clone(), ..Default::default() })
                .collect(),
            events: BinaryHeap::new(),
            slot_totals,
            obj_weights,
            num_slots,
            max_event_queue_len: 0,
            next_seq: 1,
        };

        for r in 0..num_regions {
            if sim.region_policies[r] == "near" {
                sim.push(0, Event::Tick { region: r });
            }
        }
        let first_t = sim.c.training_s * US_PER_SEC;
        sim.push(first_t, Event::Subslot { slot: 0, sub: 0 });
        Ok(sim)
    }

    pub(crate) fn push(&mut self, t: u64, ev: Event) {
        self.events.push(Reverse((t, ev)));
        if self.events.len() > self.max_event_queue_len {
            self.max_event_queue_len = self.events.len();
        }
    }

    pub(crate) fn net_idx(&self, region: usize) -> usize {
        match self.mode {
            TrunkMode::SharedFifo => 0,
            TrunkMode::MatchedIndependent => region,
        }
    }

    pub(crate) fn deadline_us(&self, kind: TaskClass) -> u64 {
        (if kind.is_async() { self.c.async_deadline_s } else { self.c.patience_s }) * US_PER_SEC
    }

    /// Account for starts in either engine. Only misses need a network leg.
    pub(crate) fn start_needs_remote(
        &mut self,
        now: u64,
        region: usize,
        kind: TaskClass,
        obj_id: usize,
        count: u64,
    ) -> bool {
        if count == 0 {
            return false;
        }
        let mirror = self.region_policies[region] == "near";
        let local_us = self.c.local_ms * 1000;
        let ttl_us = self.c.ttl_s * US_PER_SEC;
        self.stats[region].tasks_started += count;
        self.stats[region].class_started[kind.index()] += count;
        let public = kind.is_public();
        if public {
            self.stats[region].public_eligible += count;
            if mirror {
                self.scores[region][obj_id] = self.scores[region][obj_id].saturating_add(count);
            }
        }

        let ni = self.net_idx(region);
        let deadline_us = self.deadline_us(kind);
        let hit = self.caches[region]
            .items
            .get_mut(&obj_id)
            .filter(|entry| mirror && public && entry.is_servable(now, local_us, ttl_us));
        if !kind.is_service() && hit.is_none() {
            return true;
        }
        if local_us > deadline_us {
            self.stats[region].timed_out += count;
            return false;
        }
        if let Some(entry) = hit {
            entry.last = now;
            if entry.received > now || now + local_us >= entry.born.saturating_add(ttl_us) {
                self.stats[region].violations += count;
            }
            self.nets[ni].used_background_bytes += std::mem::take(&mut entry.charge);
        }
        self.stats[region].record_local(kind, count, local_us);
        false
    }

    pub(crate) fn handle_task_start(
        &mut self,
        now: u64,
        region: usize,
        kind: TaskClass,
        obj_id: usize,
        count: u64,
        order: u64,
    ) {
        if !self.start_needs_remote(now, region, kind, obj_id, count) {
            return;
        }
        let deadline_us = self.deadline_us(kind);
        self.push(
            now,
            Event::Leg {
                order,
                region,
                kind,
                size_tier: obj_id % 4,
                leg: 0,
                count,
                origin_start: now,
                deadline_us,
            },
        );
    }
}
