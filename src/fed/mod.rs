//! Federation node protocol, durable store, mTLS transport, and peer CLI.
//!
//! Node state is persisted under the configured data directory and updated by the
//! live `peer` service. The protocol frames and validation helpers are shared with
//! `carriage` and `replay`.

pub(crate) mod node;
pub(crate) mod proto;
pub(crate) mod store;
pub(crate) mod tls;

pub(crate) const PROTOCOL_VERSION: u32 = 1;
pub(crate) const MAX_FRAME_BYTES: usize = 131_072; // 128 KiB
pub(crate) const MAX_PAYLOAD_BYTES: usize = 65_536; // 64 KiB
pub(crate) const MAX_ID_LEN: usize = 128;
pub(crate) const MAX_ROUTE_LEN: usize = 128;
pub(crate) const MAX_NODE_ID_LEN: usize = 64;
pub(crate) const MAX_REASON_LEN: usize = 256;
pub(crate) const MAX_HOPS: u8 = 16;
pub(crate) const MAX_FRAMES_PER_CONN: usize = 256;
pub(crate) const IO_TIMEOUT_MS: u64 = 5_000;
pub(crate) const PUBLIC_EXPORT_CLASS: &str = "public_export";

const USAGE: &str = "usage: peer run <data-dir> | peer ctl <ctl-addr> <json-cmd>";

enum PeerCommand {
    Run(std::path::PathBuf),
    Ctl { addr: String, cmd: String },
}

fn parse_args(args: &[String]) -> Result<Option<PeerCommand>, String> {
    if crate::cli::help_requested(args) {
        return Ok(None);
    }
    let Some(cmd) = args.get(1).map(String::as_str) else {
        return Err("missing command".into());
    };
    let command = match cmd {
        "run" => {
            if args.len() != 3 {
                return Err("run expects <data-dir>".into());
            }
            PeerCommand::Run(std::path::PathBuf::from(&args[2]))
        }
        "ctl" => {
            if args.len() != 4 {
                return Err("ctl expects <ctl-addr> <json-cmd>".into());
            }
            PeerCommand::Ctl { addr: args[2].clone(), cmd: args[3].clone() }
        }
        other => {
            // Convenience fallback: allow `peer <data-dir>` directly.
            let path = std::path::Path::new(other);
            if args.len() == 2 && path.is_dir() {
                PeerCommand::Run(path.to_path_buf())
            } else {
                return Err(format!("unknown subcommand: {other}"));
            }
        }
    };
    Ok(Some(command))
}

pub fn peer_cli_main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let command = match parse_args(&args) {
        Ok(Some(command)) => command,
        Ok(None) => {
            println!("{USAGE}");
            return Ok(());
        }
        Err(msg) => {
            eprintln!("{msg}");
            crate::cli::usage_error(USAGE);
        }
    };
    match command {
        PeerCommand::Run(dir) => {
            let node = node::Node::open(dir)?;
            node.run()
        }
        PeerCommand::Ctl { addr, cmd } => crate::cli::line_rpc(&addr, &cmd),
    }
}

#[cfg(test)]
mod tests;
