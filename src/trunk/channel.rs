//! Finite-rate FIFO link queue, outage handling, and per-cohort transmission accounting.

use std::collections::VecDeque;

use crate::sim_common::{
    US_PER_SEC, batch_loss_probability, blackout_window, mix_u64, u01, weather_slowed,
    wire_arrival_us, wire_bytes_for,
};
use crate::trunk::config::CaseConfig;

#[derive(Clone, Debug)]
pub(crate) struct Segment {
    pub(crate) tx_start: u64,
    pub(crate) tx_end: u64,
    pub(crate) msg_bytes: u64,
    pub(crate) total_msgs: u64,
    pub(crate) drained_msgs: u64,
    pub(crate) bps: u64,
}

#[derive(Default, Debug)]
pub(crate) struct Channel {
    pub(crate) free: u64,
    pub(crate) pending: VecDeque<Segment>,
    pub(crate) queued: u64,
    pub(crate) queue_peak: u64,
    pub(crate) max_pending_len: usize,
    pub(crate) wait_sum_us: u128,
    pub(crate) wait_count: u64,
    pub(crate) wait_max_us: u64,
}

impl Channel {
    pub(crate) fn drain(&mut self, now: u64) {
        while let Some(seg) = self.pending.front_mut() {
            if now >= seg.tx_end {
                let rem_msgs = seg.total_msgs - seg.drained_msgs;
                self.queued -= rem_msgs * seg.msg_bytes;
                self.pending.pop_front();
            } else {
                if now > seg.tx_start && seg.total_msgs > 1 {
                    let elapsed_bytes =
                        ((now - seg.tx_start) as u128 * seg.bps as u128 / 8_000_000) as u64;
                    let done = (elapsed_bytes / seg.msg_bytes).min(seg.total_msgs - 1);
                    if done > seg.drained_msgs {
                        let delta = done - seg.drained_msgs;
                        seg.drained_msgs = done;
                        self.queued -= delta * seg.msg_bytes;
                    }
                }
                break;
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct NetBudget {
    pub(crate) up_bps: u64,
    pub(crate) down_bps: u64,
    pub(crate) queue_bytes: u64,
    pub(crate) energy_j: f64,
    pub(crate) max_energy_bytes: u64,
}

#[derive(Debug)]
pub(crate) struct Net {
    pub(crate) budget: NetBudget,
    pub(crate) links: [Channel; 2],
    pub(crate) total_bytes: u64,
    pub(crate) up_bytes: u64,
    pub(crate) down_bytes: u64,
    pub(crate) demand_bytes: u64,
    pub(crate) background_bytes: u64,
    pub(crate) seed_bytes: u64,
    pub(crate) used_background_bytes: u64,
    pub(crate) updates: u64,
    pub(crate) updates_attempted: u64,
    pub(crate) updates_received: u64,
    pub(crate) updates_installed: u64,
    pub(crate) updates_rejected: u64,
    pub(crate) region_demand_bytes: Vec<u64>,
    pub(crate) region_bg_bytes: Vec<u64>,
}

#[derive(Default, Debug, Clone, Copy)]
pub(crate) struct SendOutcome {
    pub(crate) survivors: u64,
    pub(crate) first_arr: u64,
    pub(crate) last_arr: u64,
    pub(crate) dropped_queue: u64,
    pub(crate) dropped_energy: u64,
    pub(crate) dropped_outage: u64,
    pub(crate) dropped_loss: u64,
    pub(crate) bytes_charged: u64,
    // Optional second wave for durable messages deferred past a blackout boundary.
    pub(crate) deferred_survivors: u64,
    pub(crate) deferred_first_arr: u64,
    pub(crate) deferred_last_arr: u64,
}

/// Parameters for one finite-rate cohort transmission attempt.
#[derive(Clone, Copy)]
pub(crate) struct SendRequest {
    pub(crate) now: u64,
    pub(crate) dir: usize,
    pub(crate) count: u64,
    pub(crate) payload: u64,
    pub(crate) durable: bool,
    pub(crate) bg: bool,
    pub(crate) region: usize,
    pub(crate) light_us: u64,
    pub(crate) key: u64,
}

#[derive(Clone, Copy)]
struct BatchTransmit<'a> {
    c: &'a CaseConfig,
    now: u64,
    tx_start: u64,
    dir: usize,
    count: u64,
    payload: u64,
    wire_bytes: u64,
    bg: bool,
    region: usize,
    light_us: u64,
    key: u64,
}

/// Named result of one admitted finite-rate cohort batch.
#[derive(Default, Debug, Clone, Copy)]
pub(crate) struct BatchTxResult {
    pub(crate) survivors: u64,
    pub(crate) first_arr: u64,
    pub(crate) last_arr: u64,
    pub(crate) dropped_queue: u64,
    pub(crate) dropped_energy: u64,
    pub(crate) dropped_loss: u64,
    pub(crate) bytes_charged: u64,
}

const WEATHER_RATE_DIVISOR: u64 = 4;
const DEFERRED_KEY_SALT: u64 = 0xA5A5_5A5A;

impl Net {
    pub(crate) fn new(budget: NetBudget, num_regions: usize) -> Self {
        Self {
            budget,
            links: [Channel::default(), Channel::default()],
            total_bytes: 0,
            up_bytes: 0,
            down_bytes: 0,
            demand_bytes: 0,
            background_bytes: 0,
            seed_bytes: 0,
            used_background_bytes: 0,
            updates: 0,
            updates_attempted: 0,
            updates_received: 0,
            updates_installed: 0,
            updates_rejected: 0,
            region_demand_bytes: vec![0; num_regions],
            region_bg_bytes: vec![0; num_regions],
        }
    }

    pub(crate) fn wire_rate(&self, c: &CaseConfig, t: u64, dir: usize) -> u64 {
        let base = if dir == 0 { self.budget.up_bps } else { self.budget.down_bps };
        if weather_slowed(c.weather, t) { (base / WEATHER_RATE_DIVISOR).max(1) } else { base }
    }

    pub(crate) fn charge_bytes(
        &mut self,
        c: &CaseConfig,
        now: u64,
        dir: usize,
        bg: bool,
        region: usize,
        bytes: u64,
    ) {
        self.total_bytes += bytes;
        if dir == 0 {
            self.up_bytes += bytes;
        } else {
            self.down_bytes += bytes;
        }
        if bg {
            self.background_bytes += bytes;
            self.region_bg_bytes[region] += bytes;
            if now < c.training_s * US_PER_SEC {
                self.seed_bytes += bytes;
            }
        } else {
            self.demand_bytes += bytes;
            self.region_demand_bytes[region] += bytes;
        }
    }

    fn transmit_batch(&mut self, batch: BatchTransmit<'_>) -> Result<BatchTxResult, String> {
        let BatchTransmit {
            c,
            now,
            tx_start,
            dir,
            count,
            payload,
            wire_bytes,
            bg,
            region,
            light_us,
            key,
        } = batch;
        if count == 0 {
            return Ok(BatchTxResult::default());
        }
        let bps = self.wire_rate(c, tx_start, dir);
        let q_avail = self.budget.queue_bytes.saturating_sub(self.links[dir].queued);
        let max_q = (q_avail / wire_bytes).min(count);
        let drop_q = count - max_q;
        let mut n = max_q;

        let e_avail = self.budget.max_energy_bytes.saturating_sub(self.total_bytes);
        let max_e = (e_avail / wire_bytes).min(n);
        let drop_e = n - max_e;
        n = max_e;

        if n == 0 {
            return Ok(BatchTxResult {
                dropped_queue: drop_q,
                dropped_energy: drop_e,
                ..BatchTxResult::default()
            });
        }

        let total_tx_bytes = n * wire_bytes;
        let tx_end = wire_arrival_us(tx_start, total_tx_bytes, bps, 0, true)?
            .ok_or_else(|| "cohort transmission end overflowed".to_string())?;
        let first_arr = wire_arrival_us(tx_start, wire_bytes, bps, light_us, true)?
            .ok_or_else(|| "cohort first arrival overflowed".to_string())?;
        let last_arr = wire_arrival_us(tx_start, total_tx_bytes, bps, light_us, true)?
            .ok_or_else(|| "cohort last arrival overflowed".to_string())?;

        let wait_first = tx_start.saturating_sub(now);
        let ser_span = tx_end.saturating_sub(tx_start);
        // Mean queueing wait across the n messages in the cohort:
        // message j (0..n-1) waits wait_first + j * ser_span / n before starting transmission.
        let avg_wait = if n == 1 {
            wait_first
        } else {
            wait_first + (ser_span as u128 * (n - 1) as u128 / (2 * n as u128)) as u64
        };
        let max_wait = if n == 1 {
            wait_first
        } else {
            wait_first + (ser_span as u128 * (n - 1) as u128 / n as u128) as u64
        };

        let ch = &mut self.links[dir];
        ch.free = tx_end;
        ch.queued += total_tx_bytes;
        ch.queue_peak = ch.queue_peak.max(ch.queued);
        ch.pending.push_back(Segment {
            tx_start,
            tx_end,
            msg_bytes: wire_bytes,
            total_msgs: n,
            drained_msgs: 0,
            bps,
        });
        ch.max_pending_len = ch.max_pending_len.max(ch.pending.len());
        ch.wait_sum_us += avg_wait as u128 * n as u128;
        ch.wait_count += n;
        ch.wait_max_us = ch.wait_max_us.max(max_wait);

        self.charge_bytes(c, now, dir, bg, region, total_tx_bytes);

        let pkts = payload.div_ceil(c.packet);
        let p_loss = batch_loss_probability(c.loss_ppm, pkts);
        let drop_l = if p_loss <= 0.0 {
            0
        } else if n == 1 {
            if u01(mix_u64(key)) < p_loss { 1 } else { 0 }
        } else {
            let expected = n as f64 * p_loss;
            let base = expected.floor() as u64;
            let frac = expected - base as f64;
            (base + if u01(mix_u64(key)) < frac { 1 } else { 0 }).min(n)
        };
        let survivors = n - drop_l;
        Ok(BatchTxResult {
            survivors,
            first_arr,
            last_arr,
            dropped_queue: drop_q,
            dropped_energy: drop_e,
            dropped_loss: drop_l,
            bytes_charged: total_tx_bytes,
        })
    }

    pub(crate) fn send_cohort(
        &mut self,
        c: &CaseConfig,
        req: &SendRequest,
    ) -> Result<SendOutcome, String> {
        let SendRequest { now, dir, count, payload, durable, bg, region, light_us, key } = *req;
        let mut out = SendOutcome::default();
        if count == 0 {
            return Ok(out);
        }
        self.links[dir].drain(now);
        let wire_bytes = wire_bytes_for(payload, c.packet);
        let (a, b) = blackout_window(c.training_s, c.blackout);
        let mut tx_start = now.max(self.links[dir].free);

        if a < b && !durable && ((now >= a && now < b) || (tx_start >= a && tx_start < b)) {
            out.dropped_outage = count;
            return Ok(out);
        }
        if a < b && durable && tx_start >= a && tx_start < b {
            tx_start = b;
        }

        if a < b && tx_start < a {
            let bps = self.wire_rate(c, tx_start, dir);
            let full_end = wire_arrival_us(tx_start, count * wire_bytes, bps, 0, true)?
                .ok_or_else(|| "cohort full transmission overflowed".to_string())?;
            if full_end > a {
                // Split into prefix finishing <= a, 1 straddling message cut at a, and suffix.
                let avail_bytes = ((a - tx_start) as u128 * bps as u128 / 8_000_000) as u64;
                let mut before_a = (avail_bytes / wire_bytes).min(count);
                while before_a > 0 {
                    let end = wire_arrival_us(tx_start, before_a * wire_bytes, bps, 0, true)?
                        .ok_or_else(|| "cohort prefix transmission overflowed".to_string())?;
                    if end <= a {
                        break;
                    }
                    before_a -= 1;
                }
                if before_a > 0 {
                    let batch = self.transmit_batch(BatchTransmit {
                        c,
                        now,
                        tx_start,
                        dir,
                        count: before_a,
                        payload,
                        wire_bytes,
                        bg,
                        region,
                        light_us,
                        key,
                    })?;
                    out.survivors += batch.survivors;
                    out.first_arr = batch.first_arr;
                    out.last_arr = batch.last_arr;
                    out.dropped_queue += batch.dropped_queue;
                    out.dropped_energy += batch.dropped_energy;
                    out.dropped_loss += batch.dropped_loss;
                    out.bytes_charged += batch.bytes_charged;
                }
                let mut unsent = count - before_a;
                // Account for a partially transmitted message only if it actually puts > 0 bytes
                // on the wire before the blackout starts. An interrupted message is dropped as an
                // outage cut (not retried). When zero bytes are sent before `a` (either exact
                // boundary `t_straddle == a` or sub-byte rounding `< 1` byte before `a`), no
                // message was cut and the entire unsent remainder is deferred if durable.
                let t_straddle = now.max(self.links[dir].free);
                if unsent > 0 && t_straddle < a {
                    let sent = ((((a - t_straddle) as u128 * bps as u128) / 8_000_000) as u64)
                        .min(wire_bytes);
                    if sent > 0 {
                        if self.total_bytes + sent <= self.budget.max_energy_bytes
                            && self.links[dir].queued + sent <= self.budget.queue_bytes
                        {
                            let ch = &mut self.links[dir];
                            ch.free = a;
                            ch.queued += sent;
                            ch.queue_peak = ch.queue_peak.max(ch.queued);
                            ch.pending.push_back(Segment {
                                tx_start: t_straddle,
                                tx_end: a,
                                msg_bytes: sent,
                                total_msgs: 1,
                                drained_msgs: 0,
                                bps,
                            });
                            ch.max_pending_len = ch.max_pending_len.max(ch.pending.len());
                            self.charge_bytes(c, now, dir, bg, region, sent);
                            out.bytes_charged += sent;
                        }
                        out.dropped_outage += 1;
                        unsent -= 1;
                    }
                }
                if unsent > 0 {
                    if !durable {
                        out.dropped_outage += unsent;
                    } else {
                        let defer_start = b.max(self.links[dir].free);
                        let batch = self.transmit_batch(BatchTransmit {
                            c,
                            now,
                            tx_start: defer_start,
                            dir,
                            count: unsent,
                            payload,
                            wire_bytes,
                            bg,
                            region,
                            light_us,
                            key: key ^ DEFERRED_KEY_SALT,
                        })?;
                        out.deferred_survivors = batch.survivors;
                        out.deferred_first_arr = batch.first_arr;
                        out.deferred_last_arr = batch.last_arr;
                        out.dropped_queue += batch.dropped_queue;
                        out.dropped_energy += batch.dropped_energy;
                        out.dropped_loss += batch.dropped_loss;
                        out.bytes_charged += batch.bytes_charged;
                    }
                }
                return Ok(out);
            }
        }

        let batch = self.transmit_batch(BatchTransmit {
            c,
            now,
            tx_start,
            dir,
            count,
            payload,
            wire_bytes,
            bg,
            region,
            light_us,
            key,
        })?;
        out.survivors = batch.survivors;
        out.first_arr = batch.first_arr;
        out.last_arr = batch.last_arr;
        out.dropped_queue = batch.dropped_queue;
        out.dropped_energy = batch.dropped_energy;
        out.dropped_loss = batch.dropped_loss;
        out.bytes_charged = batch.bytes_charged;
        Ok(out)
    }
}
