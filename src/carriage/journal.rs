//! Durable handoff from federation custody to the Vault and then to peer queues.

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use crate::carriage::filter::{
    check_bundle_acl, check_bundle_public_carriable, classify_vault_error,
};
use crate::carriage::node::{CarriageInner, CarriageNode, CarriageRecord, CarriageState};
use crate::fed::node::NodeConfig;
use crate::fed::proto::{Envelope, PublishItem, now_unix_s, route_allowed};
use crate::fed::store::{ArchiveWork, DurableStore, EnqueueOutcome};
use crate::util::{lock_unpoisoned, read_unpoisoned};
use crate::vault::crypto::sha256_hex;
use crate::vault::error::{VaultError, VaultErrorKind};
use crate::vault::model::{AclOp, IngestReport, RevocationPayload, SignedBundle};
use crate::vault::policy::{normalize_origin, normalize_path, revocation_matches};
use crate::vault::store::Vault;

pub(crate) enum Applied {
    Bundle(Option<IngestReport>),
    Revocation(RevocationPayload),
    Pending { ticket: u64, detail: String },
}

pub(crate) struct Rejection {
    pub(crate) code: &'static str,
    pub(crate) detail: String,
    vault_error: Option<VaultError>,
}

pub(crate) struct Submission {
    pub(crate) outcome: Result<Applied, Rejection>,
    pub(crate) queued_peers: Vec<String>,
    pub(crate) pending_peers: BTreeSet<String>,
    pub(crate) skipped_peers: BTreeMap<String, String>,
    pub(crate) forward_denied: bool,
}

struct WorkApplication {
    queued_peers: Vec<String>,
    pending_peers: BTreeSet<String>,
    skipped_peers: BTreeMap<String, String>,
    forward_denied: bool,
}

impl Submission {
    fn rejected(code: &'static str, detail: String) -> Self {
        Self {
            outcome: Err(Rejection { code, detail, vault_error: None }),
            queued_peers: Vec::new(),
            pending_peers: BTreeSet::new(),
            skipped_peers: BTreeMap::new(),
            forward_denied: false,
        }
    }
}

fn transient_vault_error(kind: VaultErrorKind) -> bool {
    matches!(
        kind,
        VaultErrorKind::Storage | VaultErrorKind::StorageConflict | VaultErrorKind::Persist
    )
}

fn is_capacity_error(error: &io::Error, kind: io::ErrorKind) -> bool {
    if error.kind() != kind {
        return false;
    }
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<VaultError>())
        .is_some_and(|vault_error| vault_error.kind() == VaultErrorKind::Capacity)
}

impl CarriageNode {
    pub(super) fn receipt(&self, ticket: u64, work: &ArchiveWork) -> String {
        let bytes = serde_json::to_vec(&(&work.item, work.local_clock)).unwrap_or_default();
        format!("carriage:{}:{ticket}:{}", self.node.node_id, sha256_hex(&bytes))
    }

    pub(crate) fn process_inbound_items(&self) -> io::Result<usize> {
        let mut inner = lock_unpoisoned(&self.inner);
        self.drain_archive(&mut inner)
    }

    fn drain_archive(&self, inner: &mut CarriageInner) -> io::Result<usize> {
        // Complete a committed Vault handoff first, even if an earlier ticket
        // was deferred by a Vault capacity limit.
        let (pending, has_outbox) = {
            let st = lock_unpoisoned(&self.node.store);
            if st.state.archive_work.is_empty() {
                return Ok(0);
            }
            let inbox: Vec<_> = st
                .state
                .archive_work
                .iter()
                .filter(|(_, work)| work.targets.is_none())
                .map(|(&ticket, work)| (ticket, work.clone()))
                .collect();
            let outbox = st.state.archive_work.len() > inbox.len();
            (inbox, outbox)
        };
        let mut pending = pending;
        if let Some(receipt) = &inner.vault.state.carriage_receipt
            && let Some(index) = pending.iter().position(|(ticket, work)| {
                receipt.starts_with(&format!("carriage:{}:{ticket}:", self.node.node_id))
                    && *receipt == self.receipt(*ticket, work)
            })
        {
            let committed = pending.remove(index);
            pending.insert(0, committed);
        }
        let mut count = 0;
        let mut revocation_error = None;
        for (ticket, work) in pending {
            match self.finish_verification(inner, ticket, work) {
                Ok(_) => count += 1,
                Err(error) if is_capacity_error(&error, io::ErrorKind::WouldBlock) => {}
                Err(error) if is_capacity_error(&error, io::ErrorKind::StorageFull) => {
                    revocation_error = Some(error);
                }
                Err(error) => return Err(error),
            }
        }
        if has_outbox || count > 0 {
            self.retry_forwards(inner)?;
        }
        revocation_error.map_or(Ok(count), Err)
    }

    pub(crate) fn submit_archive(
        &self,
        mut item: PublishItem,
        record: &CarriageRecord,
        now: u64,
        uncertainty: u64,
    ) -> io::Result<Submission> {
        let mut inner = lock_unpoisoned(&self.inner);
        if let Err(error) = self.drain_archive(&mut inner)
            && !(is_capacity_error(&error, io::ErrorKind::StorageFull)
                && matches!(record, CarriageRecord::SignedRevocation { .. }))
        {
            return Err(error);
        }
        let mut audit = inner.state.clone();
        let (kind, preflight) = match record {
            CarriageRecord::SignedBundle { bundle } => (
                "publish_bundle",
                authorize_bundle(&inner.vault, &mut audit, bundle).and_then(|()| {
                    inner
                        .vault
                        .preflight_carriage_bundle(bundle, now, uncertainty)
                        .map_err(|error| rejected_by_vault(&mut audit, error))
                }),
            ),
            CarriageRecord::SignedRevocation { revocation } => (
                "publish_revocation",
                inner
                    .vault
                    .preflight_carriage_revocation(revocation)
                    .map_err(|error| rejected_by_vault(&mut audit, error)),
            ),
        };
        if let Err(error) = preflight {
            audit.push_event(kind, &item.id, error.code, &error.detail);
            inner.state = audit;
            inner.state.save(&inner.state_path)?;
            return Ok(Submission::rejected(error.code, error.detail));
        }
        let (ticket, work) = {
            let mut st = lock_unpoisoned(&self.node.store);
            let backup = st.state.clone();
            item.seq = st.next_seq();
            let id = item.id.clone();
            if let Err(code) = st.insert_publish(item, now_unix_s()) {
                st.commit_or_revert(backup)?;
                return Ok(Submission::rejected(code, format!("fed store rejected: {code}")));
            }
            let Some(ticket) = st.stage_archive(&id, Some((now, uncertainty))) else {
                st.state = backup;
                return Err(io::Error::other("publish disappeared while staging archive work"));
            };
            st.state.metrics.published_local += 1;
            st.commit_or_revert(backup)?;
            (ticket, st.state.archive_work[&ticket].clone())
        };
        match self.finish_verification(&mut inner, ticket, work) {
            Ok(submission) => Ok(submission),
            Err(error) => {
                // Local submission is already durably committed in the transport journal;
                // report an explicit accepted-pending status with its stable ticket.
                self.node.notify_archive_worker();
                Ok(Submission {
                    outcome: Ok(Applied::Pending { ticket, detail: error.to_string() }),
                    queued_peers: Vec::new(),
                    pending_peers: BTreeSet::new(),
                    skipped_peers: BTreeMap::new(),
                    forward_denied: false,
                })
            }
        }
    }

    fn finish_verification(
        &self,
        inner: &mut CarriageInner,
        ticket: u64,
        work: ArchiveWork,
    ) -> io::Result<Submission> {
        let now = now_unix_s();
        let mut audit = inner.state.clone();
        let record = serde_json::from_str::<CarriageRecord>(&work.item.payload);
        let verified = self.verify_work_record(inner, &mut audit, ticket, &work, &record, now);
        if let Err(error) = &verified {
            self.handle_verification_error(inner, &record, error)?;
        }

        let local = work.local_clock.is_some();
        let id = work.item.id.clone();
        let (kind, forward_kind) = work_record_kinds(record.as_ref().ok(), local);
        if let Err(error) = &verified {
            audit.push_event(kind, &id, error.code, &error.detail);
        }

        let application = self.apply_finished_work(
            &inner.vault,
            &mut audit,
            ticket,
            &work,
            &verified,
            &record,
            local,
            kind,
            forward_kind,
            now,
        )?;
        inner.state = audit;
        // The archive and queue disposition are committed. Reporting pending here would
        // tell the caller to wait for work that has already left the inbox.
        if let Err(error) = inner.state.save(&inner.state_path) {
            eprintln!(
                "nearnet: failed to persist carriage metrics and events after journal commit: {error}"
            );
        }
        Ok(Submission {
            outcome: verified,
            queued_peers: application.queued_peers,
            pending_peers: application.pending_peers,
            skipped_peers: application.skipped_peers,
            forward_denied: application.forward_denied,
        })
    }

    fn verify_work_record(
        &self,
        inner: &mut CarriageInner,
        audit: &mut CarriageState,
        ticket: u64,
        work: &ArchiveWork,
        record: &Result<CarriageRecord, serde_json::Error>,
        now: u64,
    ) -> Result<Applied, Rejection> {
        match record {
            Ok(record) => verify(
                &mut inner.vault,
                audit,
                record,
                work.local_clock.unwrap_or((now, 0)),
                &self.receipt(ticket, work),
            ),
            Err(error) => {
                audit.metrics.unprotected_payload_rejected += 1;
                Err(Rejection {
                    code: "unprotected_payload_rejected",
                    detail: error.to_string(),
                    vault_error: None,
                })
            }
        }
    }

    fn handle_verification_error(
        &self,
        inner: &mut CarriageInner,
        record: &Result<CarriageRecord, serde_json::Error>,
        error: &Rejection,
    ) -> io::Result<()> {
        let Some(vault_error) = &error.vault_error else {
            return Ok(());
        };
        if transient_vault_error(vault_error.kind()) {
            // An external writer can advance the Vault revision while this node is open.
            // Reload before the next attempt and recognize a committed receipt if present.
            inner.vault = Vault::open(&inner.vault_dir).map_err(io::Error::other)?;
            return Err(io::Error::other(vault_error.to_string()));
        }
        if vault_error.kind() == VaultErrorKind::RecordTooLarge {
            // A record that exceeds per-record byte or ledger-key limits cannot shrink by waiting.
            // Return Ok(()) so apply_finished_work removes the ticket and records the rejection.
            return Ok(());
        }
        if vault_error.kind() == VaultErrorKind::Capacity {
            if matches!(record, Ok(CarriageRecord::SignedRevocation { .. })) {
                // Revocations are append-only, so a capacity error is permanent for this ticket.
                // Return Ok(()) so apply_finished_work removes the ticket and records the rejection.
                return Ok(());
            }
            return Err(io::Error::new(io::ErrorKind::WouldBlock, vault_error.clone()));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_finished_work(
        &self,
        vault: &Vault,
        audit: &mut CarriageState,
        ticket: u64,
        work: &ArchiveWork,
        verified: &Result<Applied, Rejection>,
        record: &Result<CarriageRecord, serde_json::Error>,
        local: bool,
        kind: &'static str,
        forward_kind: &'static str,
        now: u64,
    ) -> io::Result<WorkApplication> {
        let id = work.item.id.as_str();
        let cfg = read_unpoisoned(&self.node.config).clone();
        let mut st = lock_unpoisoned(&self.node.store);
        let backup = st.state.clone();
        st.state.archive_work.remove(&ticket);
        let mut application = WorkApplication {
            queued_peers: Vec::new(),
            pending_peers: BTreeSet::new(),
            skipped_peers: BTreeMap::new(),
            forward_denied: false,
        };
        match (verified, record) {
            (Ok(applied), Ok(record)) => {
                match applied {
                    Applied::Bundle(report) => {
                        if local {
                            audit.metrics.bundles_published_local += 1;
                        } else {
                            audit.metrics.bundles_ingested_remote += 1;
                        }
                        audit.push_event(
                            kind,
                            id,
                            "ingested",
                            report.as_ref().map_or_else(
                                || "recovered committed ingest".into(),
                                |r| {
                                    format!(
                                        "origin={} version={} paths={:?}",
                                        r.origin, r.version, r.stored_paths
                                    )
                                },
                            ),
                        );
                    }
                    Applied::Revocation(revocation) => {
                        if local {
                            audit.metrics.revocations_published_local += 1;
                        } else {
                            audit.metrics.revocations_applied_remote += 1;
                        }
                        purge_revoked_exports(&mut st, revocation);
                        audit.push_event(
                            kind,
                            id,
                            "applied",
                            format!(
                                "origin={} seq={} bundle={:?} path={:?}",
                                revocation.origin,
                                revocation.seq,
                                revocation.revoke_bundle_id,
                                revocation.revoke_path
                            ),
                        );
                    }
                    Applied::Pending { .. } => {
                        unreachable!("finish_verification never produces Pending")
                    }
                }
                apply_forwarding(
                    &mut st,
                    &cfg,
                    vault,
                    &self.node.node_id,
                    audit,
                    ticket,
                    work,
                    record,
                    local,
                    forward_kind,
                    now,
                    &mut application,
                );
            }
            (Err(_), _) if local => {
                // A denied local mutation did not take custody. The caller can correct and retry.
                st.state.seen_items.remove(id);
                st.state.metrics.published_local -= 1;
            }
            _ => {}
        }
        st.commit_or_revert(backup)?;
        if !application.queued_peers.is_empty() {
            if !local {
                audit_forward(audit, forward_kind, id, &application.queued_peers);
            }
            self.node.notify_worker();
        }
        Ok(application)
    }

    fn retry_forwards(&self, inner: &mut CarriageInner) -> io::Result<()> {
        let now = now_unix_s();
        let cfg = read_unpoisoned(&self.node.config).clone();
        let pending: Vec<_> = {
            let st = lock_unpoisoned(&self.node.store);
            st.state
                .archive_work
                .iter()
                .filter(|(_, work)| work.targets.is_some())
                .map(|(&ticket, work)| (ticket, work.clone()))
                .collect()
        };
        for (ticket, work) in pending {
            let Some(mut targets) = work.targets.clone() else {
                continue;
            };
            let record = serde_json::from_str::<CarriageRecord>(&work.item.payload).ok();
            let eligible = match &record {
                Some(CarriageRecord::SignedBundle { bundle }) => {
                    check_bundle_acl(&inner.vault, AclOp::Forward, bundle).is_ok()
                }
                Some(CarriageRecord::SignedRevocation { .. }) => true,
                None => false,
            };
            let mut st = lock_unpoisoned(&self.node.store);
            let backup = st.state.clone();
            let queued = if work.item.expires_at > now
                && Envelope::Publish(work.item.clone()).fits_frame_limit()
                && eligible
                && record.as_ref().is_some_and(|record| permits_export(&inner.vault, record, now))
            {
                let before = targets.len();
                let queued = enqueue_ready(&mut st, &cfg, ticket, &work.item, &mut targets, now);
                if before == targets.len() {
                    // A full queue is backpressure. There is no handoff to journal yet.
                    st.state = backup;
                    continue;
                }
                queued
            } else {
                targets.clear();
                Vec::new()
            };
            if targets.is_empty() {
                st.state.archive_work.remove(&ticket);
            } else if let Some(entry) = st.state.archive_work.get_mut(&ticket) {
                entry.targets = Some(targets);
            } else {
                st.state = backup;
                continue;
            }
            st.commit_or_revert(backup)?;
            if !queued.is_empty() {
                if work.local_clock.is_none() {
                    let kind = match record {
                        Some(CarriageRecord::SignedRevocation { .. }) => "forward_revocation",
                        _ => "forward_bundle",
                    };
                    audit_forward(&mut inner.state, kind, &work.item.id, &queued);
                    inner.state.save(&inner.state_path)?;
                }
                self.node.notify_worker();
            }
        }
        Ok(())
    }
}

fn work_record_kinds(record: Option<&CarriageRecord>, local: bool) -> (&'static str, &'static str) {
    match record {
        Some(CarriageRecord::SignedBundle { .. }) if local => ("publish_bundle", "forward_bundle"),
        Some(CarriageRecord::SignedBundle { .. }) => ("inbound_bundle", "forward_bundle"),
        Some(CarriageRecord::SignedRevocation { .. }) if local => {
            ("publish_revocation", "forward_revocation")
        }
        Some(CarriageRecord::SignedRevocation { .. }) => {
            ("inbound_revocation", "forward_revocation")
        }
        None => ("inbound_payload", "inbound_payload"),
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_forwarding(
    st: &mut DurableStore,
    cfg: &NodeConfig,
    vault: &Vault,
    node_id: &str,
    audit: &mut CarriageState,
    ticket: u64,
    work: &ArchiveWork,
    record: &CarriageRecord,
    local: bool,
    forward_kind: &'static str,
    now: u64,
    application: &mut WorkApplication,
) {
    let id = work.item.id.as_str();
    let mut item = work.item.clone();
    if !(local || item.hop_limit > 1) {
        return;
    }
    if let CarriageRecord::SignedBundle { bundle } = record
        && let Err(reason) = check_bundle_acl(vault, AclOp::Forward, bundle)
    {
        application.forward_denied = true;
        audit.metrics.acl_forward_denied += 1;
        audit.push_event(forward_kind, id, "denied_acl_forward", reason);
    }
    if application.forward_denied || !permits_export(vault, record, now) || item.expires_at <= now {
        return;
    }
    if !local {
        // Preserve the original origin and sequence so hop history stays intact (loop freedom)
        // and remote withdrawal watermarks remain in the origin's sequence space.
        item.hop_limit -= 1;
        item.path.push(node_id.to_string());
    }
    if !Envelope::Publish(item.clone()).fits_frame_limit() {
        st.state.metrics.policy_rejected += 1;
        audit.push_event(
            forward_kind,
            id,
            "frame_too_large",
            "forwarded carriage frame exceeds MAX_FRAME_BYTES",
        );
        return;
    }
    for (peer_id, peer) in &cfg.peers {
        if work.item.path.contains(peer_id) {
            continue;
        }
        if !peer.enabled {
            application.skipped_peers.insert(peer_id.clone(), "disabled".into());
        } else if !route_allowed(&item.route, &peer.allow_export_routes) {
            application.skipped_peers.insert(peer_id.clone(), "fed_acl_denied".into());
        } else {
            application.pending_peers.insert(peer_id.clone());
        }
    }
    application.queued_peers =
        enqueue_ready(st, cfg, ticket, &item, &mut application.pending_peers, now);
    if !application.pending_peers.is_empty() {
        st.state.archive_work.insert(
            ticket,
            ArchiveWork {
                item,
                local_clock: work.local_clock,
                targets: Some(application.pending_peers.clone()),
            },
        );
    }
}

fn verify(
    vault: &mut Vault,
    audit: &mut CarriageState,
    record: &CarriageRecord,
    (now, uncertainty): (u64, u64),
    receipt: &str,
) -> Result<Applied, Rejection> {
    if vault.state.carriage_receipt.as_deref() == Some(receipt) {
        return Ok(match record {
            CarriageRecord::SignedBundle { .. } => Applied::Bundle(None),
            CarriageRecord::SignedRevocation { revocation } => {
                Applied::Revocation(revocation.payload.clone())
            }
        });
    }
    let result = match record {
        CarriageRecord::SignedBundle { bundle } => {
            authorize_bundle(vault, audit, bundle)?;
            vault
                .ingest_carriage_bundle(bundle.clone(), now, uncertainty, receipt.into())
                .map(|report| Applied::Bundle(Some(report)))
        }
        CarriageRecord::SignedRevocation { revocation } => vault
            .apply_carriage_revocation(revocation.clone(), receipt.into())
            .map(Applied::Revocation),
    };
    result.map_err(|error| rejected_by_vault(audit, error))
}

fn rejected_by_vault(audit: &mut CarriageState, error: VaultError) -> Rejection {
    let code = classify_vault_error(&error, &mut audit.metrics);
    let detail = error.to_string();
    Rejection { code, detail, vault_error: Some(error) }
}

fn authorize_bundle(
    vault: &Vault,
    audit: &mut CarriageState,
    bundle: &SignedBundle,
) -> Result<(), Rejection> {
    if let Err(detail) = check_bundle_public_carriable(bundle) {
        audit.metrics.non_public_item_rejected += 1;
        return Err(Rejection { code: "non_public_item_rejected", detail, vault_error: None });
    }
    if let Err(detail) = check_bundle_acl(vault, AclOp::Reach, bundle) {
        audit.metrics.acl_reach_denied += 1;
        return Err(Rejection { code: "acl_reach_denied", detail, vault_error: None });
    }
    if let Err(detail) = check_bundle_acl(vault, AclOp::Store, bundle) {
        audit.metrics.acl_store_denied += 1;
        return Err(Rejection { code: "acl_store_denied", detail, vault_error: None });
    }
    Ok(())
}

fn permits_export(vault: &Vault, record: &CarriageRecord, now: u64) -> bool {
    match record {
        CarriageRecord::SignedBundle { bundle } => vault.permits_bundle(bundle.clone(), now, true),
        CarriageRecord::SignedRevocation { revocation } => {
            vault.permits_revocation(revocation.clone(), true)
        }
    }
}

fn enqueue_ready(
    st: &mut DurableStore,
    cfg: &NodeConfig,
    ticket: u64,
    item: &PublishItem,
    targets: &mut BTreeSet<String>,
    now: u64,
) -> Vec<String> {
    let mut queued = Vec::new();
    targets.retain(|peer_id| {
        let Some(peer) = cfg.peers.get(peer_id) else {
            return false;
        };
        if !peer.enabled || !route_allowed(&item.route, &peer.allow_export_routes) {
            return false;
        }
        // Give the first retained export for this peer its next queue slot.
        if st.state.archive_work.range(..ticket).any(|(_, work)| {
            work.item.expires_at > now
                && work.targets.as_ref().is_some_and(|targets| targets.contains(peer_id))
        }) {
            return true;
        }
        match st.enqueue_archive(
            peer_id,
            Envelope::Publish(item.clone()),
            peer.max_queue_items,
            peer.max_queue_bytes,
            now,
        ) {
            EnqueueOutcome::Enqueued | EnqueueOutcome::EvictedOldestForWithdraw => {
                queued.push(peer_id.clone());
                false
            }
            EnqueueOutcome::DuplicateInQueue => false,
            EnqueueOutcome::QueueFull => true,
        }
    });
    queued
}

fn audit_forward(audit: &mut CarriageState, kind: &str, id: &str, queued: &[String]) {
    if kind == "forward_revocation" {
        audit.metrics.revocations_forwarded += queued.len() as u64;
    } else {
        audit.metrics.bundles_forwarded += queued.len() as u64;
    }
    audit.push_event(kind, id, "queued", format!("peers={queued:?}"));
}

fn purge_revoked_exports(st: &mut DurableStore, revocation: &RevocationPayload) {
    let revoked = |item: &PublishItem| {
        let Ok(CarriageRecord::SignedBundle { bundle }) = serde_json::from_str(&item.payload)
        else {
            return false;
        };
        let p = &bundle.payload;
        let Ok(origin) = normalize_origin(&p.origin) else {
            return false;
        };
        p.items.iter().any(|entry| {
            let path = normalize_path(&entry.path).ok();
            revocation_matches(revocation, &origin, &p.bundle_id, path.as_deref(), p.version)
        })
    };
    st.state.archive_work.retain(|_, work| work.targets.is_none() || !revoked(&work.item));
    for queue in st.state.queues.values_mut() {
        let count = queue.entries.len();
        queue.entries.retain(|env| !matches!(env, Envelope::Publish(item) if revoked(item)));
        if queue.entries.len() != count {
            queue.bytes = queue.entries.iter().map(Envelope::encoded_len).sum();
        }
    }
}
