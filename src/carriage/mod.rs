//! Vault and federation carriage node CLI and mTLS wire probe.
//!
//! The `run` subcommand persists per-node carriage state under the given directory;
//! signing and keygen commands are pure CLI helpers over the vault primitives.

mod control;
mod filter;
mod journal;
mod node;

use std::collections::BTreeMap;
use std::env;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConnection, StreamOwned};
use serde_json::{Value, json};

use crate::carriage::node::CarriageNode;
use crate::cli::{
    help_requested, line_rpc, next_flag_value, print_json_error, print_json_pretty, read_input,
    usage_error,
};
use crate::fed::proto::{Frame, PublishItem, read_frame, write_frame};
use crate::fed::tls::{
    TlsTrustState, build_client_config, load_certified_key, load_certs_pem, ring_provider,
};
use crate::fed::{IO_TIMEOUT_MS, PROTOCOL_VERSION};
use crate::vault::crypto::generate_keypair_hex;
use crate::vault::model::{BundlePayload, RevocationPayload};
use crate::vault::store::Vault;

const USAGE: &str = "usage: carriage <command> [options]\n\
commands:\n\
  run <node-dir> [--ctl-addr ADDR] [--ready-file PATH]\n\
  ctl <carriage-ctl-addr> <json-cmd>\n\
  keygen\n\
  sign-bundle --key <pkcs8-hex> [--in <path|->]\n\
  sign-revocation --key <pkcs8-hex> [--in <path|->]\n\
  raw-send-probe --sender-id ID --cert PATH --key PATH --target-id ID --target-cert PATH --target-addr ADDR [--in <path|->]";

enum CarriageCommand {
    Run {
        dir: PathBuf,
        ctl_addr: String,
        ready_file: Option<PathBuf>,
    },
    Ctl {
        addr: String,
        cmd: String,
    },
    Keygen,
    SignBundle {
        key: String,
        in_path: Option<String>,
    },
    SignRevocation {
        key: String,
        in_path: Option<String>,
    },
    RawSendProbe {
        sender_id: String,
        cert: PathBuf,
        key: PathBuf,
        target_id: String,
        target_cert: PathBuf,
        target_addr: String,
        in_path: Option<String>,
    },
}

fn parse_run_args(args: &[String]) -> Result<CarriageCommand, String> {
    let Some(dir) = args.get(2) else {
        return Err("run expects <node-dir>".into());
    };
    if dir.starts_with('-') {
        return Err(format!("invalid node-dir: {dir}"));
    }
    let mut ctl_addr = "127.0.0.1:0".to_string();
    let mut ready_file = None;
    let mut i = 3;
    while i < args.len() {
        match args[i].as_str() {
            "--ctl-addr" => ctl_addr = next_flag_value(args, &mut i, "--ctl-addr")?,
            "--ready-file" => {
                ready_file = Some(PathBuf::from(next_flag_value(args, &mut i, "--ready-file")?));
            }
            other => return Err(format!("unknown argument for run: {other}")),
        }
        i += 1;
    }
    Ok(CarriageCommand::Run { dir: PathBuf::from(dir), ctl_addr, ready_file })
}

fn parse_sign_args(args: &[String]) -> Result<(String, Option<String>), String> {
    let mut key = None;
    let mut in_path = None;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--key" => key = Some(next_flag_value(args, &mut i, "--key")?),
            "--in" => in_path = Some(next_flag_value(args, &mut i, "--in")?),
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 1;
    }
    let key = key.ok_or_else(|| "missing --key".to_string())?;
    Ok((key, in_path))
}

fn parse_raw_probe_args(args: &[String]) -> Result<CarriageCommand, String> {
    let mut sender_id = None;
    let mut cert = None;
    let mut key = None;
    let mut target_id = None;
    let mut target_cert = None;
    let mut target_addr = None;
    let mut in_path = None;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--sender-id" => sender_id = Some(next_flag_value(args, &mut i, "--sender-id")?),
            "--cert" => cert = Some(PathBuf::from(next_flag_value(args, &mut i, "--cert")?)),
            "--key" => key = Some(PathBuf::from(next_flag_value(args, &mut i, "--key")?)),
            "--target-id" => target_id = Some(next_flag_value(args, &mut i, "--target-id")?),
            "--target-cert" => {
                target_cert = Some(PathBuf::from(next_flag_value(args, &mut i, "--target-cert")?));
            }
            "--target-addr" => target_addr = Some(next_flag_value(args, &mut i, "--target-addr")?),
            "--in" => in_path = Some(next_flag_value(args, &mut i, "--in")?),
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 1;
    }
    Ok(CarriageCommand::RawSendProbe {
        sender_id: sender_id.ok_or("missing --sender-id")?,
        cert: cert.ok_or("missing --cert")?,
        key: key.ok_or("missing --key")?,
        target_id: target_id.ok_or("missing --target-id")?,
        target_cert: target_cert.ok_or("missing --target-cert")?,
        target_addr: target_addr.ok_or("missing --target-addr")?,
        in_path,
    })
}

fn parse_args(args: &[String]) -> Result<Option<CarriageCommand>, String> {
    if help_requested(args) {
        return Ok(None);
    }
    let Some(cmd) = args.get(1).map(String::as_str) else {
        return Err("missing subcommand".into());
    };
    let parsed = match cmd {
        "run" => parse_run_args(args)?,
        "ctl" => {
            if args.len() != 4 {
                return Err("ctl expects <carriage-ctl-addr> <json-cmd>".into());
            }
            CarriageCommand::Ctl { addr: args[2].clone(), cmd: args[3].clone() }
        }
        "keygen" => {
            if args.len() != 2 {
                return Err("keygen takes no arguments".into());
            }
            CarriageCommand::Keygen
        }
        "sign-bundle" => {
            let (key, in_path) = parse_sign_args(args)?;
            CarriageCommand::SignBundle { key, in_path }
        }
        "sign-revocation" => {
            let (key, in_path) = parse_sign_args(args)?;
            CarriageCommand::SignRevocation { key, in_path }
        }
        "raw-send-probe" => parse_raw_probe_args(args)?,
        other => return Err(format!("unknown subcommand: {other}")),
    };
    Ok(Some(parsed))
}

/// Wire-level probe using real fed::tls mTLS + fed::proto framing.
/// Used to verify adversarial edge cases (raw unprotected payload, signed stale replay with
/// fresh transport ID, and untrusted mTLS peer rejection) directly against a running node.
fn raw_send_probe(
    sender_node_id: &str,
    cert_path: &Path,
    key_path: &Path,
    target_peer_id: &str,
    target_cert_path: &Path,
    target_addr: &str,
    item_json: &str,
) -> Result<Value, String> {
    let item: PublishItem =
        serde_json::from_str(item_json).map_err(|e| format!("parse PublishItem: {e}"))?;
    let provider = ring_provider();
    let identity =
        load_certified_key(cert_path, key_path, &provider).map_err(|e| format!("load key: {e}"))?;
    let target_certs =
        load_certs_pem(target_cert_path).map_err(|e| format!("load target cert: {e}"))?;
    let mut peer_certs = BTreeMap::new();
    peer_certs.insert(
        target_peer_id.to_string(),
        target_certs.into_iter().map(|c| c.as_ref().to_vec()).collect(),
    );
    let tls_state = Arc::new(std::sync::RwLock::new(TlsTrustState { identity, peer_certs }));
    let client_cfg = build_client_config(provider, tls_state, target_peer_id)
        .map_err(|e| format!("client cfg: {e}"))?;
    let sock_addr: SocketAddr =
        target_addr.parse().map_err(|e| format!("parse target addr: {e}"))?;
    let tcp = TcpStream::connect_timeout(&sock_addr, Duration::from_secs(3))
        .map_err(|e| format!("tcp connect: {e}"))?;
    let timeout = Duration::from_millis(IO_TIMEOUT_MS);
    let _ = tcp.set_read_timeout(Some(timeout));
    let _ = tcp.set_write_timeout(Some(timeout));

    let sni = ServerName::try_from("nearnet.peer".to_string()).map_err(|e| e.to_string())?;
    let conn = ClientConnection::new(client_cfg, sni).map_err(|e| e.to_string())?;
    let mut tls = StreamOwned::new(conn, tcp);
    while tls.conn.is_handshaking() {
        if let Err(e) = tls.conn.complete_io(&mut tls.sock) {
            return Ok(json!({
                "ok": false,
                "stage": "tls_handshake",
                "error": e.to_string()
            }));
        }
    }

    if let Err(e) = write_frame(
        &mut tls,
        &Frame::Hello { version: PROTOCOL_VERSION, node_id: sender_node_id.to_string() },
    ) {
        return Ok(json!({
            "ok": false,
            "stage": "hello_write",
            "error": e.to_string()
        }));
    }
    let hello_resp = match read_frame(&mut tls) {
        Ok(f) => f,
        Err(e) => {
            return Ok(json!({
                "ok": false,
                "stage": "hello_read",
                "error": format!("{e:?}")
            }));
        }
    };
    if !matches!(hello_resp, Frame::HelloAck { .. }) {
        return Ok(json!({
            "ok": false,
            "stage": "hello_ack",
            "frame": hello_resp
        }));
    }

    if let Err(e) = write_frame(&mut tls, &Frame::Publish(item)) {
        return Ok(json!({
            "ok": false,
            "stage": "publish_write",
            "error": e.to_string()
        }));
    }
    match read_frame(&mut tls) {
        Ok(resp) => Ok(json!({
            "ok": true,
            "stage": "publish_resp",
            "frame": resp
        })),
        Err(e) => Ok(json!({
            "ok": false,
            "stage": "publish_read",
            "error": format!("{e:?}")
        })),
    }
}

pub fn cli_main() {
    let args: Vec<String> = env::args().collect();
    let command = match parse_args(&args) {
        Ok(Some(command)) => command,
        Ok(None) => {
            println!("{USAGE}");
            return;
        }
        Err(msg) => {
            eprintln!("{msg}");
            usage_error(USAGE);
        }
    };
    match command {
        CarriageCommand::Run { dir, ctl_addr, ready_file } => {
            match CarriageNode::open(&dir).and_then(|n| n.run(&ctl_addr, ready_file)) {
                Ok(()) => {}
                Err(e) => print_json_error(&e.to_string()),
            }
        }
        CarriageCommand::Ctl { addr, cmd } => {
            if let Err(e) = line_rpc(&addr, &cmd) {
                print_json_error(&e.to_string());
            }
        }
        CarriageCommand::Keygen => match generate_keypair_hex() {
            Ok((pkcs8_hex, public_key_hex)) => {
                print_json_pretty(&json!({
                    "pkcs8_hex": pkcs8_hex,
                    "public_key_hex": public_key_hex
                }));
            }
            Err(e) => print_json_error(&e.to_string()),
        },
        CarriageCommand::SignBundle { key, in_path } => {
            let res: Result<Value, String> = (|| {
                let raw = read_input(in_path)?;
                let payload: BundlePayload =
                    serde_json::from_str(&raw).map_err(|e| format!("parse BundlePayload: {e}"))?;
                let signed = Vault::sign_bundle(payload, &key)?;
                serde_json::to_value(signed).map_err(|e| e.to_string())
            })();
            match res {
                Ok(v) => print_json_pretty(&v),
                Err(e) => print_json_error(&e),
            }
        }
        CarriageCommand::SignRevocation { key, in_path } => {
            let res: Result<Value, String> = (|| {
                let raw = read_input(in_path)?;
                let payload: RevocationPayload = serde_json::from_str(&raw)
                    .map_err(|e| format!("parse RevocationPayload: {e}"))?;
                let signed = Vault::sign_revocation(payload, &key)?;
                serde_json::to_value(signed).map_err(|e| e.to_string())
            })();
            match res {
                Ok(v) => print_json_pretty(&v),
                Err(e) => print_json_error(&e),
            }
        }
        CarriageCommand::RawSendProbe {
            sender_id,
            cert,
            key,
            target_id,
            target_cert,
            target_addr,
            in_path,
        } => {
            let res: Result<Value, String> = (|| {
                let item_json = read_input(in_path)?;
                raw_send_probe(
                    &sender_id,
                    &cert,
                    &key,
                    &target_id,
                    &target_cert,
                    &target_addr,
                    &item_json,
                )
            })();
            match res {
                Ok(v) => print_json_pretty(&v),
                Err(e) => print_json_error(&e),
            }
        }
    }
}

#[cfg(test)]
mod tests;
