//! Per-connection CONNECT proxy with finite-rate delay, route checks, and bidirectional relay.

use crate::arrival_us;
use crate::fs_util::write_atomic_relaxed;
use crate::gate::routes::{Route, RouteCache, Routes, header_with_deadline};
use crate::util::lock_unpoisoned;
use std::{
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) const BASE_READ_TIMEOUT: Duration = Duration::from_secs(90);
pub(crate) const BASE_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const DELAY_TIMEOUT_MARGIN: Duration = Duration::from_secs(30);
pub(crate) const DEFAULT_MAX_CONCURRENT_CONNECTIONS: usize = 256;

/// Scale tunnel read/write timeouts with the full path one-way light-time budget so long-delay
/// and asymmetric multi-hop paths (e.g., 1 s + 46 s or 91 s + 91 s = 182 s Earth-Mars) are not
/// prematurely severed while waiting for a downstream CONNECT reply or origin response.
pub(crate) fn io_timeout_for_route(
    route: &Route,
    base_timeout: Duration,
    margin: Duration,
) -> Duration {
    base_timeout.max(
        Duration::from_micros(route.effective_path_delay_us().saturating_mul(3))
            .saturating_add(margin),
    )
}

pub(crate) struct ConnectionPermit {
    active: Arc<AtomicUsize>,
}

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone)]
pub(crate) struct Gate {
    pub(crate) trace: bool,
    pub(crate) dir: PathBuf,
    pub(crate) count: Arc<Mutex<(u64, u64)>>,
    pub(crate) route_cache: Arc<Mutex<RouteCache>>,
    pub(crate) active_connections: Arc<AtomicUsize>,
    pub(crate) max_connections: usize,
    pub(crate) base_read_timeout: Duration,
    pub(crate) base_write_timeout: Duration,
    pub(crate) delay_timeout_margin: Duration,
}

impl Gate {
    pub(crate) fn new(trace: bool, dir: PathBuf, max_connections: usize) -> Self {
        Self {
            trace,
            dir,
            count: Default::default(),
            route_cache: Default::default(),
            active_connections: Arc::new(AtomicUsize::new(0)),
            max_connections: max_connections.max(1),
            base_read_timeout: BASE_READ_TIMEOUT,
            base_write_timeout: BASE_WRITE_TIMEOUT,
            delay_timeout_margin: DELAY_TIMEOUT_MARGIN,
        }
    }

    pub(crate) fn try_acquire_connection(&self) -> Option<ConnectionPermit> {
        let mut current = self.active_connections.load(Ordering::Acquire);
        loop {
            if current >= self.max_connections {
                return None;
            }
            match self.active_connections.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(ConnectionPermit { active: self.active_connections.clone() }),
                Err(observed) => current = observed,
            }
        }
    }

    fn load_routes(&self) -> io::Result<Routes> {
        lock_unpoisoned(&self.route_cache).load(&self.dir)
    }

    pub(crate) fn serve(&self, mut client: TcpStream) -> io::Result<()> {
        client.set_write_timeout(Some(self.base_write_timeout))?;
        let request = header_with_deadline(&mut client, self.base_read_timeout)?;
        let mut words = request.lines().next().unwrap_or("").split_ascii_whitespace();
        if words.next() != Some("CONNECT") {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let name = words.next().unwrap_or("");
        let Some(route) = self.load_routes()?.remove(name) else {
            return client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n");
        };
        let io_timeout =
            io_timeout_for_route(&route, self.base_read_timeout, self.delay_timeout_margin);
        let write_timeout = io_timeout.max(self.base_write_timeout);
        client.set_read_timeout(Some(io_timeout))?;
        client.set_write_timeout(Some(write_timeout))?;
        let allowed = || -> io::Result<bool> {
            Ok(self.load_routes()?.get(name) == Some(&route)
                && !self.dir.join("down").try_exists()?)
        };
        let transmit = |len: usize, reverse: bool| -> io::Result<()> {
            let mut remaining =
                arrival_us(0, len as u64, route.rate_bps, route.delay_us, allowed()?)
                    .ok_or(io::ErrorKind::NotConnected)?;
            // Demo-only stream on the private process pipe. No payload or host names.
            let trace_start = (route.chain && self.trace)
                .then(|| SystemTime::now().duration_since(UNIX_EPOCH).ok())
                .flatten();
            let report = |duration: u64| {
                if let Some(start) = trace_start {
                    let _ = writeln!(io::stdout(), "{} {duration} {reverse}", start.as_micros());
                }
            };
            report(remaining);
            while remaining > 0 {
                let sleep = remaining.min(100000);
                thread::sleep(Duration::from_micros(sleep));
                remaining -= sleep;
                let active = allowed();
                if !matches!(active, Ok(true)) {
                    report(0); // Cancel this in-flight chunk on route loss.
                    active?;
                    return Err(io::ErrorKind::ConnectionAborted.into());
                }
            }
            if route.chain {
                let mut count = lock_unpoisoned(&self.count);
                count.0 += len as u64;
                count.1 += 1;
                write_atomic_relaxed(&self.dir.join("bytes"), count.0.to_string().as_bytes())?;
                write_atomic_relaxed(&self.dir.join("chunks"), count.1.to_string().as_bytes())?;
            }
            Ok(())
        };
        let connect = format!("CONNECT {name} HTTP/1.1\r\nHost: {name}\r\n\r\n");
        let candidates = route.target.candidates(route.chain)?;
        let timeout = Duration::from_secs(10) / candidates.len() as u32;
        let mut connected = None;
        for next in candidates {
            transmit(connect.len(), false)?;
            // The only retry point is a TCP dial failure before any header,
            // handshake bytes or application data have reached this hop.
            match TcpStream::connect_timeout(next, timeout) {
                Ok(socket) => {
                    connected = Some(socket);
                    break;
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::ConnectionRefused
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::HostUnreachable
                            | io::ErrorKind::NetworkUnreachable
                    ) =>
                {
                    continue;
                }
                Err(err) => return Err(err),
            }
        }
        let mut peer = connected.ok_or(io::ErrorKind::NotConnected)?;
        if !allowed()? {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        peer.set_read_timeout(Some(io_timeout))?;
        peer.set_write_timeout(Some(write_timeout))?;
        let ready = b"HTTP/1.1 200 Connection Established\r\n\r\n";
        if route.chain {
            peer.write_all(connect.as_bytes())?;
            if !header_with_deadline(&mut peer, io_timeout)?.starts_with("HTTP/1.1 200 ") {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            // Restore full tunnel read timeout after header deadline tightened SO_RCVTIMEO.
            peer.set_read_timeout(Some(io_timeout))?;
        }
        transmit(ready.len(), true)?;
        client.write_all(ready)?;
        let pipe = |mut a: &TcpStream, mut b: &TcpStream, reverse: bool| {
            let mut buf = [0; 32768];
            while let Ok(n) = a.read(&mut buf) {
                if n == 0 || transmit(n, reverse).is_err() || b.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            let _ = b.shutdown(Shutdown::Both);
            let _ = a.shutdown(Shutdown::Both);
        };
        thread::scope(|s| {
            s.spawn(|| pipe(&peer, &client, true));
            pipe(&client, &peer, false)
        });
        Ok(())
    }
}
