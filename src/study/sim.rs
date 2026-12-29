//! Deterministic study event loop for regional cache, network, and task state machines.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use serde::{Deserialize, Serialize};

use crate::sim_common::cache::{placement, refresh_interval, refresh_reply, refresh_request};
use crate::sim_common::{
    NUM_OBJECTS, TaskClass, US_PER_SEC, external_ranks, final_leg_for, leg_payload, mix_u64 as mix,
};
use crate::study::model::{
    Cache, Config, CopyEntry, Event, Net, PREFETCH_REQUEST_PAYLOAD, SendOptions, StudyMode,
    TICK_VALIDATION_PAYLOAD, Task, object_size, prefetch_fill_charge, pull_response_charge,
};

const TASK_SEED_STRIDE: u64 = 100_000_000;
const REGION_SEED_STRIDE: u64 = 1_000_000;
const TASK_INDEX_SEED_STRIDE: u64 = 10;
const KIND_SEED_K: u64 = 1;
const USER_SEED_K: u64 = 2;
const OBJECT_SEED_K: u64 = 3;
const REUSE_SEED_K: u64 = 4;
const OBJECT_SHIFT: usize = NUM_OBJECTS / 2;
// Keep the draw independent of policy so matched transfers use the same loss sample.
#[derive(Clone, Copy)]
pub(super) enum Transfer {
    Demand = 1,
    RefreshRequest,
    RefreshReply,
    PrefetchRequest,
    PrefetchReply,
}

pub(super) fn loss_key(seed: u64, region: u64, kind: Transfer, fields: &[u64]) -> u64 {
    // An ordered fold avoids cancelling identical seed and event values with XOR.
    [seed, region, kind as u64]
        .iter()
        .chain(fields)
        .fold(0, |state, &field| crate::sim_common::splitmix64(state.wrapping_add(field)))
}
const LOCAL_US_PER_MS: u64 = 1000;
const RANDOM_OBJECT_PROBES: u64 = 4;

#[derive(Serialize, Deserialize, Default)]
pub(crate) struct State {
    region: u64,
    pub(crate) net: Net,
    pub(crate) cache: Cache,
    pub(crate) tasks: Vec<Task>,
    pub(crate) events: BinaryHeap<Reverse<(u64, Event)>>,
    pub(crate) scores: Vec<u64>,
}

struct FillData {
    user: usize,
    id: usize,
    born_us: u64,
    charge: u64,
    stored: u64,
    base_version: u64,
}

#[derive(Clone, Copy)]
struct RunContext<'a> {
    config: &'a Config,
    seed: u64,
    mode: StudyMode,
    packet_fidelity: bool,
    last_task_start: u64,
}

impl State {
    fn push(&mut self, t: u64, e: Event) {
        self.events.push(Reverse((t, e)))
    }

    pub(crate) fn init(c: &Config, seed: u64, region: u64) -> Result<Self, String> {
        c.validate("study")?;
        let ranks = if c.external { Some(external_ranks()?) } else { None };
        let total_rank = match ranks.as_deref() {
            Some(ranks) => {
                let sum: u64 = ranks.iter().sum();
                if ranks.is_empty() || sum == 0 {
                    return Err("data/ranks.json has no positive rank weights".into());
                }
                sum
            }
            None => 0,
        };
        let mut s = Self { region, scores: vec![0; NUM_OBJECTS], ..Default::default() };
        let mut last = vec![None; c.users];
        let seed_base = u128::from(seed) * u128::from(TASK_SEED_STRIDE)
            + u128::from(region) * u128::from(REGION_SEED_STRIDE);
        let seed_span =
            seed_base + u128::from(c.tasks as u64) * u128::from(TASK_INDEX_SEED_STRIDE) + 1_000;
        if seed_span > u128::from(u64::MAX) {
            return Err("seed, region, or task count overflows the task PRNG seed space".into());
        }
        for i in 0..c.tasks {
            let at = (c.training_s + i as u64 * c.interval_s) * US_PER_SEC;
            let r = |k| {
                let mixed = seed_base
                    + u128::from(i as u64) * u128::from(TASK_INDEX_SEED_STRIDE)
                    + u128::from(k);
                mix(mixed as u64)
            };
            let class = match r(KIND_SEED_K) % 100 {
                0..=54 => TaskClass::Read,
                55..=64 => TaskClass::Search,
                65..=74 => TaskClass::Private,
                75..=84 => TaskClass::Write,
                85..=94 => TaskClass::Async,
                _ => TaskClass::Service,
            };
            let user = (r(USER_SEED_K) % c.users as u64) as usize;
            let mut id = if let Some(ranks) = ranks.as_deref() {
                let u = r(OBJECT_SEED_K) % total_rank;
                let mut v = 0;
                let position = ranks.iter().position(|&x| {
                    v += x;
                    u < v
                });
                position.ok_or_else(|| "failed to map rank draw to an object id".to_string())?
            } else if c.uniform {
                (r(OBJECT_SEED_K) % NUM_OBJECTS as u64) as usize
            } else {
                (NUM_OBJECTS as f64 * (r(OBJECT_SEED_K) as f64 / u64::MAX as f64).powi(4)) as usize
                    % NUM_OBJECTS
            };
            if !c.external && !c.uniform {
                if c.shift && i >= c.tasks / 2 {
                    id = (id + OBJECT_SHIFT) % NUM_OBJECTS;
                }
                if let Some(prev) = last[user]
                    && r(REUSE_SEED_K) % RANDOM_OBJECT_PROBES == 0
                {
                    id = (prev + 1) % NUM_OBJECTS;
                }
            }
            if class.is_public() {
                last[user] = Some(id);
            }
            s.tasks.push(Task { start: at, class, id, user: user + 1, ..Default::default() });
            s.push(at, Event::Start { task_idx: i });
        }
        s.push(0, Event::Tick);
        Ok(s)
    }

    pub(crate) fn run(
        &mut self,
        c: &Config,
        seed: u64,
        mode: StudyMode,
        packet_fidelity: bool,
        until: u64,
    ) {
        let Some(last_task) = self.tasks.last() else {
            return;
        };
        let ctx =
            RunContext { config: c, seed, mode, packet_fidelity, last_task_start: last_task.start };
        while self.events.peek().is_some_and(|e| e.0.0 <= until) {
            let Some(Reverse((now, ev))) = self.events.pop() else {
                break;
            };
            self.handle_event(&ctx, now, ev);
        }
        self.net.metrics.energy_j = self.net.metrics.total_bytes as f64 * c.joules_byte;
    }

    fn handle_event(&mut self, ctx: &RunContext<'_>, now: u64, ev: Event) {
        match ev {
            Event::Tick => self.handle_tick(ctx, now),
            Event::Pull { id, payload, stored, base_version } => {
                self.handle_pull(ctx, now, id, payload, stored, base_version)
            }
            Event::Fill { user, id, born_us, charge, stored, base_version } => self.handle_fill(
                ctx,
                now,
                FillData { user, id, born_us, charge, stored, base_version },
            ),
            Event::Start { task_idx } => self.handle_start(ctx, now, task_idx),
            Event::Leg { task_idx, leg } => self.handle_leg(ctx, now, task_idx, leg),
            Event::Answer { task_idx, born_us } => self.handle_answer(ctx, now, task_idx, born_us),
            Event::Prefetch { user, id } => self.handle_prefetch(ctx, now, user, id),
            Event::LegPref { user, id, created_us } => {
                self.handle_leg_pref(ctx, now, user, id, created_us)
            }
        }
    }

    fn handle_tick(&mut self, ctx: &RunContext<'_>, now: u64) {
        let c = ctx.config;
        let mode = ctx.mode;
        if !mode.mirror() {
            return;
        }
        let ttl = c.ttl_s * US_PER_SEC;
        let version = c.version_s * US_PER_SEC;
        let scores = mode.adaptive().then_some(self.scores.as_slice());
        for (id, stored) in placement(scores, c.cache_bytes, mode.object_index_bytes()) {
            let reuse = mode.uses_existing_cache();
            let Some((payload, base)) = refresh_request(
                self.cache.items.get(&(0, id)),
                now,
                ttl,
                version,
                stored,
                reuse && mode.uses_dedup(),
                reuse && mode.uses_delta(),
            ) else {
                continue;
            };
            let key = loss_key(ctx.seed, self.region, Transfer::RefreshRequest, &[now, id as u64]);
            if let Some(t) = self.net.send(
                c,
                now,
                0,
                TICK_VALIDATION_PAYLOAD,
                SendOptions {
                    durable: true,
                    background: true,
                    key,
                    packet_fidelity: ctx.packet_fidelity,
                },
            ) {
                self.push(t, Event::Pull { id, payload, stored, base_version: base })
            }
        }
        for x in &mut self.scores {
            *x /= 2
        }
        let next = now + refresh_interval(ttl);
        if next <= ctx.last_task_start && mode.refresh_enabled() {
            self.push(next, Event::Tick)
        }
    }

    fn handle_pull(
        &mut self,
        ctx: &RunContext<'_>,
        now: u64,
        id: usize,
        payload: u64,
        stored: u64,
        base_version: u64,
    ) {
        let c = ctx.config;
        let version = c.version_s * US_PER_SEC;
        let (payload, base_version) = refresh_reply(payload, base_version, stored, now / version);
        if base_version != 0 {
            self.net.metrics.updates_attempted += 1;
        }
        let key = loss_key(ctx.seed, self.region, Transfer::RefreshReply, &[now, id as u64]);
        if let Some(t) = self.net.send(
            c,
            now,
            1,
            payload,
            SendOptions {
                durable: true,
                background: true,
                key,
                packet_fidelity: ctx.packet_fidelity,
            },
        ) {
            self.push(
                t,
                Event::Fill {
                    user: 0,
                    id,
                    born_us: now,
                    charge: pull_response_charge(payload, c.packet),
                    stored,
                    base_version,
                },
            )
        }
    }

    fn handle_fill(&mut self, ctx: &RunContext<'_>, now: u64, fill: FillData) {
        let c = ctx.config;
        let ttl = c.ttl_s * US_PER_SEC;
        let version = c.version_s * US_PER_SEC;
        let FillData { user, id, born_us, charge, stored, base_version } = fill;
        let key = (user, id);
        let is_dependent = base_version != 0;
        if is_dependent {
            self.net.metrics.updates_received += 1;
        }
        let installed = match CopyEntry::receive(
            self.cache.items.get(&key),
            now,
            born_us,
            ttl,
            version,
            stored,
            (charge, base_version),
        ) {
            Ok(entry) => self.cache.insert(
                key,
                entry,
                c.cache_bytes,
                &mut self.net.metrics.storage_peak_bytes,
            ),
            Err(_) => false,
        };
        if is_dependent {
            if installed {
                self.net.metrics.updates_installed += 1;
                self.net.metrics.updates += 1;
            } else {
                self.net.metrics.updates_rejected += 1;
            }
        }
    }

    fn handle_start(&mut self, ctx: &RunContext<'_>, now: u64, task_idx: usize) {
        let c = ctx.config;
        let mode = ctx.mode;
        let mirror = mode.mirror();
        let adaptive = mode.adaptive();
        let personal = mode.personal();
        let local = c.local_ms * LOCAL_US_PER_MS;
        let ttl = c.ttl_s * US_PER_SEC;
        let task = &mut self.tasks[task_idx];
        let id = task.id;
        let class = task.class;
        let user = task.user;
        let public = class.is_public();
        let namespace = if mirror { 0 } else { user };
        if public && adaptive {
            self.scores[id] += 1
        }
        let eligible = (mirror || personal)
            && public
            && (class == TaskClass::Read || (mirror && !mode.is_popular() && !mode.is_no_index()));
        let hit = self
            .cache
            .items
            .get_mut(&(namespace, id))
            .filter(|x| eligible && x.is_servable(now, local, ttl));
        if mode == StudyMode::Local || class.is_service() || hit.is_some() {
            if local > c.deadline_us(class) {
                self.net.metrics.timeouts += 1;
                return;
            }
            task.wait = Some(local);
            task.local = true;
            self.net.metrics.compute_us += local;
            if let Some(x) = hit {
                x.last = now;
                self.net.metrics.used_background_bytes += x.charge;
                x.charge = 0;
                let age = now + local - x.born;
                task.age = Some(age);
                if x.received > now || age >= ttl {
                    self.net.metrics.violations += 1
                }
            }
            if mode == StudyMode::Predict && public {
                self.push(now + local, Event::Prefetch { user, id: (id + 1) % NUM_OBJECTS })
            }
        } else {
            self.push(now, Event::Leg { task_idx, leg: 0 })
        }
    }

    fn handle_leg(&mut self, ctx: &RunContext<'_>, now: u64, task_idx: usize, leg: u64) {
        let c = ctx.config;
        let mode = ctx.mode;
        let task = &self.tasks[task_idx];
        let class = task.class;
        let start = task.start;
        let id = task.id;
        let timeout = c.deadline_us(class);
        if now - start > timeout {
            self.net.metrics.timeouts += 1;
            return;
        }
        // Search followed by a dependent read on an established connection.
        let final_leg = final_leg_for(class);
        let dir = (leg % 2) as usize;
        let payload = leg_payload(class, leg, id % 4);
        let key = loss_key(ctx.seed, self.region, Transfer::Demand, &[task_idx as u64, leg]);
        if let Some(arrival) = self.net.send(
            c,
            now,
            dir,
            payload,
            SendOptions {
                durable: mode.durable() || class.is_async(),
                background: false,
                key,
                packet_fidelity: ctx.packet_fidelity,
            },
        ) {
            if leg == final_leg {
                if arrival - start <= timeout {
                    self.push(arrival, Event::Answer { task_idx, born_us: now })
                } else {
                    self.net.metrics.timeouts += 1
                }
            } else {
                self.push(arrival, Event::Leg { task_idx, leg: leg + 1 })
            }
        }
    }

    fn handle_answer(&mut self, ctx: &RunContext<'_>, now: u64, task_idx: usize, born_us: u64) {
        let c = ctx.config;
        let mode = ctx.mode;
        let ttl = c.ttl_s * US_PER_SEC;
        let version = c.version_s * US_PER_SEC;
        let task = &mut self.tasks[task_idx];
        let id = task.id;
        let user = task.user;
        let class = task.class;
        let start = task.start;
        let age = now - born_us;
        if class.is_public() && age >= ttl {
            self.net.metrics.expired += 1;
            return;
        }
        task.wait = Some(now - start);
        if class.has_object_catalog() {
            task.age = Some(age)
        }
        if mode.personal() && class.is_public() {
            self.cache.insert(
                (user, id),
                CopyEntry {
                    born: born_us,
                    received: now,
                    version: born_us / version,
                    charge: 0,
                    last: now,
                    stored: object_size(id),
                },
                c.cache_bytes,
                &mut self.net.metrics.storage_peak_bytes,
            );
            if mode == StudyMode::Predict {
                self.push(now, Event::Prefetch { user, id: (id + 1) % NUM_OBJECTS })
            }
        }
    }

    fn handle_prefetch(&mut self, ctx: &RunContext<'_>, now: u64, user: usize, id: usize) {
        let c = ctx.config;
        let ttl = c.ttl_s * US_PER_SEC;
        if self.cache.items.get(&(user, id)).is_some_and(|x| now < x.born + ttl) {
            return;
        }
        let key = loss_key(
            ctx.seed,
            self.region,
            Transfer::PrefetchRequest,
            &[now, user as u64, id as u64],
        );
        if let Some(a) = self.net.send(
            c,
            now,
            0,
            PREFETCH_REQUEST_PAYLOAD,
            SendOptions {
                durable: false,
                background: true,
                key,
                packet_fidelity: ctx.packet_fidelity,
            },
        ) {
            self.push(a, Event::LegPref { user, id, created_us: now })
        }
    }

    fn handle_leg_pref(
        &mut self,
        ctx: &RunContext<'_>,
        now: u64,
        user: usize,
        id: usize,
        created_us: u64,
    ) {
        let c = ctx.config;
        let n = object_size(id);
        if let Some(a) = self.net.send(
            c,
            now,
            1,
            n,
            SendOptions {
                durable: false,
                background: true,
                key: loss_key(
                    ctx.seed,
                    self.region,
                    Transfer::PrefetchReply,
                    &[created_us, user as u64, id as u64],
                ),
                packet_fidelity: ctx.packet_fidelity,
            },
        ) {
            self.push(
                a,
                Event::Fill {
                    user,
                    id,
                    born_us: now,
                    charge: prefetch_fill_charge(n, c.packet),
                    stored: n,
                    base_version: 0,
                },
            )
        }
    }
}
