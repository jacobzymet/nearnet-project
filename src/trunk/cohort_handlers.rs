//! Cohort-aggregated event handlers for the trunk simulation engine.

use crate::sim_common::{NUM_CLASSES, TaskClass};
use crate::trunk::cohort::{Event, Sim};
use crate::trunk::config::apportion;
use crate::trunk::engine::SubslotContext;

const COHORT_OBJECT_APPOINTMENT_SALT: u64 = 0x4444;
const COHORT_LEG_ORDER_STRIDE: u64 = 32;
const COHORT_LEG_CLASS_STRIDE: u64 = 4;

impl Sim {
    pub(crate) fn expand_cohort(
        &mut self,
        ctx: SubslotContext,
        region: usize,
        pos: usize,
        class_counts: &[u64],
    ) -> Result<(), String> {
        // Aggregate misses by (class, size_tier) while evaluating the exact 64-object cache.
        let mut miss_tiers = [[0u64; 4]; NUM_CLASSES];

        for (index, &cn) in class_counts.iter().enumerate() {
            if cn == 0 {
                continue;
            }
            let kind = TaskClass::from_index(index)?;
            if kind.has_object_catalog() {
                let obj_counts = apportion(
                    cn,
                    &self.obj_weights,
                    self.seed
                        ^ ((region as u64) << 40)
                        ^ ((ctx.slot as u64) << 12)
                        ^ ((ctx.sub as u64) << 4)
                        ^ (index as u64)
                        ^ COHORT_OBJECT_APPOINTMENT_SALT,
                )?;
                for (obj_id, &on) in obj_counts.iter().enumerate() {
                    if on > 0 && self.start_needs_remote(ctx.mid_t, region, kind, obj_id, on) {
                        miss_tiers[index][obj_id % 4] += on;
                    }
                }
            } else if self.start_needs_remote(ctx.mid_t, region, kind, 0, cn) {
                miss_tiers[index][0] += cn;
            }
        }

        for (index, tiers) in miss_tiers.iter().enumerate() {
            let kind = TaskClass::from_index(index)?;
            let deadline_us = self.deadline_us(kind);
            for (tier, &m) in tiers.iter().enumerate() {
                if m == 0 {
                    continue;
                }
                let order = (pos as u64) * COHORT_LEG_ORDER_STRIDE
                    + (index as u64) * COHORT_LEG_CLASS_STRIDE
                    + tier as u64;
                self.push(
                    ctx.mid_t,
                    Event::Leg {
                        order,
                        region,
                        kind,
                        size_tier: tier,
                        leg: 0,
                        count: m,
                        origin_start: ctx.mid_t,
                        deadline_us,
                    },
                );
            }
        }
        Ok(())
    }
}
