//! Deterministic virtual federation and packet-event replay.
//!
//! The default invocation runs a six-phase two-peer federation scenario in a temporary
//! directory and a packet queue/loss validation case, printing one JSON report from
//! explicit seeds and virtual timestamps without reading the wall clock.

mod packet;
mod virtual_fed;

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

use crate::cli::usage_error;
use crate::replay::packet::{PacketEventReport, run_packet_event_case};
use crate::replay::virtual_fed::{VirtualFederationReport, run_virtual_federation};

pub(crate) const DEFAULT_BASE_UNIX_S: u64 = 1_700_000_000;
pub(crate) const DEFAULT_BPS: u64 = 64_000;
pub(crate) const DEFAULT_LIGHT_US: u64 = 1_280_000;
pub(crate) const DEFAULT_SEED: u64 = 20261223;

const USAGE: &str = "usage: replay [--base-unix-s <u64>] [--bps <u64>] [--light-us <u64>] [--seed <u64>] [--out <path>]\n\
note: --base-unix-s, --bps (> 0), and --light-us configure the virtual federation replay;\n\
      the packet-event validation case uses fixed reference link parameters (128000 bps, 250000 us) with --seed.";

pub(crate) const TRACKED_IDS: [&str; 5] =
    ["item-valid", "item-persist", "item-short-lease", "item-acl-conflict", "item-acl-probe"];

static TEMP_RUN_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) struct TempDirGuard {
    pub(crate) path: PathBuf,
}

impl TempDirGuard {
    pub(crate) fn new(prefix: &str) -> io::Result<Self> {
        let n = TEMP_RUN_SEQ.fetch_add(1, Ordering::SeqCst);
        let path = env::temp_dir().join(format!("nearnet-{prefix}-{}-{n}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self { path })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ReplayArgs {
    pub(crate) base_unix_s: u64,
    pub(crate) bps: u64,
    pub(crate) light_us: u64,
    pub(crate) seed: u64,
    pub(crate) out_path: Option<PathBuf>,
}

impl Default for ReplayArgs {
    fn default() -> Self {
        Self {
            base_unix_s: DEFAULT_BASE_UNIX_S,
            bps: DEFAULT_BPS,
            light_us: DEFAULT_LIGHT_US,
            seed: DEFAULT_SEED,
            out_path: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct FullVirtualOutput {
    schema_version: u32,
    federation: VirtualFederationReport,
    packet_event: PacketEventReport,
}

fn parse_args(argv: &[String]) -> Result<Option<ReplayArgs>, String> {
    let mut out = ReplayArgs::default();
    let mut i = 1;
    while i < argv.len() {
        let flag = argv[i].as_str();
        match flag {
            "--base-unix-s" | "--bps" | "--light-us" | "--seed" | "--out" => {
                i += 1;
                let value = argv.get(i).ok_or_else(|| format!("missing value for {flag}"))?;
                match flag {
                    "--base-unix-s" => {
                        out.base_unix_s =
                            value.parse().map_err(|_| format!("invalid {flag}: {value}"))?;
                    }
                    "--bps" => {
                        out.bps = value.parse().map_err(|_| format!("invalid {flag}: {value}"))?;
                        if out.bps == 0 {
                            return Err("invalid --bps: must be > 0".into());
                        }
                    }
                    "--light-us" => {
                        out.light_us =
                            value.parse().map_err(|_| format!("invalid {flag}: {value}"))?;
                    }
                    "--seed" => {
                        out.seed = value.parse().map_err(|_| format!("invalid {flag}: {value}"))?;
                    }
                    "--out" => out.out_path = Some(PathBuf::from(value)),
                    _ => return Err(format!("unknown argument: {flag}")),
                }
            }
            "--help" | "-h" => return Ok(None),
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 1;
    }
    Ok(Some(out))
}

pub fn cli_main() -> io::Result<()> {
    let argv: Vec<String> = env::args().collect();
    let args = match parse_args(&argv) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{USAGE}");
            return Ok(());
        }
        Err(msg) => {
            eprintln!("{msg}");
            usage_error(USAGE);
        }
    };
    let federation = run_virtual_federation(&args)?;
    let packet_event = run_packet_event_case(args.seed).map_err(io::Error::other)?;
    let report = FullVirtualOutput { schema_version: 1, federation, packet_event };
    let rendered = serde_json::to_string_pretty(&report).map_err(io::Error::other)?;
    if let Some(path) = args.out_path {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, format!("{rendered}\n"))?;
    } else {
        println!("{rendered}");
    }
    Ok(())
}

#[cfg(test)]
pub(crate) use virtual_fed::VirtualPeer;

#[cfg(test)]
mod tests;
