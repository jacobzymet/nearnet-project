//! Six-phase deterministic virtual federation run and checkpoint recording.

use std::collections::BTreeMap;
use std::io;

use crate::fed::proto::{Frame, PublishItem, WithdrawItem};
use crate::fed::{MAX_PAYLOAD_BYTES, PROTOCOL_VERSION, PUBLIC_EXPORT_CLASS};
use crate::replay::virtual_fed::link::{VirtualLink, drain_alpha_to_beta, transmit_frame_virtual};
use crate::replay::virtual_fed::model::{
    PhaseCheckpoint, VirtualFederationReport, WireTransferEvent,
};
use crate::replay::virtual_fed::peer::{VirtualPeer, VirtualPeerPolicy};
use crate::replay::{ReplayArgs, TempDirGuard};
use crate::sim_common::US_PER_SEC;

const MAX_TTL_S: u64 = 86_400;
const MAX_QUEUE_ITEMS: usize = 64;
const MAX_QUEUE_BYTES: usize = 262_144;
const PROBE_HOP_LIMIT: u8 = 4;
const PROBE_TTL_S: u64 = 600;
const SHORT_LEASE_TTL_S: u64 = 3;
const WITHDRAWAL_REASON: &str = "superseded_by_recalibration";
const WITHDRAW_TTL_S: u64 = 3_600;

struct SeededItems {
    valid: PublishItem,
    persist: PublishItem,
    short_lease: PublishItem,
}

struct FederationRun<'a> {
    args: &'a ReplayArgs,
    alpha: VirtualPeer,
    beta: VirtualPeer,
    now_us: u64,
    base_s: u64,
    checkpoints: Vec<PhaseCheckpoint>,
    wire_events: Vec<WireTransferEvent>,
}

impl FederationRun<'_> {
    fn push_checkpoint(
        &mut self,
        phase: &str,
        contact_up: bool,
        probes: BTreeMap<String, String>,
        wire_transfers_in_phase: usize,
    ) -> io::Result<()> {
        let now_s = self.base_s + self.now_us / US_PER_SEC;
        let alpha = self.alpha.snapshot(Some("mars-beta"), now_s)?;
        let beta = self.beta.snapshot(None, now_s)?;
        self.checkpoints.push(PhaseCheckpoint {
            phase: phase.to_string(),
            contact_up,
            virtual_time_us: self.now_us,
            virtual_unix_s: now_s,
            alpha,
            beta,
            probes,
            wire_transfers_in_phase,
        });
        Ok(())
    }

    fn transmit_to_beta(
        &mut self,
        phase: &str,
        from_id: &str,
        frame: &Frame,
    ) -> io::Result<Option<Frame>> {
        let mut link = VirtualLink {
            bps: self.args.bps,
            light_us: self.args.light_us,
            base_unix_s: self.base_s,
            contact_up: true,
            now_us: &mut self.now_us,
            wire_events: &mut self.wire_events,
        };
        transmit_frame_virtual(phase, from_id, &mut self.beta, frame, &mut link)
    }

    fn transmit_expect_nack(
        &mut self,
        phase: &str,
        frame: &Frame,
        context: &str,
    ) -> io::Result<String> {
        let response = self
            .transmit_to_beta(phase, "mars-alpha", frame)?
            .ok_or_else(|| io::Error::other(format!("expected response for {context}")))?;
        if let Frame::Nack { code, .. } = response {
            Ok(code)
        } else {
            Err(io::Error::other(format!("{context} was not nacked")))
        }
    }

    fn drain(&mut self, phase: &str) -> io::Result<usize> {
        let contact_up = !self.alpha.partitioned && !self.beta.partitioned;
        let mut link = VirtualLink {
            bps: self.args.bps,
            light_us: self.args.light_us,
            base_unix_s: self.base_s,
            contact_up,
            now_us: &mut self.now_us,
            wire_events: &mut self.wire_events,
        };
        drain_alpha_to_beta(phase, &mut self.alpha, &mut self.beta, &mut link)
    }

    fn phase_partition_enqueue(&mut self) -> io::Result<(bool, SeededItems)> {
        self.alpha.partitioned = true;
        self.beta.partitioned = true;
        let now_s = self.base_s + self.now_us / US_PER_SEC;

        let item_valid = self.alpha.local_publish(
            now_s,
            "item-valid",
            "mars.ops/telemetry",
            PROBE_TTL_S,
            "batch-01:sample=610",
        )?;
        let item_persist = self.alpha.local_publish(
            now_s,
            "item-persist",
            "mars.ops/catalog",
            PROBE_TTL_S,
            "batch-01:catalog=v1",
        )?;
        let item_short_lease = self.alpha.local_publish(
            now_s,
            "item-short-lease",
            "mars.ops/ephemeral",
            SHORT_LEASE_TTL_S,
            "ephemeral-token-3s",
        )?;
        let _item_acl_conflict = self.alpha.local_publish(
            now_s,
            "item-acl-conflict",
            "mars.restricted/audit",
            PROBE_TTL_S,
            "restricted-audit-entry",
        )?;

        // Attempt contact while partitioned: arrival_us must return None.
        let contact_blocked_returned_none =
            crate::arrival_us(self.now_us, 256, self.args.bps, self.args.light_us, false).is_none();
        let xfer_p1 = self.drain("partition_enqueue")?;
        if xfer_p1 != 0 {
            return Err(io::Error::other("partitioned drain unexpectedly transferred frames"));
        }

        self.push_checkpoint("partition_enqueue", false, BTreeMap::new(), xfer_p1)?;

        Ok((
            contact_blocked_returned_none,
            SeededItems { valid: item_valid, persist: item_persist, short_lease: item_short_lease },
        ))
    }

    fn phase_outage_expiry(&mut self) -> io::Result<()> {
        self.now_us += 5 * US_PER_SEC;
        let now_s = self.base_s + self.now_us / US_PER_SEC;
        self.alpha.prune_and_commit(now_s)?;
        self.beta.prune_and_commit(now_s)?;
        self.push_checkpoint("outage_expiry", false, BTreeMap::new(), 0)
    }

    fn phase_restore_deliver_and_acl_conflict(&mut self) -> io::Result<()> {
        self.alpha.partitioned = false;
        self.beta.partitioned = false;
        let xfer_p3 = self.drain("restore_deliver_and_acl_conflict")?;
        self.push_checkpoint("restore_deliver_and_acl_conflict", true, BTreeMap::new(), xfer_p3)
    }

    fn phase_withdrawal_propagation(&mut self) -> io::Result<()> {
        self.now_us += US_PER_SEC;
        let now_s = self.base_s + self.now_us / US_PER_SEC;
        let _withdrawal: WithdrawItem = self.alpha.local_withdraw(
            now_s,
            "item-valid",
            "mars.ops/telemetry",
            WITHDRAWAL_REASON,
            WITHDRAW_TTL_S,
        )?;
        let xfer_p4 = self.drain("withdrawal_propagation")?;
        self.push_checkpoint("withdrawal_propagation", true, BTreeMap::new(), xfer_p4)
    }

    fn phase_restart_and_stale_replay_denial(&mut self, items: &SeededItems) -> io::Result<()> {
        self.now_us += US_PER_SEC;
        self.alpha.restart()?;
        self.beta.restart()?;

        let mut probes_p5 = BTreeMap::new();
        let mut xfer_p5 = 0usize;

        let replay_probes = [
            ("stale_withdrawn_replay_nack", &items.valid, "withdrawn replay"),
            ("stale_duplicate_replay_nack", &items.persist, "duplicate replay"),
            ("stale_expired_replay_nack", &items.short_lease, "expired replay"),
        ];
        for (probe_key, item, context) in replay_probes {
            let code = self.transmit_expect_nack(
                "restart_and_stale_replay_denial",
                &Frame::Publish(item.clone()),
                context,
            )?;
            xfer_p5 += 1;
            probes_p5.insert(probe_key.into(), code);
        }

        self.push_checkpoint("restart_and_stale_replay_denial", true, probes_p5, xfer_p5)
    }

    fn phase_direct_import_acl_conflict_probe(&mut self) -> io::Result<()> {
        self.now_us += US_PER_SEC;
        let probe_now_s = self.base_s + self.now_us / US_PER_SEC;
        let acl_probe = PublishItem {
            version: PROTOCOL_VERSION,
            id: "item-acl-probe".into(),
            route: "mars.restricted/probe".into(),
            origin: "mars-alpha".into(),
            seq: 900,
            classification: PUBLIC_EXPORT_CLASS.into(),
            export_grant: true,
            created_at: probe_now_s,
            expires_at: probe_now_s + PROBE_TTL_S,
            hop_limit: PROBE_HOP_LIMIT,
            path: vec!["mars-alpha".into()],
            payload: "restricted-probe".into(),
        };
        let mut probes_p6 = BTreeMap::new();
        let code = self.transmit_expect_nack(
            "direct_import_acl_conflict_probe",
            &Frame::Publish(acl_probe),
            "ACL probe",
        )?;
        probes_p6.insert("import_acl_conflict_nack".into(), code);
        self.push_checkpoint("direct_import_acl_conflict_probe", true, probes_p6, 1)
    }
}

fn peer_policy(allow_import_routes: &[&str], allow_export_routes: &[&str]) -> VirtualPeerPolicy {
    VirtualPeerPolicy {
        allow_import_routes: allow_import_routes.iter().map(|route| (*route).to_string()).collect(),
        allow_export_routes: allow_export_routes.iter().map(|route| (*route).to_string()).collect(),
        max_ttl_s: MAX_TTL_S,
        max_item_bytes: MAX_PAYLOAD_BYTES,
        max_queue_items: MAX_QUEUE_ITEMS,
        max_queue_bytes: MAX_QUEUE_BYTES,
    }
}

pub(crate) fn run_virtual_federation(args: &ReplayArgs) -> io::Result<VirtualFederationReport> {
    let tmp = TempDirGuard::new("replay-fed")?;

    let ops_routes = ["mars.ops/*"];
    let alpha_export = ["mars.ops/*", "mars.restricted/*"];
    let beta_export = ["mars.ops/*"];

    let mut alpha_peers = BTreeMap::new();
    alpha_peers.insert("mars-beta".to_string(), peer_policy(&ops_routes, &alpha_export));
    let mut beta_peers = BTreeMap::new();
    beta_peers.insert("mars-alpha".to_string(), peer_policy(&ops_routes, &beta_export));

    let alpha = VirtualPeer::open("mars-alpha", tmp.path().join("mars-alpha"), alpha_peers)?;
    let beta = VirtualPeer::open("mars-beta", tmp.path().join("mars-beta"), beta_peers)?;

    let mut run = FederationRun {
        args,
        alpha,
        beta,
        now_us: 0,
        base_s: args.base_unix_s,
        checkpoints: Vec::new(),
        wire_events: Vec::new(),
    };

    let (contact_blocked_returned_none, items) = run.phase_partition_enqueue()?;
    run.phase_outage_expiry()?;
    run.phase_restore_deliver_and_acl_conflict()?;
    run.phase_withdrawal_propagation()?;
    run.phase_restart_and_stale_replay_denial(&items)?;
    run.phase_direct_import_acl_conflict_probe()?;

    Ok(VirtualFederationReport {
        base_unix_s: run.base_s,
        bps: run.args.bps,
        light_us: run.args.light_us,
        contact_blocked_returned_none,
        checkpoints: run.checkpoints,
        wire_events: run.wire_events,
    })
}
