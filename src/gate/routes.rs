//! Route file parsing and explicit multi-hop candidate validation.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    net::{SocketAddr, TcpStream},
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, serde::Deserialize, PartialEq, Eq, Debug)]
#[serde(untagged)]
pub(crate) enum Hops {
    Single(SocketAddr),
    Relays(Vec<SocketAddr>),
}

impl Hops {
    // A route group is an operator assertion of identical authority, egress
    // and policy. A local origin can never acquire an alternate egress.
    pub(crate) fn candidates(&self, chain: bool) -> io::Result<&[SocketAddr]> {
        match self {
            Self::Single(addr) => Ok(std::slice::from_ref(addr)),
            Self::Relays(addrs)
                if chain
                    && (2..=4).contains(&addrs.len())
                    && addrs.iter().enumerate().all(|(i, a)| !addrs[..i].contains(a)) =>
            {
                Ok(addrs)
            }
            _ => Err(io::ErrorKind::InvalidInput.into()),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Route {
    pub(crate) target: Hops,
    pub(crate) chain: bool,
    pub(crate) delay_us: u64,
    pub(crate) rate_bps: u64,
    /// Optional total one-way light-time budget (microseconds) from this gate through all
    /// downstream hops to the origin. Defaults to `delay_us` when omitted.
    pub(crate) path_delay_us: Option<u64>,
}

impl Route {
    pub(crate) fn effective_path_delay_us(&self) -> u64 {
        self.path_delay_us.unwrap_or(self.delay_us)
    }
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum RawRoute {
    Four(Hops, bool, u64, u64),
    Five(Hops, bool, u64, u64, u64),
}

impl<'de> serde::Deserialize<'de> for Route {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        match RawRoute::deserialize(deserializer)? {
            RawRoute::Four(target, chain, delay_us, rate_bps) => {
                Ok(Self { target, chain, delay_us, rate_bps, path_delay_us: None })
            }
            RawRoute::Five(target, chain, delay_us, rate_bps, path_delay_us) => {
                Ok(Self { target, chain, delay_us, rate_bps, path_delay_us: Some(path_delay_us) })
            }
        }
    }
}

pub(crate) type Routes = BTreeMap<String, Route>;

#[derive(Default)]
pub(crate) struct RouteCache {
    raw: Vec<u8>,
    parsed: Routes,
}

impl RouteCache {
    pub(crate) fn load(&mut self, dir: &Path) -> io::Result<Routes> {
        let raw = fs::read(dir.join("routes"))?;
        if !self.raw.is_empty() && self.raw == raw {
            return Ok(self.parsed.clone());
        }
        let entries = parse_routes(&raw)?;
        self.raw = raw;
        self.parsed = entries.clone();
        Ok(entries)
    }
}

/// Read an HTTP header block terminated by `\r\n\r\n`, enforcing both a 4,096-byte cap
/// and an overall wall-clock deadline so byte-by-byte trickle clients cannot hold a worker.
pub(crate) fn header_with_deadline(s: &mut TcpStream, timeout: Duration) -> io::Result<String> {
    let deadline = Instant::now() + timeout;
    let mut buf = Vec::new();
    while buf.len() < 4096 {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "header deadline exceeded"));
        };
        if remaining.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "header deadline exceeded"));
        }
        s.set_read_timeout(Some(remaining))?;
        let mut c = [0];
        match s.read(&mut c) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(_) => {
                buf.push(c[0]);
                if buf.ends_with(b"\r\n\r\n") {
                    return String::from_utf8(buf).map_err(io::Error::other);
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

pub(crate) fn parse_routes(raw: &[u8]) -> io::Result<Routes> {
    let entries: Routes = serde_json::from_slice(raw)?;
    for route in entries.values() {
        route.target.candidates(route.chain)?;
        if route.rate_bps == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "route rate_bps must be > 0"));
        }
        if route.path_delay_us.is_some_and(|path_us| path_us < route.delay_us) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "route path_delay_us must be >= local delay_us",
            ));
        }
    }
    Ok(entries)
}

pub(crate) fn routes(dir: &Path) -> io::Result<Routes> {
    parse_routes(&fs::read(dir.join("routes"))?)
}
