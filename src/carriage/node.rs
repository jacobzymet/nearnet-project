//! Live carriage node: vault and fed state, control socket, audit log, and worker lifecycle.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::carriage::filter::{check_bundle_acl, check_bundle_public_carriable};
use crate::fed::node::Node;
use crate::fed::proto::now_unix_s;
use crate::fs_util::write_json_atomic;
use crate::util::lock_unpoisoned;
use crate::vault::model::{AclOp, SignedBundle, SignedRevocation};
use crate::vault::store::Vault;

pub(crate) const MAX_AUDIT_EVENTS: usize = 100;

/// Strict wire carriage payload schema. Unprotected arbitrary payloads are rejected.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "carriage_kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum CarriageRecord {
    SignedBundle { bundle: SignedBundle },
    SignedRevocation { revocation: SignedRevocation },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct CarriageMetrics {
    pub(crate) bundles_published_local: u64,
    pub(crate) bundles_ingested_remote: u64,
    pub(crate) bundles_forwarded: u64,
    pub(crate) revocations_published_local: u64,
    pub(crate) revocations_applied_remote: u64,
    pub(crate) revocations_forwarded: u64,
    pub(crate) acl_reach_denied: u64,
    pub(crate) acl_store_denied: u64,
    pub(crate) acl_forward_denied: u64,
    pub(crate) non_public_item_rejected: u64,
    pub(crate) unprotected_payload_rejected: u64,
    pub(crate) signature_or_publisher_rejected: u64,
    pub(crate) stale_replay_rejected: u64,
    pub(crate) revoked_or_expired_rejected: u64,
    pub(crate) queries_served: u64,
    pub(crate) queries_denied: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AuditEvent {
    pub(crate) at: u64,
    pub(crate) kind: String,
    pub(crate) id: String,
    pub(crate) outcome: String,
    pub(crate) detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct CarriageState {
    #[serde(default, rename = "processed_fed_ids", skip_serializing)]
    legacy_processed_fed_ids: BTreeSet<String>,
    pub(crate) metrics: CarriageMetrics,
    pub(crate) events: Vec<AuditEvent>,
}

impl CarriageState {
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        if path.exists() {
            let raw = fs::read(path)?;
            serde_json::from_slice(&raw).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
        } else {
            Ok(Self::default())
        }
    }

    pub(crate) fn save(&self, path: &Path) -> io::Result<()> {
        write_json_atomic(path, self)
    }

    pub(crate) fn push_event(
        &mut self,
        kind: &str,
        id: &str,
        outcome: &str,
        detail: impl Into<String>,
    ) {
        self.events.push(AuditEvent {
            at: now_unix_s(),
            kind: kind.to_string(),
            id: id.to_string(),
            outcome: outcome.to_string(),
            detail: detail.into(),
        });
        if self.events.len() > MAX_AUDIT_EVENTS {
            let drop_n = self.events.len() - MAX_AUDIT_EVENTS;
            self.events.drain(0..drop_n);
        }
    }
}

pub(crate) struct CarriageInner {
    pub(crate) vault: Vault,
    pub(crate) vault_dir: PathBuf,
    pub(crate) state: CarriageState,
    pub(crate) state_path: PathBuf,
}

pub(crate) struct CarriageNode {
    pub(crate) node: Arc<Node>,
    pub(crate) inner: Mutex<CarriageInner>,
    pub(crate) carriage_ctl_addr: Mutex<String>,
    pub(crate) shutdown: AtomicBool,
}

struct ReadyFileGuard(Option<PathBuf>);

impl Drop for ReadyFileGuard {
    fn drop(&mut self) {
        if let Some(ref path) = self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

impl CarriageNode {
    pub(crate) fn open(dir: &Path) -> io::Result<Arc<Self>> {
        let fed_dir = dir.join("fed");
        let vault_dir = dir.join("vault");
        let state_path = dir.join("carriage_state.json");

        let node = Node::open(fed_dir)?;
        node.disable_blind_transit();
        node.enable_verified_transit();

        let vault =
            Vault::open(&vault_dir).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut state = CarriageState::load(&state_path)?;
        let legacy_ids = std::mem::take(&mut state.legacy_processed_fed_ids);
        {
            let mut st = lock_unpoisoned(&node.store);
            if !st.state.items.is_empty() {
                let backup = st.state.clone();
                let ids: Vec<_> = st.state.items.keys().cloned().collect();
                for id in ids {
                    if legacy_ids.contains(&id) {
                        st.state.items.remove(&id);
                    } else {
                        let _ = st.stage_archive(&id, None);
                    }
                }
                st.commit_or_revert(backup)?;
            }
        }
        if !legacy_ids.is_empty() {
            state.save(&state_path)?;
        }
        // Transport reads the latest committed vault snapshot outside the journal lock.
        let policy_dir = vault_dir.clone();
        node.payload_policy
            .set(Box::new(move |item, outgoing, now| {
                let snapshot = Vault::snapshot(&policy_dir)?;
                Ok(match serde_json::from_str::<CarriageRecord>(&item.payload) {
                    Ok(CarriageRecord::SignedBundle { bundle }) => {
                        check_bundle_public_carriable(&bundle).is_ok()
                            && (!outgoing
                                || check_bundle_acl(&snapshot, AclOp::Forward, &bundle).is_ok())
                            && snapshot.permits_bundle(bundle, now, outgoing)
                    }
                    Ok(CarriageRecord::SignedRevocation { revocation }) => {
                        snapshot.permits_revocation(revocation, outgoing)
                    }
                    Err(_) => false,
                })
            }))
            .map_err(|_| io::Error::other("duplicate archive policy"))?;

        Ok(Arc::new(Self {
            node,
            inner: Mutex::new(CarriageInner { vault, vault_dir, state, state_path }),
            carriage_ctl_addr: Mutex::new(String::new()),
            shutdown: AtomicBool::new(false),
        }))
    }

    pub(crate) fn run(
        self: Arc<Self>,
        ctl_bind: &str,
        ready_file: Option<PathBuf>,
    ) -> io::Result<()> {
        if let Some(ref path) = ready_file {
            match fs::remove_file(path) {
                Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
                _ => {}
            }
        }
        if !ctl_bind.parse::<SocketAddr>().is_ok_and(|addr| addr.ip().is_loopback()) {
            return Err(io::Error::other("control must be a numeric loopback address"));
        }
        let ctl_listener = TcpListener::bind(ctl_bind)?;
        ctl_listener.set_nonblocking(true)?;
        let ctl_local = ctl_listener.local_addr()?.to_string();
        *lock_unpoisoned(&self.carriage_ctl_addr) = ctl_local.clone();

        // Start underlying fed::node::Node (real TLS 1.3 mTLS listener + durable delivery worker)
        // and wait until BOTH fed and ctl listeners are bound before publishing readiness.
        let (ready_tx, ready_rx) = mpsc::channel();
        let fed_node = self.node.clone();
        let fed_handle = thread::spawn(move || fed_node.run_with_ready(Some(ready_tx)));

        let startup = ready_rx.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|err| {
            Err(io::Error::other(format!("waiting for federation listeners: {err}")))
        });
        let (fed_local, _) = match startup {
            Ok(addrs) => addrs,
            Err(err) => {
                self.node.shutdown.store(true, Ordering::SeqCst);
                self.node.notify_worker();
                let _ = fed_handle.join();
                return Err(err);
            }
        };

        let ready_payload = json!({
            "ok": true,
            "node_id": self.node.node_id,
            "fed_addr": fed_local,
            "carriage_ctl_addr": ctl_local,
        });
        if let Some(ref rf) = ready_file {
            if let Err(err) = write_json_atomic(rf, &ready_payload) {
                self.node.shutdown.store(true, Ordering::SeqCst);
                self.node.notify_worker();
                let _ = fed_handle.join();
                return Err(err);
            }
        } else {
            eprintln!("{ready_payload}");
        }
        let _ready_guard = ReadyFileGuard(ready_file);

        // Background verification & ingestion loop (wakes on inbound/queue events).
        let ingest_self = self.clone();
        let ingest_handle = thread::spawn(move || {
            while !ingest_self.shutdown.load(Ordering::SeqCst) {
                if ingest_self.has_pending_archive_work()
                    && let Err(e) = ingest_self.process_inbound_items()
                {
                    eprintln!("nearnet: carriage inbound processing failed: {e}");
                }
                ingest_self.node.wait_archive_worker(Duration::from_millis(250));
            }
        });

        while !self.shutdown.load(Ordering::SeqCst) && !fed_handle.is_finished() {
            match ctl_listener.accept() {
                Ok((mut stream, addr)) => {
                    if !addr.ip().is_loopback() {
                        continue;
                    }
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    let reader = BufReader::new(match stream.try_clone() {
                        Ok(s) => s,
                        Err(_) => continue,
                    });
                    let mut line = String::new();
                    let resp = match reader.take(262145).read_line(&mut line) {
                        Err(e) => json!({"ok": false, "error": format!("read error: {e}")}),
                        Ok(0) => continue,
                        Ok(_) if line.len() > 262144 => {
                            json!({"ok": false, "error": "control request too large"})
                        }
                        Ok(_) if line.trim().is_empty() => continue,
                        Ok(_) => match serde_json::from_str::<Value>(&line) {
                            Ok(req) => self.handle_ctl_request(req),
                            Err(e) => json!({"ok": false, "error": format!("invalid json: {e}")}),
                        },
                    };
                    let _ = writeln!(stream, "{resp}");
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        }

        self.shutdown.store(true, Ordering::SeqCst);
        self.node.shutdown.store(true, Ordering::SeqCst);
        self.node.notify_worker();
        self.node.notify_archive_worker();
        let _ = ingest_handle.join();
        fed_handle.join().map_err(|_| io::Error::other("federation worker panicked"))??;
        {
            let inner = lock_unpoisoned(&self.inner);
            inner.state.save(&inner.state_path)?;
        }
        Ok(())
    }

    pub(crate) fn has_pending_archive_work(&self) -> bool {
        !lock_unpoisoned(&self.node.store).state.archive_work.is_empty()
    }
}
