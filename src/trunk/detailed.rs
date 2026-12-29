//! Detailed per-task expansion handlers for the trunk simulation engine.

use crate::sim_common::{SEED_SALT_GOLDEN, TaskClass, mix_u64 as mix};
use crate::trunk::cohort::{Event, Sim};
use crate::trunk::config::apportion;
use crate::trunk::engine::SubslotContext;

const DETAILED_OBJECT_APPOINTMENT_SALT: u64 = 0x4444;

impl Sim {
    pub(crate) fn expand_detailed(
        &mut self,
        ctx: SubslotContext,
        region: usize,
        class_counts: &[u64],
    ) -> Result<(), String> {
        // Expand into individual tasks with deterministic arrival times in [ctx.now, ctx.now + sub_us).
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
                        ^ DETAILED_OBJECT_APPOINTMENT_SALT,
                )?;
                for (obj_id, &on) in obj_counts.iter().enumerate() {
                    for i in 0..on {
                        let seq = self.next_seq;
                        self.next_seq += 1;
                        let off = mix(self.seed ^ seq.wrapping_mul(SEED_SALT_GOLDEN) ^ i)
                            % ctx.sub_us.max(1);
                        self.push(ctx.now + off, Event::StartTask { region, kind, obj_id, seq });
                    }
                }
            } else {
                for i in 0..cn {
                    let seq = self.next_seq;
                    self.next_seq += 1;
                    let off =
                        mix(self.seed ^ seq.wrapping_mul(SEED_SALT_GOLDEN) ^ i) % ctx.sub_us.max(1);
                    self.push(ctx.now + off, Event::StartTask { region, kind, obj_id: 0, seq });
                }
            }
        }
        Ok(())
    }
}
