//! Shared event dispatch and network/cache handlers for the trunk simulation engines.

use std::cmp::Reverse;

use crate::sim_common::cache::{placement, refresh_interval, refresh_reply, refresh_request};
use crate::sim_common::{
    CLASS_PROBS, TaskClass, US_PER_SEC, final_leg_for, leg_payload, mix_u64 as mix, wire_bytes_for,
};
use crate::trunk::cache::{CopyEntry, count_within_bound};
use crate::trunk::channel::SendRequest;
use crate::trunk::cohort::{Event, Sim};
use crate::trunk::config::{Engine, apportion};

const REGION_ORDER_SLOT_MUL: u64 = 0x9e37_79b9;
const REGION_ORDER_SUB_MUL: u64 = 0x85eb_ca6b;
const REGION_ORDER_REGION_MUL: u64 = 0xc2b2_ae35;
const SUBSLOT_APPOINTMENT_SALT: u64 = 0x2222;
const CLASS_APPOINTMENT_SALT: u64 = 0x3333;
const TICK_SEED_REGION_MUL: u64 = 1009;
const PULL_SEED_REGION_MUL: u64 = 2027;
const LEG_KEY_REGION_MUL: u64 = 131;
const LEG_KEY_KIND_MUL: u64 = 17;
const LEG_KEY_TIER_MUL: u64 = 7;
const LEG_KEY_LEG_MUL: u64 = 31;
const WAVE_ORDER_SHIFT: u64 = 48;

struct FillEvent {
    region: usize,
    id: usize,
    born: u64,
    charge: u64,
    stored: u64,
    base: u64,
}

#[derive(Clone, Copy)]
struct LegEvent {
    order: u64,
    region: usize,
    kind: TaskClass,
    size_tier: usize,
    leg: u64,
    count: u64,
    origin_start: u64,
    deadline_us: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct SubslotContext {
    pub(crate) now: u64,
    pub(crate) slot: usize,
    pub(crate) sub: usize,
    pub(crate) sub_us: u64,
    pub(crate) mid_t: u64,
}

impl Sim {
    pub(crate) fn run(&mut self) -> Result<(), String> {
        while let Some(Reverse((now, ev))) = self.events.pop() {
            self.process_event(now, ev)?;
        }
        Ok(())
    }

    fn process_event(&mut self, now: u64, ev: Event) -> Result<(), String> {
        match ev {
            Event::Tick { region } => self.handle_tick(now, region),
            Event::Pull { region, id, payload, stored, base } => {
                self.handle_pull(now, region, id, payload, stored, base)
            }
            Event::Fill { region, id, born, charge, stored, base } => {
                self.handle_fill(now, FillEvent { region, id, born, charge, stored, base })
            }
            Event::Subslot { slot, sub } => self.handle_subslot(now, slot, sub),
            Event::StartTask { region, kind, obj_id, seq } => {
                self.handle_start_task(now, region, kind, obj_id, seq);
                Ok(())
            }
            Event::Leg {
                order,
                region,
                kind,
                size_tier,
                leg,
                count,
                origin_start,
                deadline_us,
            } => self.handle_leg(
                now,
                LegEvent { order, region, kind, size_tier, leg, count, origin_start, deadline_us },
            ),
        }
    }

    fn handle_tick(&mut self, now: u64, region: usize) -> Result<(), String> {
        if self.region_policies[region] != "near" {
            return Ok(());
        }
        let ttl_us = self.c.ttl_s * US_PER_SEC;
        let version_us = self.c.version_s * US_PER_SEC;
        let horizon_end = (self.c.training_s + self.c.horizon_s) * US_PER_SEC;
        let ni = self.net_idx(region);
        let light_us = self.region_lights[region];
        for (id, stored) in placement(Some(&self.scores[region]), self.c.cache_bytes, 1024) {
            let Some((payload, base)) = refresh_request(
                self.caches[region].items.get(&id),
                now,
                ttl_us,
                version_us,
                stored,
                true,
                true,
            ) else {
                continue;
            };
            let key = self.seed ^ mix(now ^ (region as u64 * TICK_SEED_REGION_MUL + id as u64));
            let res = self.nets[ni].send_cohort(
                &self.c,
                &SendRequest {
                    now,
                    dir: 0,
                    count: 1,
                    payload: 128,
                    durable: true,
                    bg: true,
                    region,
                    light_us,
                    key,
                },
            )?;
            let pull = || Event::Pull { region, id, payload, stored, base };
            if res.survivors == 1 {
                self.push(res.first_arr, pull());
            } else if res.deferred_survivors == 1 {
                self.push(res.deferred_first_arr, pull());
            }
        }
        for s in &mut self.scores[region] {
            *s /= 2;
        }
        let next = now + refresh_interval(ttl_us);
        // Half-open refresh window: stop scheduling new mirror refreshes at the end of the
        // finite demand horizon and drain only already-scheduled work.
        if next < horizon_end {
            self.push(next, Event::Tick { region });
        }
        Ok(())
    }

    fn handle_pull(
        &mut self,
        now: u64,
        region: usize,
        id: usize,
        payload: u64,
        stored: u64,
        base: u64,
    ) -> Result<(), String> {
        let version_us = self.c.version_s * US_PER_SEC;
        let (payload, base) = refresh_reply(payload, base, stored, now / version_us);
        let ni = self.net_idx(region);
        if base != 0 {
            self.nets[ni].updates_attempted += 1;
        }
        let light_us = self.region_lights[region];
        let key = self.seed ^ mix(now ^ (region as u64 * PULL_SEED_REGION_MUL + id as u64));
        let res = self.nets[ni].send_cohort(
            &self.c,
            &SendRequest {
                now,
                dir: 1,
                count: 1,
                payload,
                durable: true,
                bg: true,
                region,
                light_us,
                key,
            },
        )?;
        let arr = if res.survivors == 1 {
            Some(res.first_arr)
        } else if res.deferred_survivors == 1 {
            Some(res.deferred_first_arr)
        } else {
            None
        };
        if let Some(t) = arr {
            let charge =
                wire_bytes_for(128, self.c.packet) + wire_bytes_for(payload, self.c.packet);
            self.push(t, Event::Fill { region, id, born: now, charge, stored, base });
        }
        Ok(())
    }

    fn handle_fill(&mut self, now: u64, fill: FillEvent) -> Result<(), String> {
        let ttl_us = self.c.ttl_s * US_PER_SEC;
        let version_us = self.c.version_s * US_PER_SEC;
        let FillEvent { region, id, born, charge, stored, base } = fill;
        let ni = self.net_idx(region);
        let is_dependent = base != 0;
        if is_dependent {
            self.nets[ni].updates_received += 1;
        }
        let cache = &mut self.caches[region];
        let installed = match CopyEntry::receive(
            cache.items.get(&id),
            now,
            born,
            ttl_us,
            version_us,
            stored,
            (charge, base),
        ) {
            Ok(entry) => cache.insert(
                id,
                entry,
                self.c.cache_bytes,
                &mut self.stats[region].storage_peak_bytes,
            ),
            Err(_) => false,
        };
        if is_dependent {
            if installed {
                self.nets[ni].updates_installed += 1;
                self.nets[ni].updates += 1;
            } else {
                self.nets[ni].updates_rejected += 1;
            }
        }
        Ok(())
    }

    fn handle_subslot(&mut self, now: u64, slot: usize, sub: usize) -> Result<(), String> {
        let slot_us = self.c.slot_s * US_PER_SEC;
        let subslots = self.c.subslots;
        let sub_us = slot_us / subslots as u64;
        let num_regions = self.c.regions.len();

        // Schedule the next subslot lazily to keep heap memory O(1) in horizon.
        if sub + 1 < subslots {
            let next_t =
                self.c.training_s * US_PER_SEC + slot as u64 * slot_us + (sub + 1) as u64 * sub_us;
            self.push(next_t, Event::Subslot { slot, sub: sub + 1 });
        } else if slot + 1 < self.num_slots {
            let next_t = self.c.training_s * US_PER_SEC + (slot + 1) as u64 * slot_us;
            self.push(next_t, Event::Subslot { slot: slot + 1, sub: 0 });
        }

        // Deterministic unbiased region order permutation per (slot, sub).
        let mut region_order: Vec<usize> = (0..num_regions).collect();
        region_order.sort_by_key(|&r| {
            mix(self.seed
                ^ (slot as u64).wrapping_mul(REGION_ORDER_SLOT_MUL)
                ^ (sub as u64).wrapping_mul(REGION_ORDER_SUB_MUL)
                ^ (r as u64).wrapping_mul(REGION_ORDER_REGION_MUL))
        });

        let sub_weights = vec![1.0f64; subslots];
        let mid_t = now + sub_us / 2;
        let ctx = SubslotContext { now, slot, sub, sub_us, mid_t };

        for (pos, &region) in region_order.iter().enumerate() {
            let slot_n = self.slot_totals[region][slot];
            if slot_n == 0 {
                continue;
            }
            let sub_counts = apportion(
                slot_n,
                &sub_weights,
                self.seed
                    ^ ((region as u64) << 40)
                    ^ ((slot as u64) << 8)
                    ^ SUBSLOT_APPOINTMENT_SALT,
            )?;
            let sub_n = sub_counts[sub];
            if sub_n == 0 {
                continue;
            }
            let class_counts = apportion(
                sub_n,
                &CLASS_PROBS,
                self.seed
                    ^ ((region as u64) << 40)
                    ^ ((slot as u64) << 12)
                    ^ ((sub as u64) << 4)
                    ^ CLASS_APPOINTMENT_SALT,
            )?;

            match self.engine {
                Engine::Detailed => self.expand_detailed(ctx, region, &class_counts)?,
                Engine::Cohort => self.expand_cohort(ctx, region, pos, &class_counts)?,
            }
        }
        Ok(())
    }

    fn handle_start_task(
        &mut self,
        now: u64,
        region: usize,
        kind: TaskClass,
        obj_id: usize,
        seq: u64,
    ) {
        self.handle_task_start(now, region, kind, obj_id, 1, seq);
    }

    fn handle_leg(&mut self, now: u64, leg_event: LegEvent) -> Result<(), String> {
        let LegEvent { order, region, kind, size_tier, leg, count, origin_start, deadline_us } =
            leg_event;
        if count == 0 {
            return Ok(());
        }
        if now.saturating_sub(origin_start) > deadline_us {
            self.stats[region].timed_out += count;
            return Ok(());
        }
        let final_leg = final_leg_for(kind);
        let dir = (leg % 2) as usize;
        let payload = leg_payload(kind, leg, size_tier);
        let durable = kind.is_async() || self.region_policies[region] == "near";
        let ni = self.net_idx(region);
        let light_us = self.region_lights[region];
        let key = mix(self.seed)
            ^ mix(origin_start
                ^ (region as u64 * LEG_KEY_REGION_MUL)
                ^ (kind.index() as u64 * LEG_KEY_KIND_MUL)
                ^ (size_tier as u64 * LEG_KEY_TIER_MUL)
                ^ (leg * LEG_KEY_LEG_MUL)
                ^ order);
        let res = self.nets[ni].send_cohort(
            &self.c,
            &SendRequest { now, dir, count, payload, durable, bg: false, region, light_us, key },
        )?;
        self.stats[region].dropped_queue += res.dropped_queue;
        self.stats[region].dropped_energy += res.dropped_energy;
        self.stats[region].dropped_outage += res.dropped_outage;
        self.stats[region].dropped_loss += res.dropped_loss;

        // Patience runs from task start. The public response is born only when
        // the final leg starts, and its expiry is exclusive for both waves.
        let completion_bound = if leg == final_leg && kind.is_public() {
            let ttl_us = self.c.ttl_s.saturating_mul(US_PER_SEC);
            if ttl_us == 0 {
                self.stats[region].timed_out += res.survivors + res.deferred_survivors;
                return Ok(());
            }
            let last_fresh = now.saturating_add(ttl_us) - 1;
            deadline_us.min(last_fresh.saturating_sub(origin_start))
        } else {
            deadline_us
        };

        // Process primary wave and optional post-blackout deferred wave.
        for (wave_idx, (surv, fa, la)) in [
            (res.survivors, res.first_arr, res.last_arr),
            (res.deferred_survivors, res.deferred_first_arr, res.deferred_last_arr),
        ]
        .into_iter()
        .enumerate()
        {
            if surv == 0 {
                continue;
            }
            let w_first = fa.saturating_sub(origin_start);
            let w_last = la.saturating_sub(origin_start);
            let passed = count_within_bound(w_first, w_last, surv, completion_bound);
            self.stats[region].timed_out += surv - passed;
            if leg == final_leg {
                if passed > 0 {
                    let w_last_pass = if passed == surv || surv == 1 || w_first >= w_last {
                        w_last.min(completion_bound)
                    } else {
                        let span = (w_last - w_first) as u128;
                        (w_first + (span * (passed - 1) as u128 / (surv - 1) as u128) as u64)
                            .min(completion_bound)
                    };
                    self.stats[region].record_remote(kind, passed, w_first, w_last_pass);
                }
            } else if passed > 0 {
                let next_arr = if passed == 1 || fa >= la {
                    fa
                } else {
                    let la_pass = if passed == surv {
                        la
                    } else {
                        let span = (la - fa) as u128;
                        fa + (span * (passed - 1) as u128 / (surv - 1) as u128) as u64
                    };
                    fa + (la_pass - fa) / 2
                };
                self.push(
                    next_arr,
                    Event::Leg {
                        order: order ^ ((wave_idx as u64) << WAVE_ORDER_SHIFT),
                        region,
                        kind,
                        size_tier,
                        leg: leg + 1,
                        count: passed,
                        origin_start,
                        deadline_us,
                    },
                );
            }
        }
        Ok(())
    }
}
