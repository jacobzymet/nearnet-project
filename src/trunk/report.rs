//! Trunk JSON summary builder and conservation invariant checks.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::sim_common::{CLASS_NAMES, NUM_CLASSES, US_PER_SEC};
use crate::trunk::cohort::Sim;

impl Sim {
    pub(crate) fn summarize(&self, case_name: &str, policy: &str) -> Result<Value, String> {
        let num_regions = self.c.regions.len();
        let total_users: u64 = self.c.regions.iter().map(|r| r.users).sum();

        let mut total_started = 0u64;
        let mut total_local = 0u64;
        let mut total_remote = 0u64;
        let mut total_dq = 0u64;
        let mut total_de = 0u64;
        let mut total_do = 0u64;
        let mut total_dl = 0u64;
        let mut total_to = 0u64;
        let mut total_landmarks = [0u64; 4];
        let mut total_violations = 0u64;
        let mut region_comp_fracs = Vec::with_capacity(num_regions);
        let mut region_3600_fracs = Vec::with_capacity(num_regions);
        let mut region_byte_per_task = Vec::with_capacity(num_regions);
        let mut regions_json = Vec::with_capacity(num_regions);

        let mut agg_bytes = 0u64;
        let mut agg_up = 0u64;
        let mut agg_down = 0u64;
        let mut agg_demand = 0u64;
        let mut agg_bg = 0u64;
        let mut agg_seed = 0u64;
        let mut agg_used_bg = 0u64;
        let mut agg_updates = 0u64;
        let mut agg_updates_attempted = 0u64;
        let mut agg_updates_received = 0u64;
        let mut agg_updates_installed = 0u64;
        let mut agg_updates_rejected = 0u64;
        let mut agg_q_peak = 0u64;
        let mut agg_max_pending = 0usize;
        let mut agg_wait_sum = 0u128;
        let mut agg_wait_count = 0u64;
        let mut agg_wait_max = 0u64;
        let mut agg_energy_budget = 0.0f64;
        let mut agg_max_energy_bytes = 0u64;

        for net in &self.nets {
            agg_bytes += net.total_bytes;
            agg_up += net.up_bytes;
            agg_down += net.down_bytes;
            agg_demand += net.demand_bytes;
            agg_bg += net.background_bytes;
            agg_seed += net.seed_bytes;
            agg_used_bg += net.used_background_bytes;
            agg_updates += net.updates;
            agg_updates_attempted += net.updates_attempted;
            agg_updates_received += net.updates_received;
            agg_updates_installed += net.updates_installed;
            agg_updates_rejected += net.updates_rejected;
            agg_q_peak += net.links[0].queue_peak.max(net.links[1].queue_peak);
            agg_max_pending =
                agg_max_pending.max(net.links[0].max_pending_len).max(net.links[1].max_pending_len);
            agg_wait_sum += net.links[0].wait_sum_us + net.links[1].wait_sum_us;
            agg_wait_count += net.links[0].wait_count + net.links[1].wait_count;
            agg_wait_max = agg_wait_max.max(net.links[0].wait_max_us).max(net.links[1].wait_max_us);
            agg_energy_budget += net.budget.energy_j;
            agg_max_energy_bytes += net.budget.max_energy_bytes;
        }

        let mut region_sum_bytes = 0u64;
        let mut all_conserved = true;

        for r in 0..num_regions {
            let st = &self.stats[r];
            let comp = st.completed_total();
            let accounted = comp
                + st.dropped_queue
                + st.dropped_energy
                + st.dropped_outage
                + st.dropped_loss
                + st.timed_out;
            let class_start_sum: u64 = st.class_started.iter().sum();
            let class_comp_sum: u64 = st.class_completed.iter().sum();
            let deadline_mono = st.within_landmarks[0] <= st.within_landmarks[1]
                && st.within_landmarks[1] <= st.within_landmarks[2]
                && st.within_landmarks[2] <= st.within_landmarks[3]
                && st.within_landmarks[3] == comp;
            let causal_ok =
                st.completed_remote == 0 || st.min_remote_latency_us >= 6 * self.region_lights[r];
            let storage_ok = self.stats[r].storage_peak_bytes <= self.c.cache_bytes;
            let region_ok = accounted == st.tasks_started
                && class_start_sum == st.tasks_started
                && class_comp_sum == comp
                && deadline_mono
                && causal_ok
                && storage_ok
                && st.violations == 0;
            all_conserved &= region_ok;

            let ni = self.net_idx(r);
            let r_dem_bytes = self.nets[ni].region_demand_bytes[r];
            let r_bg_bytes = self.nets[ni].region_bg_bytes[r];
            let r_tot_bytes = r_dem_bytes + r_bg_bytes;
            region_sum_bytes += r_tot_bytes;

            let denom = st.tasks_started.max(1) as f64;
            let comp_frac = comp as f64 / denom;
            let f_1s = st.within_landmarks[0] as f64 / denom;
            let f_60s = st.within_landmarks[1] as f64 / denom;
            let f_3600s = st.within_landmarks[2] as f64 / denom;
            let f_86400s = st.within_landmarks[3] as f64 / denom;
            let pub_local_frac = if st.public_eligible > 0 {
                st.public_local as f64 / st.public_eligible as f64
            } else {
                0.0
            };

            region_comp_fracs.push(comp_frac);
            region_3600_fracs.push(f_3600s);
            region_byte_per_task.push(r_tot_bytes as f64 / denom);

            total_started += st.tasks_started;
            total_local += st.completed_local;
            total_remote += st.completed_remote;
            total_dq += st.dropped_queue;
            total_de += st.dropped_energy;
            total_do += st.dropped_outage;
            total_dl += st.dropped_loss;
            total_to += st.timed_out;
            total_violations += st.violations;
            for i in 0..4 {
                total_landmarks[i] += st.within_landmarks[i];
            }

            let mut classes = BTreeMap::new();
            for c_idx in 0..NUM_CLASSES {
                let cs = st.class_started[c_idx];
                let cc = st.class_completed[c_idx];
                classes.insert(
                    CLASS_NAMES[c_idx],
                    json!({
                        "started": cs,
                        "completed": cc,
                        "local": st.class_local[c_idx],
                        "completion_frac": if cs > 0 { cc as f64 / cs as f64 } else { 0.0 },
                    }),
                );
            }

            regions_json.push(json!({
                "name": self.c.regions[r].name,
                "policy": self.region_policies[r],
                "represented_users": self.c.regions[r].users,
                "light_s": self.region_lights[r] / US_PER_SEC,
                "tasks_started": st.tasks_started,
                "completed_local": st.completed_local,
                "completed_remote": st.completed_remote,
                "completed_total": comp,
                "completion_frac": comp_frac,
                "public_local_frac": pub_local_frac,
                "within_1s": st.within_landmarks[0],
                "within_60s": st.within_landmarks[1],
                "within_3600s": st.within_landmarks[2],
                "within_86400s": st.within_landmarks[3],
                "frac_1s": f_1s,
                "frac_60s": f_60s,
                "frac_3600s": f_3600s,
                "frac_86400s": f_86400s,
                "p50_us": st.hist.quantile_us(0.50, st.tasks_started),
                "p95_us": st.hist.quantile_us(0.95, st.tasks_started),
                "cond_p50_us": st.hist.quantile_us(0.50, comp),
                "cond_p95_us": st.hist.quantile_us(0.95, comp),
                "dropped_queue": st.dropped_queue,
                "dropped_energy": st.dropped_energy,
                "dropped_outage": st.dropped_outage,
                "dropped_loss": st.dropped_loss,
                "timed_out": st.timed_out,
                "demand_bytes": r_dem_bytes,
                "background_bytes": r_bg_bytes,
                "total_bytes": r_tot_bytes,
                "energy_j": r_tot_bytes as f64 * self.c.joules_byte,
                "storage_peak_bytes": self.stats[r].storage_peak_bytes,
                "violations": st.violations,
                "conserved": region_ok,
                "classes": classes,
            }));
        }

        let total_comp = total_local + total_remote;
        let byte_conserved = agg_up + agg_down == agg_bytes
            && agg_demand + agg_bg == agg_bytes
            && region_sum_bytes == agg_bytes
            && agg_used_bg <= agg_bg
            && agg_seed <= agg_bg;
        let energy_j = agg_bytes as f64 * self.c.joules_byte;
        let budget_conserved = agg_bytes <= agg_max_energy_bytes
            && energy_j <= self.c.energy_j + 1e-6
            && agg_q_peak <= self.c.queue_bytes;
        let updates_conserved = agg_updates == agg_updates_installed
            && agg_updates_installed + agg_updates_rejected == agg_updates_received
            && agg_updates_received <= agg_updates_attempted;
        let task_conserved =
            total_comp + total_dq + total_de + total_do + total_dl + total_to == total_started;
        all_conserved &= byte_conserved
            && budget_conserved
            && task_conserved
            && updates_conserved
            && total_violations == 0;

        if !all_conserved {
            return Err(format!(
                "conservation invariant failed for {case_name}/{policy}/{}/{}: task={task_conserved} byte={byte_conserved} budget={budget_conserved} viol={total_violations}",
                self.mode.as_str(),
                self.engine.as_str()
            ));
        }

        let jain = |vals: &[f64]| -> f64 {
            let sum: f64 = vals.iter().sum();
            let sq: f64 = vals.iter().map(|v| v * v).sum();
            if sq == 0.0 { 1.0 } else { (sum * sum) / (vals.len() as f64 * sq) }
        };
        let min_max = |vals: &[f64]| -> (f64, f64) {
            let mn = vals.iter().copied().fold(f64::INFINITY, f64::min);
            let mx = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let ratio = if mx == 0.0 { 1.0 } else { mn / mx };
            (ratio, (mx - mn) * 100.0)
        };

        let (mm_ratio, mm_gap_pp) = min_max(&region_comp_fracs);
        let pair_gap_pp = if region_comp_fracs.len() >= 2 {
            Some((region_comp_fracs[0] - region_comp_fracs[1]) * 100.0)
        } else {
            None
        };
        let denom = total_started.max(1) as f64;
        let wasted_bg_frac =
            if agg_bg > 0 { (agg_bg - agg_used_bg) as f64 / agg_bg as f64 } else { 0.0 };
        let mean_q_wait_us =
            if agg_wait_count > 0 { (agg_wait_sum / agg_wait_count as u128) as u64 } else { 0 };

        Ok(json!({
            "case": case_name,
            "seed": self.seed,
            "policy": policy,
            "mode": self.mode.as_str(),
            "engine": self.engine.as_str(),
            "represented_users": total_users,
            "budgets": {
                "up_bps": self.c.up_bps,
                "down_bps": self.c.down_bps,
                "queue_bytes": self.c.queue_bytes,
                "energy_j": self.c.energy_j,
                "effective_energy_j": agg_energy_budget,
                "joules_byte": self.c.joules_byte,
                "cache_bytes_per_region": self.c.cache_bytes,
            },
            "totals": {
                "tasks_started": total_started,
                "completed_local": total_local,
                "completed_remote": total_remote,
                "completed_total": total_comp,
                "completion_frac": total_comp as f64 / denom,
                "within_1s": total_landmarks[0],
                "within_60s": total_landmarks[1],
                "within_3600s": total_landmarks[2],
                "within_86400s": total_landmarks[3],
                "frac_1s": total_landmarks[0] as f64 / denom,
                "frac_60s": total_landmarks[1] as f64 / denom,
                "frac_3600s": total_landmarks[2] as f64 / denom,
                "frac_86400s": total_landmarks[3] as f64 / denom,
                "dropped_queue": total_dq,
                "dropped_energy": total_de,
                "dropped_outage": total_do,
                "dropped_loss": total_dl,
                "timed_out": total_to,
                "drop_frac": (total_dq + total_de + total_do + total_dl) as f64 / denom,
                "timeout_frac": total_to as f64 / denom,
            },
            "resources": {
                "total_bytes": agg_bytes,
                "up_bytes": agg_up,
                "down_bytes": agg_down,
                "demand_bytes": agg_demand,
                "background_bytes": agg_bg,
                "seed_bytes": agg_seed,
                "used_background_bytes": agg_used_bg,
                "wasted_background_frac": wasted_bg_frac,
                "updates": agg_updates,
                "updates_attempted": agg_updates_attempted,
                "updates_received": agg_updates_received,
                "updates_installed": agg_updates_installed,
                "updates_rejected": agg_updates_rejected,
                "queue_peak_bytes": agg_q_peak,
                "queue_utilization": agg_q_peak as f64 / self.c.queue_bytes.max(1) as f64,
                "mean_queue_wait_us": mean_q_wait_us,
                "max_queue_wait_us": agg_wait_max,
                "energy_j": energy_j,
                "energy_utilization": energy_j / self.c.energy_j.max(1e-12),
                "violations": total_violations,
            },
            "fairness": {
                "jain_completion": jain(&region_comp_fracs),
                "jain_3600s": jain(&region_3600_fracs),
                "jain_bytes_per_task": jain(&region_byte_per_task),
                "min_max_completion_ratio": mm_ratio,
                "max_min_completion_gap_pp": mm_gap_pp,
                "region0_minus_region1_pp": pair_gap_pp,
            },
            "conservation": {
                "all_ok": all_conserved,
                "task_conserved": task_conserved,
                "byte_conserved": byte_conserved,
                "budget_conserved": budget_conserved,
                "zero_violations": total_violations == 0,
            },
            "memory_bounds": {
                "max_event_queue_len": self.max_event_queue_len,
                "max_pending_segments": agg_max_pending,
            },
            "regions": regions_json,
        }))
    }
}
