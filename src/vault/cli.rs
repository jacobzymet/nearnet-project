//! Command-line interface for the standalone vault archive.

use crate::cli::{
    flag_value, help_at, print_json_error, print_json_pretty, read_input, usage_error,
};
use crate::util::now_unix_s;
use crate::vault::actions::{ActionCreateRequest, ActionTransitionRequest};
use crate::vault::crypto::generate_keypair_hex;
use crate::vault::error::VaultError;
use crate::vault::model::*;
use crate::vault::query::RevalidateRequest;
use crate::vault::store::Vault;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: vault <command> [options]\n\
commands:\n\
  keygen\n\
  init\n\
  add-publisher --id <id> --pubkey <hex> --origins <a,b>\n\
  acl-set --origin <origin> [--path-prefix <path>] [--audience <aud>] [--reach <bool>] [--store <bool>] [--serve <bool>] [--forward <bool>]\n\
  acl-check --op <reach|store|serve|forward> --origin <origin> [--path <path>] [--audience <aud>]\n\
  sign-bundle --key <pkcs8-hex> [--in <path|->]\n\
  ingest [--in <path|->] [--now <unix-s>] [--uncertainty <s>]\n\
  sign-revocation --key <pkcs8-hex> [--in <path|->]\n\
  revoke [--in <path|->]\n\
  query --origin <origin> --path <path> [--audience <aud> (default mars-region)] [--now <unix-s>] [--uncertainty <s>] [--headers-json <json>]\n\
  revalidate --origin <origin> --path <path> --code <u16> [--etag <tag>] [--expires-at <unix-s>] [--body <text>] [--cache-control <cc>] [--vary <headers>] [--now <unix-s>]\n\
  search [--q <text>] [--audience <aud> (default mars-region)] [--now <unix-s>] [--uncertainty <s>]\n\
  action-create --id <id> --origin <origin> [--path <path>] [--payload <json>] [--expected-rev <n>] [--note <text>] [--now <unix-s>]\n\
  action-transition --id <id> --to <queued|in_flight|uncertain|confirmed|conflict|rejected> [--now <unix-s>] [--note <text>] [--commit-seq <n>] [--committed-rev <n>] [--deduplicated <bool>] [--conflict-reason <text>]\n\
  action-list\n\
  status\n\
all commands accept --state <dir> (default .vault)";

#[derive(Debug)]
enum CliError {
    Usage(String),
    Operation(String),
}

impl From<String> for CliError {
    fn from(error: String) -> Self {
        Self::Operation(error)
    }
}

impl From<VaultError> for CliError {
    fn from(error: VaultError) -> Self {
        Self::Operation(error.to_string())
    }
}

fn opt_flag(args: &[String], name: &str) -> Result<Option<String>, CliError> {
    flag_value(args, name).map_err(CliError::Usage)
}

fn req_flag(args: &[String], name: &str) -> Result<String, CliError> {
    opt_flag(args, name)?.ok_or_else(|| CliError::Usage(format!("missing {name}")))
}

fn str_flag(args: &[String], name: &str, default: &str) -> Result<String, CliError> {
    Ok(opt_flag(args, name)?.unwrap_or_else(|| default.to_string()))
}

fn u64_flag(args: &[String], name: &str, default: u64) -> Result<u64, CliError> {
    Ok(optional_u64_flag(args, name)?.unwrap_or(default))
}

fn bool_flag(args: &[String], name: &str, default: bool) -> Result<bool, CliError> {
    match opt_flag(args, name)? {
        None => Ok(default),
        Some(value) => match value.to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => Ok(true),
            "0" | "false" | "no" => Ok(false),
            _ => Err(CliError::Usage(format!("invalid {name}"))),
        },
    }
}

fn optional_u64_flag(args: &[String], name: &str) -> Result<Option<u64>, CliError> {
    opt_flag(args, name)?
        .map(|value| value.parse().map_err(|_| CliError::Usage(format!("invalid {name}"))))
        .transpose()
}

fn parse_op(s: &str) -> Result<AclOp, CliError> {
    match s {
        "reach" => Ok(AclOp::Reach),
        "store" => Ok(AclOp::Store),
        "serve" => Ok(AclOp::Serve),
        "forward" => Ok(AclOp::Forward),
        _ => Err(CliError::Usage(format!("unknown acl op: {s}"))),
    }
}

fn parse_action_status(s: &str) -> Result<ActionStatus, CliError> {
    match s {
        "queued" => Ok(ActionStatus::Queued),
        "in_flight" => Ok(ActionStatus::InFlight),
        "uncertain" => Ok(ActionStatus::Uncertain),
        "confirmed" => Ok(ActionStatus::Confirmed),
        "conflict" => Ok(ActionStatus::Conflict),
        "rejected" => Ok(ActionStatus::Rejected),
        _ => Err(CliError::Usage(format!("unknown action status: {s}"))),
    }
}

fn acquire_writer_lock(state_dir: &Path) -> Result<std::fs::File, CliError> {
    std::fs::create_dir_all(state_dir).map_err(|e| e.to_string())?;
    let file = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(state_dir.join(".writer.lock"))
        .map_err(|e| e.to_string())?;
    file.lock().map_err(|e| e.to_string())?;
    Ok(file)
}

fn allowed_flags(cmd: &str) -> Option<&'static [&'static str]> {
    Some(match cmd {
        "keygen" | "init" | "action-list" | "status" => &[],
        "add-publisher" => &["--id", "--pubkey", "--origins"],
        "acl-set" => &[
            "--origin",
            "--path-prefix",
            "--audience",
            "--reach",
            "--store",
            "--serve",
            "--forward",
        ],
        "acl-check" => &["--op", "--origin", "--path", "--audience"],
        "sign-bundle" | "sign-revocation" => &["--key", "--in"],
        "ingest" => &["--in", "--now", "--uncertainty"],
        "revoke" => &["--in"],
        "query" => {
            &["--origin", "--path", "--audience", "--now", "--uncertainty", "--headers-json"]
        }
        "revalidate" => &[
            "--origin",
            "--path",
            "--code",
            "--etag",
            "--expires-at",
            "--body",
            "--cache-control",
            "--vary",
            "--now",
        ],
        "search" => &["--q", "--audience", "--now", "--uncertainty"],
        "action-create" => {
            &["--id", "--origin", "--path", "--payload", "--expected-rev", "--note", "--now"]
        }
        "action-transition" => &[
            "--id",
            "--to",
            "--now",
            "--note",
            "--commit-seq",
            "--committed-rev",
            "--deduplicated",
            "--conflict-reason",
        ],
        _ => return None,
    })
}

fn is_known_flag_name(name: &str, command_flags: &[&str]) -> bool {
    name == "--state" || command_flags.contains(&name)
}

fn looks_like_known_flag(token: &str, command_flags: &[&str]) -> bool {
    let name = token.split_once('=').map_or(token, |(name, _)| name);
    is_known_flag_name(name, command_flags)
}

/// Reject unknown, misplaced, duplicated, or missing-value flags before a command runs.
/// Supports unambiguous literal `--flag=value` syntax for free-text values that look like flags.
fn validate_command_args(cmd: &str, args: &[String]) -> Result<(), CliError> {
    let Some(command_flags) = allowed_flags(cmd) else {
        return Err(CliError::Usage(format!("unknown subcommand: {cmd}")));
    };
    let mut seen: Vec<&str> = Vec::new();
    let mut i = 2;
    while i < args.len() {
        let token = args[i].as_str();
        if let Some((flag_name, _literal_value)) = token.split_once('=') {
            if !is_known_flag_name(flag_name, command_flags) {
                return Err(CliError::Usage(format!("unknown argument: {token}")));
            }
            if seen.contains(&flag_name) {
                return Err(CliError::Usage(format!("duplicate argument: {flag_name}")));
            }
            seen.push(flag_name);
            i += 1;
            continue;
        }
        if !is_known_flag_name(token, command_flags) {
            return Err(CliError::Usage(format!("unknown argument: {token}")));
        }
        if seen.contains(&token) {
            return Err(CliError::Usage(format!("duplicate argument: {token}")));
        }
        seen.push(token);
        let Some(value) = args.get(i + 1) else {
            return Err(CliError::Usage(format!("missing value for {token}")));
        };
        if looks_like_known_flag(value, command_flags) {
            return Err(CliError::Usage(format!("missing value for {token}")));
        }
        i += 2;
    }
    Ok(())
}

fn run(args: &[String]) -> Result<Value, CliError> {
    let Some(cmd) = args.get(1).map(String::as_str) else {
        return Err(CliError::Usage("missing subcommand".into()));
    };
    validate_command_args(cmd, args)?;
    let state_dir = PathBuf::from(str_flag(args, "--state", ".vault")?);

    // Serialize CLI read-modify-write cycles across concurrent processes sharing one state dir.
    let _writer = if matches!(
        cmd,
        "init"
            | "add-publisher"
            | "acl-set"
            | "ingest"
            | "revoke"
            | "revalidate"
            | "action-create"
            | "action-transition"
    ) {
        Some(acquire_writer_lock(&state_dir)?)
    } else {
        None
    };

    match cmd {
        "keygen" => run_keygen(),
        "init" => run_init(&state_dir),
        "add-publisher" | "acl-set" | "acl-check" => run_policy_cmd(cmd, args, &state_dir),
        "sign-bundle" | "ingest" | "sign-revocation" | "revoke" => {
            run_signing_cmd(cmd, args, &state_dir)
        }
        "query" | "revalidate" | "search" => run_read_cmd(cmd, args, &state_dir),
        "action-create" | "action-transition" | "action-list" => {
            run_action_cmd(cmd, args, &state_dir)
        }
        "status" => {
            let v = Vault::snapshot(&state_dir)?;
            serde_json::to_value(&v.state).map_err(|e| format!("to_value: {e}").into())
        }
        other => Err(CliError::Usage(format!("unknown subcommand: {other}"))),
    }
}

fn run_keygen() -> Result<Value, CliError> {
    let (pkcs8_hex, public_key_hex) = generate_keypair_hex()?;
    Ok(json!({
        "pkcs8_hex": pkcs8_hex,
        "public_key_hex": public_key_hex
    }))
}

fn run_init(state_dir: &Path) -> Result<Value, CliError> {
    Vault::open(state_dir)?;
    Ok(json!({ "ok": true, "state_dir": state_dir }))
}

fn run_policy_cmd(cmd: &str, args: &[String], state_dir: &Path) -> Result<Value, CliError> {
    match cmd {
        "add-publisher" => {
            let mut v = Vault::open(state_dir)?;
            let id = req_flag(args, "--id")?;
            let pubkey = req_flag(args, "--pubkey")?;
            let origins = req_flag(args, "--origins")?
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            v.add_publisher(id.clone(), pubkey, origins)?;
            Ok(json!({ "ok": true, "publisher_id": id }))
        }
        "acl-set" => {
            let mut v = Vault::open(state_dir)?;
            let rule = AclRule {
                origin: req_flag(args, "--origin")?,
                path_prefix: str_flag(args, "--path-prefix", "/")?,
                audience: str_flag(args, "--audience", "*")?,
                reach: bool_flag(args, "--reach", false)?,
                store: bool_flag(args, "--store", false)?,
                serve: bool_flag(args, "--serve", false)?,
                forward: bool_flag(args, "--forward", false)?,
            };
            v.set_acl(rule)?;
            let stored = v.state.acls.last().cloned();
            Ok(json!({ "ok": true, "rule": stored }))
        }
        "acl-check" => {
            let v = Vault::snapshot(state_dir)?;
            let op = parse_op(&req_flag(args, "--op")?)?;
            let origin = req_flag(args, "--origin")?;
            let path = str_flag(args, "--path", "/")?;
            let audience = str_flag(args, "--audience", "*")?;
            let allowed = v.check_acl(op, &origin, &path, &audience);
            Ok(json!({
                "op": op,
                "origin": origin,
                "path": path,
                "audience": audience,
                "allowed": allowed
            }))
        }
        _ => unreachable!("policy dispatcher only receives policy commands"),
    }
}

fn run_signing_cmd(cmd: &str, args: &[String], state_dir: &Path) -> Result<Value, CliError> {
    match cmd {
        "sign-bundle" => {
            let key = req_flag(args, "--key")?;
            let raw = read_input(opt_flag(args, "--in")?)?;
            let payload: BundlePayload =
                serde_json::from_str(&raw).map_err(|e| format!("parse BundlePayload: {e}"))?;
            let signed = Vault::sign_bundle(payload, &key)?;
            serde_json::to_value(signed).map_err(|e| format!("to_value: {e}").into())
        }
        "ingest" => {
            let mut v = Vault::open(state_dir)?;
            let raw = read_input(opt_flag(args, "--in")?)?;
            let signed: SignedBundle =
                serde_json::from_str(&raw).map_err(|e| format!("parse SignedBundle: {e}"))?;
            let now = u64_flag(args, "--now", now_unix_s())?;
            let uncertainty = u64_flag(args, "--uncertainty", 0)?;
            let rep = v.ingest_bundle(signed, now, uncertainty)?;
            serde_json::to_value(rep).map_err(|e| format!("to_value: {e}").into())
        }
        "sign-revocation" => {
            let key = req_flag(args, "--key")?;
            let raw = read_input(opt_flag(args, "--in")?)?;
            let payload: RevocationPayload =
                serde_json::from_str(&raw).map_err(|e| format!("parse RevocationPayload: {e}"))?;
            let signed = Vault::sign_revocation(payload, &key)?;
            serde_json::to_value(signed).map_err(|e| format!("to_value: {e}").into())
        }
        "revoke" => {
            let mut v = Vault::open(state_dir)?;
            let raw = read_input(opt_flag(args, "--in")?)?;
            let signed: SignedRevocation =
                serde_json::from_str(&raw).map_err(|e| format!("parse SignedRevocation: {e}"))?;
            let applied = v.apply_revocation(signed)?;
            Ok(json!({ "ok": true, "revocation": applied }))
        }
        _ => unreachable!("signing dispatcher only receives signing commands"),
    }
}

fn run_read_cmd(cmd: &str, args: &[String], state_dir: &Path) -> Result<Value, CliError> {
    match cmd {
        "query" => run_query(args, state_dir),
        "revalidate" => run_revalidate(args, state_dir),
        "search" => {
            let v = Vault::snapshot(state_dir)?;
            let q = str_flag(args, "--q", "")?;
            let audience = str_flag(args, "--audience", "mars-region")?;
            let now = u64_flag(args, "--now", now_unix_s())?;
            let uncertainty = u64_flag(args, "--uncertainty", 0)?;
            let hits = v.search(&q, &audience, now, uncertainty);
            Ok(json!({ "query": q, "hits": hits }))
        }
        _ => unreachable!("read dispatcher only receives query commands"),
    }
}

fn run_query(args: &[String], state_dir: &Path) -> Result<Value, CliError> {
    let v = Vault::snapshot(state_dir)?;
    let origin = req_flag(args, "--origin")?;
    let path = req_flag(args, "--path")?;
    let audience = str_flag(args, "--audience", "mars-region")?;
    let now = u64_flag(args, "--now", now_unix_s())?;
    let uncertainty = u64_flag(args, "--uncertainty", 0)?;
    let headers: BTreeMap<String, String> = match opt_flag(args, "--headers-json")? {
        Some(h) => serde_json::from_str(&h).map_err(|e| format!("headers json: {e}"))?,
        None => BTreeMap::new(),
    };
    let res = v.query(&origin, &path, &audience, now, uncertainty, &headers);
    serde_json::to_value(res).map_err(|e| format!("to_value: {e}").into())
}

fn run_revalidate(args: &[String], state_dir: &Path) -> Result<Value, CliError> {
    let mut v = Vault::open(state_dir)?;
    let origin = req_flag(args, "--origin")?;
    let path = req_flag(args, "--path")?;
    let status_code = req_flag(args, "--code")?
        .parse::<u16>()
        .map_err(|_| CliError::Usage("invalid --code".into()))?;
    let etag = opt_flag(args, "--etag")?;
    let now = u64_flag(args, "--now", now_unix_s())?;
    let expires_at = u64_flag(args, "--expires-at", u64::MAX)?;
    let body = opt_flag(args, "--body")?;
    let cache_control = str_flag(args, "--cache-control", "")?;
    let vary = str_flag(args, "--vary", "")?;
    let updated = v.revalidate(RevalidateRequest {
        origin: &origin,
        path: &path,
        status_code,
        new_etag: etag,
        new_expires_at: expires_at,
        new_body_utf8: body,
        cache_control: &cache_control,
        vary: &vary,
        now,
    })?;
    Ok(json!({ "ok": true, "item": updated }))
}

fn run_action_cmd(cmd: &str, args: &[String], state_dir: &Path) -> Result<Value, CliError> {
    match cmd {
        "action-create" => {
            let mut v = Vault::open(state_dir)?;
            let action_id = req_flag(args, "--id")?;
            let origin = req_flag(args, "--origin")?;
            let path = str_flag(args, "--path", "/api/actions")?;
            let payload_str = str_flag(args, "--payload", "{}")?;
            let payload: Value =
                serde_json::from_str(&payload_str).map_err(|e| format!("payload json: {e}"))?;
            let expected_revision = optional_u64_flag(args, "--expected-rev")?;
            let now = u64_flag(args, "--now", now_unix_s())?;
            let rec = v.action_create(ActionCreateRequest {
                action_id,
                origin,
                path,
                payload,
                expected_revision,
                now,
                note: opt_flag(args, "--note")?,
            })?;
            serde_json::to_value(rec).map_err(|e| format!("to_value: {e}").into())
        }
        "action-transition" => {
            let mut v = Vault::open(state_dir)?;
            let action_id = req_flag(args, "--id")?;
            let next = parse_action_status(&req_flag(args, "--to")?)?;
            let now = u64_flag(args, "--now", now_unix_s())?;
            let note = str_flag(args, "--note", "")?;
            let commit_seq = optional_u64_flag(args, "--commit-seq")?;
            let committed_rev = optional_u64_flag(args, "--committed-rev")?;
            let deduplicated = bool_flag(args, "--deduplicated", false)?;
            let conflict_reason = opt_flag(args, "--conflict-reason")?;
            let rec = v.action_transition(
                &action_id,
                ActionTransitionRequest {
                    next,
                    now,
                    note,
                    commit_seq,
                    committed_revision: committed_rev,
                    deduplicated,
                    conflict_reason,
                },
            )?;
            serde_json::to_value(rec).map_err(|e| format!("to_value: {e}").into())
        }
        "action-list" => {
            let v = Vault::snapshot(state_dir)?;
            let list: Vec<&ActionRecord> = v.state.actions.values().collect();
            Ok(json!({ "actions": list }))
        }
        _ => unreachable!("action dispatcher only receives action commands"),
    }
}

pub fn cli_main() {
    let args: Vec<String> = env::args().collect();
    if help_at(&args, &[1, 2]) {
        println!("{USAGE}");
        return;
    }
    match run(&args) {
        Ok(val) => print_json_pretty(&val),
        Err(CliError::Usage(msg)) => {
            eprintln!("{msg}");
            usage_error(USAGE);
        }
        Err(CliError::Operation(err)) => print_json_error(&err),
    }
}

#[cfg(test)]
mod tests;
