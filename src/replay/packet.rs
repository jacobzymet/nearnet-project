//! Finite-rate FIFO packet simulator with deterministic loss and invariant checks.
//!
//! Message attempts are split into MTU-sized packets queued in arrival order. The
//! simulator records causal event traces only when requested and never reads wall time.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

use serde::Serialize;

use crate::arrival_us;
use crate::sim_common::{SEED_SALT_GOLDEN, US_PER_SEC, WIRE_HEADER_BYTES, splitmix64};

const LOSS_PPM_SCALE: u64 = US_PER_SEC;
const SWEEP_MESSAGES: u32 = 100;
const SWEEP_SUBMIT_STEP_US: u64 = 500_000;
const SWEEP_PAYLOAD_BYTES: u64 = 5_120;
const SWEEP_QUEUE_CAP_BYTES: u64 = 1_000_000;
const PRIMARY_QUEUE_CAP_BYTES: u64 = 2_800; // Fits 5 full 552B wire packets (2760 B); burst overflows on msg 2.
const PRIMARY_BPS: u64 = 128_000;
const PRIMARY_LIGHT_US: u64 = 250_000;
const PRIMARY_MTU_PAYLOAD_BYTES: u64 = 512;
const PRIMARY_TARGET_LOSS_PPM: u64 = 100_000; // 10%
// For N=1000, p=0.10, sigma = sqrt(p*(1-p)/N) = 0.009487 -> 3*sigma = 28,460 ppm.
// Use a conservative 30,000 ppm band so the deterministic draw comfortably covers 3 sigma.
const LOSS_SWEEP_3SIGMA_BAND_PPM: u64 = 30_000;

pub(crate) fn deterministic_packet_lost(
    seed: u64,
    msg_id: u32,
    pkt_idx: u32,
    loss_ppm: u64,
) -> bool {
    if loss_ppm == 0 {
        return false;
    }
    if loss_ppm >= LOSS_PPM_SCALE {
        return true;
    }
    let key = seed.wrapping_mul(SEED_SALT_GOLDEN) ^ ((msg_id as u64) << 32) ^ (pkt_idx as u64);
    (splitmix64(key) % LOSS_PPM_SCALE) < loss_ppm
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct PacketSpec {
    msg_id: u32,
    pkt_idx: u32,
    total_pkts: u32,
    payload_bytes: u64,
    wire_bytes: u64,
    submit_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum EvKind {
    Submit(PacketSpec),
    TxStart,
    Arrive(PacketSpec),
    ChannelDrop(PacketSpec),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ScheduledEvent {
    time_us: u64,
    order: u64,
    kind: EvKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct PacketTraceEntry {
    pub(crate) time_us: u64,
    pub(crate) event: String,
    pub(crate) msg_id: u32,
    pub(crate) pkt_idx: Option<u32>,
    pub(crate) payload_bytes: u64,
    pub(crate) wire_bytes: u64,
    pub(crate) queue_bytes_after: u64,
    pub(crate) cum_tx_wire_bytes: u64,
    pub(crate) cum_rx_wire_bytes: u64,
    pub(crate) cum_rx_payload_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct MessageReassemblySummary {
    pub(crate) msg_id: u32,
    pub(crate) submitted_payload_bytes: u64,
    pub(crate) total_packets: u32,
    pub(crate) transmitted_packets: u32,
    pub(crate) queue_dropped_packets: u32,
    pub(crate) channel_dropped_packets: u32,
    pub(crate) arrived_packets: u32,
    pub(crate) reassembled: bool,
    pub(crate) reassembled_bytes: u64,
    pub(crate) reassembled_at_us: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub(crate) struct PacketRunCounters {
    pub(crate) submitted_packets: u64,
    pub(crate) tx_packets: u64,
    pub(crate) rx_packets: u64,
    pub(crate) queue_dropped_packets: u64,
    pub(crate) channel_dropped_packets: u64,
    pub(crate) submitted_wire_bytes: u64,
    pub(crate) tx_wire_bytes: u64,
    pub(crate) rx_wire_bytes: u64,
    pub(crate) queue_dropped_wire_bytes: u64,
    pub(crate) channel_dropped_wire_bytes: u64,
    pub(crate) tx_payload_bytes: u64,
    pub(crate) rx_payload_bytes: u64,
    pub(crate) peak_queue_bytes: u64,
    pub(crate) final_time_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct PacketInvariants {
    pub(crate) monotonic_event_time: bool,
    pub(crate) causal_send_before_arrive_or_drop: bool,
    pub(crate) non_overlapping_tx_windows: bool,
    pub(crate) queue_cap_respected: bool,
    pub(crate) packet_conservation_ok: bool,
    pub(crate) wire_byte_conservation_ok: bool,
    pub(crate) reassembly_integrity_ok: bool,
    pub(crate) all_ok: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PacketRunResult {
    pub(crate) bps: u64,
    pub(crate) light_us: u64,
    pub(crate) mtu_payload_bytes: u64,
    pub(crate) header_bytes: u64,
    pub(crate) queue_cap_bytes: u64,
    pub(crate) loss_ppm: u64,
    pub(crate) seed: u64,
    pub(crate) counters: PacketRunCounters,
    pub(crate) invariants: PacketInvariants,
    pub(crate) messages: Vec<MessageReassemblySummary>,
    pub(crate) trace: Vec<PacketTraceEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct LossValidationSummary {
    pub(crate) seed: u64,
    pub(crate) target_loss_ppm: u64,
    pub(crate) zero_loss_channel_drops: u64,
    pub(crate) zero_loss_non_overflow_all_reassembled: bool,
    pub(crate) sweep_packets: u64,
    pub(crate) sweep_dropped: u64,
    pub(crate) sweep_empirical_loss_ppm: u64,
    pub(crate) sweep_within_3sigma_band: bool,
    pub(crate) repeat_run_identical: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PacketEventReport {
    pub(crate) primary_run: PacketRunResult,
    pub(crate) loss_validation: LossValidationSummary,
    pub(crate) passed: bool,
}

/// Parameters shared by all packets in one simulated run.
#[derive(Clone, Copy)]
pub(crate) struct PacketSimConfig {
    pub(crate) bps: u64,
    pub(crate) light_us: u64,
    pub(crate) mtu_payload_bytes: u64,
    pub(crate) header_bytes: u64,
    pub(crate) queue_cap_bytes: u64,
    pub(crate) loss_ppm: u64,
    pub(crate) seed: u64,
    pub(crate) record_trace: bool,
}

#[derive(Default)]
struct MessageAccumulator {
    submitted_payload_bytes: u64,
    total_packets: u32,
    transmitted_packets: u32,
    queue_dropped_packets: u32,
    channel_dropped_packets: u32,
    received_packets: BTreeMap<u32, u64>,
    reassembled_at_us: Option<u64>,
}

struct PacketSimulation {
    config: PacketSimConfig,
    heap: BinaryHeap<Reverse<ScheduledEvent>>,
    seq_order: u64,
    messages: BTreeMap<u32, MessageAccumulator>,
    fifo: VecDeque<PacketSpec>,
    queue_bytes: u64,
    tx_busy: bool,
    tx_free_us: u64,
    counters: PacketRunCounters,
    trace: Vec<PacketTraceEntry>,
    last_event_time: u64,
    monotonic_event_time: bool,
    causal_send_before_arrive_or_drop: bool,
    non_overlapping_tx_windows: bool,
    prev_tx_done_us: u64,
    tx_start_by_pkt: BTreeMap<(u32, u32), u64>,
}

impl PacketSimulation {
    fn new(messages_spec: &[(u32, u64, u64)], config: PacketSimConfig) -> Self {
        let mut sim = Self {
            config,
            heap: BinaryHeap::new(),
            seq_order: 0,
            messages: BTreeMap::new(),
            fifo: VecDeque::new(),
            queue_bytes: 0,
            tx_busy: false,
            tx_free_us: 0,
            counters: PacketRunCounters::default(),
            trace: Vec::new(),
            last_event_time: 0,
            monotonic_event_time: true,
            causal_send_before_arrive_or_drop: true,
            non_overlapping_tx_windows: true,
            prev_tx_done_us: 0,
            tx_start_by_pkt: BTreeMap::new(),
        };
        for &(msg_id, submit_us, total_bytes) in messages_spec {
            let total_pkts = total_bytes.div_ceil(config.mtu_payload_bytes) as u32;
            let accumulator = sim.messages.entry(msg_id).or_default();
            accumulator.submitted_payload_bytes = total_bytes;
            accumulator.total_packets = total_pkts;
            let mut remaining = total_bytes;
            for pkt_idx in 0..total_pkts {
                let payload_bytes = remaining.min(config.mtu_payload_bytes);
                remaining -= payload_bytes;
                let wire_bytes = payload_bytes + config.header_bytes;
                sim.schedule(
                    submit_us,
                    EvKind::Submit(PacketSpec {
                        msg_id,
                        pkt_idx,
                        total_pkts,
                        payload_bytes,
                        wire_bytes,
                        submit_us,
                    }),
                );
            }
        }
        sim
    }

    fn schedule(&mut self, time_us: u64, kind: EvKind) {
        self.seq_order += 1;
        self.heap.push(Reverse(ScheduledEvent { time_us, order: self.seq_order, kind }));
    }

    fn trace_packet(&mut self, time_us: u64, event: &str, packet: PacketSpec) {
        self.push_trace(
            time_us,
            event,
            packet.msg_id,
            Some(packet.pkt_idx),
            packet.payload_bytes,
            packet.wire_bytes,
        );
    }

    fn push_trace(
        &mut self,
        time_us: u64,
        event: &str,
        msg_id: u32,
        pkt_idx: Option<u32>,
        payload_bytes: u64,
        wire_bytes: u64,
    ) {
        if self.config.record_trace {
            self.trace.push(PacketTraceEntry {
                time_us,
                event: event.into(),
                msg_id,
                pkt_idx,
                payload_bytes,
                wire_bytes,
                queue_bytes_after: self.queue_bytes,
                cum_tx_wire_bytes: self.counters.tx_wire_bytes,
                cum_rx_wire_bytes: self.counters.rx_wire_bytes,
                cum_rx_payload_bytes: self.counters.rx_payload_bytes,
            });
        }
    }

    fn run(mut self) -> Result<PacketRunResult, String> {
        let config = self.config;
        while let Some(Reverse(ev)) = self.heap.pop() {
            if ev.time_us < self.last_event_time {
                self.monotonic_event_time = false;
            }
            self.last_event_time = ev.time_us;
            self.counters.final_time_us = ev.time_us;

            match ev.kind {
                EvKind::Submit(packet) => self.handle_submit(ev.time_us, packet),
                EvKind::TxStart => self.handle_tx_start(ev.time_us)?,
                EvKind::ChannelDrop(packet) => self.handle_channel_drop(ev.time_us, packet),
                EvKind::Arrive(packet) => self.handle_arrive(ev.time_us, packet),
            }
        }
        Ok(self.finish(config))
    }

    fn handle_submit(&mut self, time_us: u64, pkt: PacketSpec) {
        let PacketSpec { msg_id, wire_bytes, .. } = pkt;
        self.counters.submitted_packets += 1;
        self.counters.submitted_wire_bytes += wire_bytes;
        if self.queue_bytes + wire_bytes > self.config.queue_cap_bytes {
            self.counters.queue_dropped_packets += 1;
            self.counters.queue_dropped_wire_bytes += wire_bytes;
            if let Some(accumulator) = self.messages.get_mut(&msg_id) {
                accumulator.queue_dropped_packets += 1;
            }
            self.trace_packet(time_us, "queue_drop", pkt);
        } else {
            self.queue_bytes += wire_bytes;
            self.counters.peak_queue_bytes = self.counters.peak_queue_bytes.max(self.queue_bytes);
            self.fifo.push_back(pkt);
            self.trace_packet(time_us, "enqueue", pkt);
            if !self.tx_busy {
                self.tx_busy = true;
                let start_t = time_us.max(self.tx_free_us);
                self.schedule(start_t, EvKind::TxStart);
            }
        }
    }

    fn handle_tx_start(&mut self, time_us: u64) -> Result<(), String> {
        let Some(pkt) = self.fifo.pop_front() else {
            self.tx_busy = false;
            return Ok(());
        };
        self.queue_bytes -= pkt.wire_bytes;
        if time_us < self.prev_tx_done_us || time_us < pkt.submit_us {
            self.non_overlapping_tx_windows = false;
        }
        let tx_done_us = arrival_us(time_us, pkt.wire_bytes, self.config.bps, 0, true)
            .ok_or_else(|| "packet serialization overflowed or link is down".to_string())?;
        let arrive_us =
            arrival_us(time_us, pkt.wire_bytes, self.config.bps, self.config.light_us, true)
                .ok_or_else(|| "packet arrival overflowed or link is down".to_string())?;
        if !(time_us < tx_done_us
            && tx_done_us <= arrive_us
            && arrive_us == tx_done_us + self.config.light_us)
        {
            self.causal_send_before_arrive_or_drop = false;
        }
        self.prev_tx_done_us = tx_done_us;
        self.tx_free_us = tx_done_us;
        self.tx_start_by_pkt.insert((pkt.msg_id, pkt.pkt_idx), time_us);

        self.counters.tx_packets += 1;
        self.counters.tx_wire_bytes += pkt.wire_bytes;
        self.counters.tx_payload_bytes += pkt.payload_bytes;
        if let Some(accumulator) = self.messages.get_mut(&pkt.msg_id) {
            accumulator.transmitted_packets += 1;
        }

        self.trace_packet(time_us, "tx_start", pkt);

        let dropped = deterministic_packet_lost(
            self.config.seed,
            pkt.msg_id,
            pkt.pkt_idx,
            self.config.loss_ppm,
        );
        self.schedule(
            arrive_us,
            if dropped { EvKind::ChannelDrop(pkt) } else { EvKind::Arrive(pkt) },
        );

        if !self.fifo.is_empty() {
            self.schedule(tx_done_us, EvKind::TxStart);
        } else {
            self.tx_busy = false;
        }
        Ok(())
    }

    fn handle_channel_drop(&mut self, time_us: u64, pkt: PacketSpec) {
        let PacketSpec { msg_id, pkt_idx, wire_bytes, .. } = pkt;
        if let Some(&t_tx) = self.tx_start_by_pkt.get(&(msg_id, pkt_idx))
            && time_us <= t_tx
        {
            self.causal_send_before_arrive_or_drop = false;
        }
        self.counters.channel_dropped_packets += 1;
        self.counters.channel_dropped_wire_bytes += wire_bytes;
        if let Some(accumulator) = self.messages.get_mut(&msg_id) {
            accumulator.channel_dropped_packets += 1;
        }
        self.trace_packet(time_us, "channel_drop", pkt);
    }

    fn handle_arrive(&mut self, time_us: u64, pkt: PacketSpec) {
        let PacketSpec { msg_id, pkt_idx, total_pkts, wire_bytes, payload_bytes, .. } = pkt;
        if let Some(&t_tx) = self.tx_start_by_pkt.get(&(msg_id, pkt_idx))
            && time_us <= t_tx
        {
            self.causal_send_before_arrive_or_drop = false;
        }
        self.counters.rx_packets += 1;
        self.counters.rx_wire_bytes += wire_bytes;
        self.counters.rx_payload_bytes += payload_bytes;

        let mut reassembled_bytes = None;
        if let Some(accumulator) = self.messages.get_mut(&msg_id) {
            accumulator.received_packets.insert(pkt_idx, payload_bytes);
            if accumulator.received_packets.len() as u32 == total_pkts
                && accumulator.reassembled_at_us.is_none()
            {
                accumulator.reassembled_at_us = Some(time_us);
                reassembled_bytes = Some(accumulator.received_packets.values().sum());
            }
        }

        self.trace_packet(time_us, "arrive", pkt);

        if let Some(bytes) = reassembled_bytes {
            self.push_trace(time_us, "reassemble", msg_id, None, bytes, 0);
        }
    }

    fn finish(self, config: PacketSimConfig) -> PacketRunResult {
        let mut messages = Vec::new();
        let mut reassembly_integrity_ok = true;
        for (&msg_id, accumulator) in &self.messages {
            let total_packets = accumulator.total_packets;
            let transmitted_packets = accumulator.transmitted_packets;
            let queue_dropped_packets = accumulator.queue_dropped_packets;
            let channel_dropped_packets = accumulator.channel_dropped_packets;
            let arrived_packets = accumulator.received_packets.len() as u32;
            let reassembled_bytes: u64 = accumulator.received_packets.values().sum();
            let reassembled_at_us = accumulator.reassembled_at_us;
            let reassembled = reassembled_at_us.is_some();

            let expected_reassembled = arrived_packets == total_packets
                && queue_dropped_packets == 0
                && channel_dropped_packets == 0;
            if reassembled != expected_reassembled {
                reassembly_integrity_ok = false;
            }
            if reassembled && reassembled_bytes != accumulator.submitted_payload_bytes {
                reassembly_integrity_ok = false;
            }

            messages.push(MessageReassemblySummary {
                msg_id,
                submitted_payload_bytes: accumulator.submitted_payload_bytes,
                total_packets,
                transmitted_packets,
                queue_dropped_packets,
                channel_dropped_packets,
                arrived_packets,
                reassembled,
                reassembled_bytes,
                reassembled_at_us,
            });
        }

        let counters = self.counters;
        let queue_cap_respected = counters.peak_queue_bytes <= config.queue_cap_bytes;
        let packet_conservation_ok = counters.submitted_packets
            == counters.tx_packets + counters.queue_dropped_packets
            && counters.tx_packets == counters.rx_packets + counters.channel_dropped_packets;
        let wire_byte_conservation_ok = counters.submitted_wire_bytes
            == counters.tx_wire_bytes + counters.queue_dropped_wire_bytes
            && counters.tx_wire_bytes
                == counters.rx_wire_bytes + counters.channel_dropped_wire_bytes;

        let all_ok = self.monotonic_event_time
            && self.causal_send_before_arrive_or_drop
            && self.non_overlapping_tx_windows
            && queue_cap_respected
            && packet_conservation_ok
            && wire_byte_conservation_ok
            && reassembly_integrity_ok;

        PacketRunResult {
            bps: config.bps,
            light_us: config.light_us,
            mtu_payload_bytes: config.mtu_payload_bytes,
            header_bytes: config.header_bytes,
            queue_cap_bytes: config.queue_cap_bytes,
            loss_ppm: config.loss_ppm,
            seed: config.seed,
            counters,
            invariants: PacketInvariants {
                monotonic_event_time: self.monotonic_event_time,
                causal_send_before_arrive_or_drop: self.causal_send_before_arrive_or_drop,
                non_overlapping_tx_windows: self.non_overlapping_tx_windows,
                queue_cap_respected,
                packet_conservation_ok,
                wire_byte_conservation_ok,
                reassembly_integrity_ok,
                all_ok,
            },
            messages,
            trace: self.trace,
        }
    }
}

pub(crate) fn simulate_packets(
    messages_spec: &[(u32, u64, u64)], // (msg_id, submit_us, payload_bytes)
    config: PacketSimConfig,
) -> Result<PacketRunResult, String> {
    if config.bps == 0 {
        return Err("packet simulation requires bps > 0".into());
    }
    if config.mtu_payload_bytes == 0 {
        return Err("packet simulation requires mtu_payload_bytes > 0".into());
    }
    PacketSimulation::new(messages_spec, config).run()
}

pub(crate) fn run_packet_event_case(seed: u64) -> Result<PacketEventReport, String> {
    let bps = PRIMARY_BPS;
    let light_us = PRIMARY_LIGHT_US;
    let mtu_payload_bytes = PRIMARY_MTU_PAYLOAD_BYTES;
    let header_bytes = WIRE_HEADER_BYTES;
    let queue_cap_bytes = PRIMARY_QUEUE_CAP_BYTES;
    let target_loss_ppm = PRIMARY_TARGET_LOSS_PPM;

    // 4 messages exercising queueing, queue tail-drop overflow, channel loss, and clean post-drain reassembly.
    let primary_msgs: [(u32, u64, u64); 4] = [
        (0, 0, 1_400),      // 3 pkts (512, 512, 376) -> 1520 wire B
        (1, 5_000, 1_024),  // 2 pkts (512, 512) -> 1104 wire B (queues behind msg 0)
        (2, 10_000, 2_048), // 4 pkts -> overflows 2800 B finite queue -> queue drops
        (3, 500_000, 900),  // 2 pkts (512, 388) after queue drains
    ];

    let base_config = PacketSimConfig {
        bps,
        light_us,
        mtu_payload_bytes,
        header_bytes,
        queue_cap_bytes,
        loss_ppm: target_loss_ppm,
        seed,
        record_trace: true,
    };
    let primary_run = simulate_packets(&primary_msgs, base_config)?;
    let repeat_run = simulate_packets(&primary_msgs, base_config)?;
    let repeat_run_identical = primary_run.trace == repeat_run.trace
        && primary_run.counters == repeat_run.counters
        && primary_run.messages == repeat_run.messages;

    // Zero-loss validation on same workload: 0 channel drops, all non-overflow messages reassemble.
    let zero_loss = simulate_packets(
        &primary_msgs,
        PacketSimConfig { loss_ppm: 0, record_trace: false, ..base_config },
    )?;
    let zero_loss_non_overflow_all_reassembled =
        zero_loss.messages.iter().filter(|m| m.queue_dropped_packets == 0).all(|m| m.reassembled);

    // Deterministic Bernoulli loss rate validation over 1,000 packets (100 messages x 10 pkts, generous queue).
    let sweep_msgs: Vec<(u32, u64, u64)> = (0..SWEEP_MESSAGES)
        .map(|i| (100 + i, (i as u64) * SWEEP_SUBMIT_STEP_US, SWEEP_PAYLOAD_BYTES))
        .collect();
    let sweep_run = simulate_packets(
        &sweep_msgs,
        PacketSimConfig {
            queue_cap_bytes: SWEEP_QUEUE_CAP_BYTES,
            loss_ppm: target_loss_ppm,
            record_trace: false,
            ..base_config
        },
    )?;
    let sweep_packets = sweep_run.counters.tx_packets;
    let sweep_dropped = sweep_run.counters.channel_dropped_packets;
    let sweep_empirical_loss_ppm = (sweep_dropped * LOSS_PPM_SCALE) / sweep_packets.max(1);
    let sweep_within_3sigma_band = sweep_run.invariants.all_ok
        && sweep_empirical_loss_ppm.abs_diff(target_loss_ppm) <= LOSS_SWEEP_3SIGMA_BAND_PPM;

    let loss_validation = LossValidationSummary {
        seed,
        target_loss_ppm,
        zero_loss_channel_drops: zero_loss.counters.channel_dropped_packets,
        zero_loss_non_overflow_all_reassembled,
        sweep_packets,
        sweep_dropped,
        sweep_empirical_loss_ppm,
        sweep_within_3sigma_band,
        repeat_run_identical,
    };

    let passed = primary_run.invariants.all_ok
        && primary_run.counters.queue_dropped_packets > 0
        && zero_loss.invariants.all_ok
        && zero_loss.counters.channel_dropped_packets == 0
        && zero_loss_non_overflow_all_reassembled
        && sweep_within_3sigma_band
        && repeat_run_identical;

    Ok(PacketEventReport { primary_run, loss_validation, passed })
}
