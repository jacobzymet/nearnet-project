//! Report models for the deterministic virtual federation replay.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::fed::store::Metrics;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SemanticMetrics {
    pub(crate) published_local: u64,
    pub(crate) accepted_in: u64,
    pub(crate) delivered_out: u64,
    pub(crate) withdrawals_local: u64,
    pub(crate) withdrawals_accepted: u64,
    pub(crate) acl_denied: u64,
    pub(crate) replay_rejected: u64,
    pub(crate) expired_dropped: u64,
    pub(crate) withdrawn_rejected: u64,
    pub(crate) remote_nacks: u64,
}

impl From<&Metrics> for SemanticMetrics {
    fn from(metrics: &Metrics) -> Self {
        Self {
            published_local: metrics.published_local,
            accepted_in: metrics.accepted_in,
            delivered_out: metrics.delivered_out,
            withdrawals_local: metrics.withdrawals_local,
            withdrawals_accepted: metrics.withdrawals_accepted,
            acl_denied: metrics.acl_denied,
            replay_rejected: metrics.replay_rejected,
            expired_dropped: metrics.expired_dropped,
            withdrawn_rejected: metrics.withdrawn_rejected,
            remote_nacks: metrics.remote_nacks,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct PeerSnapshot {
    pub(crate) node_id: String,
    pub(crate) items_status: BTreeMap<String, String>,
    pub(crate) active_payloads: BTreeMap<String, String>,
    pub(crate) queue_items: usize,
    pub(crate) metrics: SemanticMetrics,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct WireTransferEvent {
    pub(crate) phase: String,
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) id: String,
    pub(crate) frame_kind: String,
    pub(crate) frame_bytes: u64,
    pub(crate) tx_start_us: u64,
    pub(crate) arrive_us: u64,
    pub(crate) response_kind: String,
    pub(crate) response_code: Option<String>,
    pub(crate) response_bytes: u64,
    pub(crate) response_arrive_us: u64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PhaseCheckpoint {
    pub(crate) phase: String,
    pub(crate) contact_up: bool,
    pub(crate) virtual_time_us: u64,
    pub(crate) virtual_unix_s: u64,
    pub(crate) alpha: PeerSnapshot,
    pub(crate) beta: PeerSnapshot,
    pub(crate) probes: BTreeMap<String, String>,
    pub(crate) wire_transfers_in_phase: usize,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct VirtualFederationReport {
    pub(crate) base_unix_s: u64,
    pub(crate) bps: u64,
    pub(crate) light_us: u64,
    pub(crate) contact_blocked_returned_none: bool,
    pub(crate) checkpoints: Vec<PhaseCheckpoint>,
    pub(crate) wire_events: Vec<WireTransferEvent>,
}
