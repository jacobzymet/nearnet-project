//! Federation node runtime: configuration, mTLS listener, control commands, and worker loop.

mod control;
mod session;
mod sync;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock, mpsc};
use std::thread;
use std::time::Duration;

use rustls::ServerConfig;
use rustls::crypto::CryptoProvider;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::proto::{Envelope, PublishItem, valid_node_id};
use super::store::DurableStore;
use super::tls::{
    TlsTrustState, build_server_config, load_certified_key, load_certs_pem, ring_provider,
};
use super::{MAX_FRAME_BYTES, MAX_PAYLOAD_BYTES};
use crate::util::{lock_unpoisoned, read_unpoisoned, write_unpoisoned};

pub(crate) const MAX_CTL_LINE_BYTES: usize = MAX_FRAME_BYTES;

fn default_ctl_addr() -> String {
    "127.0.0.1:0".into()
}
fn default_true() -> bool {
    true
}
fn default_max_store_items() -> usize {
    1024
}
fn default_max_store_bytes() -> usize {
    4 * 1024 * 1024
}
fn default_max_seen_entries() -> usize {
    4096
}
fn default_sync_interval_ms() -> u64 {
    60
}
fn default_max_ttl_s() -> u64 {
    86_400
}
fn default_max_item_bytes() -> usize {
    MAX_PAYLOAD_BYTES
}
fn default_max_queue_items() -> usize {
    64
}
fn default_max_queue_bytes() -> usize {
    262_144
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerConfig {
    #[serde(default)]
    pub addr: Option<String>,
    #[serde(default)]
    pub trust_certs: Vec<String>,
    #[serde(default)]
    pub allow_import_routes: Vec<String>,
    #[serde(default)]
    pub allow_export_routes: Vec<String>,
    #[serde(default = "default_true")]
    pub allow_transit: bool,
    #[serde(default = "default_max_ttl_s")]
    pub max_ttl_s: u64,
    #[serde(default = "default_max_item_bytes")]
    pub max_item_bytes: usize,
    #[serde(default = "default_max_queue_items")]
    pub max_queue_items: usize,
    #[serde(default = "default_max_queue_bytes")]
    pub max_queue_bytes: usize,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeConfig {
    pub node_id: String,
    pub listen_addr: String,
    #[serde(default = "default_ctl_addr")]
    pub ctl_addr: String,
    pub cert_path: String,
    pub key_path: String,
    #[serde(default = "default_max_store_items")]
    pub max_store_items: usize,
    #[serde(default = "default_max_store_bytes")]
    pub max_store_bytes: usize,
    #[serde(default = "default_max_seen_entries")]
    pub max_seen_entries: usize,
    #[serde(default = "default_sync_interval_ms")]
    pub sync_interval_ms: u64,
    #[serde(default)]
    pub peers: BTreeMap<String, PeerConfig>,
}

fn resolve_path(base: &Path, p: &str) -> PathBuf {
    let pb = PathBuf::from(p);
    if pb.is_absolute() { pb } else { base.join(pb) }
}

pub(crate) fn envelope_route(env: &Envelope) -> &str {
    match env {
        Envelope::Publish(p) => &p.route,
        Envelope::Withdraw(w) => &w.route,
    }
}

pub(crate) fn validate_loopback_ctl_addr(addr: &str) -> io::Result<SocketAddr> {
    let sock: SocketAddr = addr.parse().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid ctl_addr (must be numeric loopback ip:port): {addr}"),
        )
    })?;
    if !sock.ip().is_loopback() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("ctl_addr must bind loopback only: {addr}"),
        ));
    }
    Ok(sock)
}

pub(crate) fn read_bounded_ctl_line<R: Read>(r: R, max_bytes: usize) -> io::Result<Option<String>> {
    let mut reader = BufReader::new(r.take((max_bytes + 1) as u64));
    let mut buf = Vec::new();
    let n = reader.read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("control request exceeds max_ctl_bytes ({max_bytes})"),
        ));
    }
    let line = String::from_utf8(buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("invalid utf-8: {e}")))?;
    Ok(Some(line))
}

pub fn load_config(dir: &Path) -> io::Result<NodeConfig> {
    let raw = fs::read(dir.join("config.json"))?;
    let cfg: NodeConfig =
        serde_json::from_slice(&raw).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if !valid_node_id(&cfg.node_id) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid node_id in config.json"));
    }
    validate_loopback_ctl_addr(&cfg.ctl_addr)?;
    for peer_id in cfg.peers.keys() {
        if !valid_node_id(peer_id) || peer_id == &cfg.node_id {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid peer_id in config.json: {peer_id}"),
            ));
        }
    }
    Ok(cfg)
}

pub(crate) fn load_tls_state(
    dir: &Path,
    cfg: &NodeConfig,
    provider: &CryptoProvider,
) -> io::Result<TlsTrustState> {
    let identity = load_certified_key(
        &resolve_path(dir, &cfg.cert_path),
        &resolve_path(dir, &cfg.key_path),
        provider,
    )?;
    let mut peer_certs = BTreeMap::new();
    for (peer_id, peer) in &cfg.peers {
        let mut ders = Vec::new();
        for cert_file in &peer.trust_certs {
            let loaded = load_certs_pem(&resolve_path(dir, cert_file))?;
            for c in loaded {
                ders.push(c.as_ref().to_vec());
            }
        }
        peer_certs.insert(peer_id.clone(), ders);
    }
    Ok(TlsTrustState { identity, peer_certs })
}

// Read failures are retryable. Only an explicit denial discards a queued item.
type PayloadPolicy = dyn Fn(&PublishItem, bool, u64) -> Result<bool, String> + Send + Sync;

pub struct Node {
    pub payload_policy: std::sync::OnceLock<Box<PayloadPolicy>>,
    pub dir: PathBuf,
    pub node_id: String,
    pub provider: Arc<CryptoProvider>,
    pub config: RwLock<NodeConfig>,
    pub tls_state: Arc<RwLock<TlsTrustState>>,
    pub server_config: Arc<ServerConfig>,
    pub store: Mutex<DurableStore>,
    pub sync_mu: Mutex<()>,
    pub partitioned_peers: RwLock<BTreeSet<String>>,
    pub force_disable_transit: AtomicBool,
    /// Set by `carriage` once its payload policy validates forwarded records, allowing verified
    /// forwards to use peers whose blind `allow_transit` flag is disabled.
    pub verified_transit: AtomicBool,
    pub shutdown: AtomicBool,
    pub wake_lock: Mutex<u64>,
    pub wake_cv: Condvar,
    archive_wake_lock: Mutex<bool>,
    archive_wake_cv: Condvar,
    pub fed_addr: RwLock<String>,
    pub ctl_addr: RwLock<String>,
}

impl Node {
    pub fn open(dir: PathBuf) -> io::Result<Arc<Self>> {
        let cfg = load_config(&dir)?;
        let provider = ring_provider();
        let tls_state = Arc::new(RwLock::new(load_tls_state(&dir, &cfg, &provider)?));
        let server_config = build_server_config(provider.clone(), tls_state.clone())?;
        let store = DurableStore::load(
            &dir,
            cfg.max_store_items,
            cfg.max_store_bytes,
            cfg.max_seen_entries,
        )?;
        Ok(Arc::new(Self {
            payload_policy: Default::default(),
            dir,
            node_id: cfg.node_id.clone(),
            provider,
            config: RwLock::new(cfg),
            tls_state,
            server_config,
            store: Mutex::new(store),
            sync_mu: Mutex::new(()),
            partitioned_peers: RwLock::new(BTreeSet::new()),
            force_disable_transit: AtomicBool::new(false),
            verified_transit: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            wake_lock: Mutex::new(0),
            wake_cv: Condvar::new(),
            archive_wake_lock: Mutex::new(false),
            archive_wake_cv: Condvar::new(),
            fed_addr: RwLock::new(String::new()),
            ctl_addr: RwLock::new(String::new()),
        }))
    }

    pub fn notify_worker(&self) {
        let mut g = lock_unpoisoned(&self.wake_lock);
        *g = g.wrapping_add(1);
        self.wake_cv.notify_all();
    }

    pub fn notify_archive_worker(&self) {
        *lock_unpoisoned(&self.archive_wake_lock) = true;
        self.archive_wake_cv.notify_one();
    }

    pub fn wait_archive_worker(&self, timeout: Duration) {
        let pending = lock_unpoisoned(&self.archive_wake_lock);
        let (mut pending, _) = self
            .archive_wake_cv
            .wait_timeout_while(pending, timeout, |wake| {
                !*wake && !self.shutdown.load(Ordering::SeqCst)
            })
            .unwrap_or_else(|err| err.into_inner());
        *pending = false;
    }

    pub fn is_partitioned(&self, peer_id: &str) -> bool {
        let g = read_unpoisoned(&self.partitioned_peers);
        g.contains("*") || g.contains(peer_id)
    }

    pub fn reload(&self) -> io::Result<()> {
        let mut cfg = load_config(&self.dir)?;
        if self.force_disable_transit.load(Ordering::SeqCst) {
            for peer in cfg.peers.values_mut() {
                peer.allow_transit = false;
            }
        }
        if cfg.node_id != self.node_id {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot change node_id across reload",
            ));
        }
        {
            let cur = read_unpoisoned(&self.config);
            if cfg.ctl_addr != cur.ctl_addr {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "cannot change ctl_addr across reload",
                ));
            }
            if cfg.listen_addr != cur.listen_addr {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "cannot change listen_addr across reload",
                ));
            }
        }
        let new_tls = load_tls_state(&self.dir, &cfg, &self.provider)?;
        let max_store_items = cfg.max_store_items;
        let max_store_bytes = cfg.max_store_bytes;
        let max_seen_entries = cfg.max_seen_entries;
        {
            let mut st = lock_unpoisoned(&self.store);
            let backup = st.state.clone();
            let prev_items = st.max_store_items;
            let prev_bytes = st.max_store_bytes;
            let prev_seen = st.max_seen_entries;
            st.max_store_items = max_store_items;
            st.max_store_bytes = max_store_bytes;
            st.max_seen_entries = max_seen_entries;
            st.state.metrics.reloads += 1;
            if let Err(e) = st.commit_or_revert(backup) {
                st.max_store_items = prev_items;
                st.max_store_bytes = prev_bytes;
                st.max_seen_entries = prev_seen;
                return Err(e);
            }
        }
        *write_unpoisoned(&self.tls_state) = new_tls;
        *write_unpoisoned(&self.config) = cfg;
        self.notify_worker();
        self.notify_archive_worker();
        Ok(())
    }

    pub fn run(self: Arc<Self>) -> io::Result<()> {
        self.run_with_ready(None)
    }

    pub fn run_with_ready(
        self: Arc<Self>,
        ready_tx: Option<mpsc::Sender<io::Result<(String, String)>>>,
    ) -> io::Result<()> {
        let bind_listeners = || -> io::Result<(TcpListener, String, TcpListener, String)> {
            let (listen_addr, ctl_addr_cfg) = {
                let c = read_unpoisoned(&self.config);
                (c.listen_addr.clone(), c.ctl_addr.clone())
            };
            let ctl_sock = validate_loopback_ctl_addr(&ctl_addr_cfg)?;

            let fed_listener = TcpListener::bind(&listen_addr)?;
            fed_listener.set_nonblocking(true)?;
            let fed_local = fed_listener.local_addr()?.to_string();

            let ctl_listener = TcpListener::bind(ctl_sock)?;
            let ctl_local_sock = ctl_listener.local_addr()?;
            if !ctl_local_sock.ip().is_loopback() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("ctl listener bound non-loopback address: {ctl_local_sock}"),
                ));
            }
            ctl_listener.set_nonblocking(true)?;
            let ctl_local = ctl_local_sock.to_string();
            Ok((fed_listener, fed_local, ctl_listener, ctl_local))
        };

        let (fed_listener, fed_local, ctl_listener, ctl_local) = match bind_listeners() {
            Ok(bound) => bound,
            Err(err) => {
                if let Some(tx) = ready_tx {
                    let _ = tx.send(Err(io::Error::new(err.kind(), err.to_string())));
                }
                return Err(err);
            }
        };

        // Publish bound addresses only after both listeners are active.
        *write_unpoisoned(&self.fed_addr) = fed_local.clone();
        *write_unpoisoned(&self.ctl_addr) = ctl_local.clone();

        let worker_node = self.clone();
        let worker_handle = thread::spawn(move || worker_node.delivery_loop());

        let ctl_node = self.clone();
        let ctl_handle = thread::spawn(move || ctl_node.ctl_accept_loop(ctl_listener));

        if let Some(tx) = ready_tx {
            let _ = tx.send(Ok((fed_local.clone(), ctl_local.clone())));
        }

        // Announce bound addresses cleanly on stdout.
        println!(
            "{}",
            json!({
                "node_id": self.node_id,
                "fed_addr": fed_local,
                "ctl_addr": ctl_local
            })
        );
        io::stdout().flush()?;

        while !self.shutdown.load(Ordering::SeqCst) {
            match fed_listener.accept() {
                Ok((stream, _addr)) => {
                    let n = self.clone();
                    thread::spawn(move || n.handle_inbound(stream));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(20));
                }
            }
        }

        self.notify_worker();
        self.notify_archive_worker();
        let _ = worker_handle.join();
        let _ = ctl_handle.join();
        *write_unpoisoned(&self.fed_addr) = String::new();
        *write_unpoisoned(&self.ctl_addr) = String::new();
        lock_unpoisoned(&self.store).save()?;
        Ok(())
    }

    /// Disable blind federation transit for every configured peer (carriage owns forwarding).
    pub fn disable_blind_transit(&self) {
        self.force_disable_transit.store(true, Ordering::SeqCst);
        let mut cfg = write_unpoisoned(&self.config);
        for peer in cfg.peers.values_mut() {
            peer.allow_transit = false;
        }
    }

    /// Permit outbound forwarding of records validated by the carriage payload policy even though
    /// blind transit is disabled on every peer.
    pub fn enable_verified_transit(&self) {
        self.verified_transit.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests;
