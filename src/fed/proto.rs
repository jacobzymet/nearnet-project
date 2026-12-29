//! Federation frame codecs, wire validation, route pattern matching, and protocol constants.

use std::collections::HashSet;
use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

use super::{
    MAX_FRAME_BYTES, MAX_HOPS, MAX_ID_LEN, MAX_NODE_ID_LEN, MAX_PAYLOAD_BYTES, MAX_REASON_LEN,
    MAX_ROUTE_LEN, PROTOCOL_VERSION, PUBLIC_EXPORT_CLASS,
};

pub fn now_unix_s() -> u64 {
    crate::util::now_unix_s()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Frame {
    Hello { version: u32, node_id: String },
    HelloAck { version: u32, node_id: String },
    Publish(PublishItem),
    Withdraw(WithdrawItem),
    Ack { id: String, kind: EnvelopeKind },
    Nack { id: String, code: String, detail: String },
    Error { code: String, detail: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvelopeKind {
    Publish,
    Withdraw,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishItem {
    pub version: u32,
    pub id: String,
    pub route: String,
    pub origin: String,
    pub seq: u64,
    pub classification: String,
    pub export_grant: bool,
    pub created_at: u64,
    pub expires_at: u64,
    pub hop_limit: u8,
    pub path: Vec<String>,
    pub payload: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WithdrawItem {
    pub version: u32,
    pub id: String,
    pub route: String,
    pub origin: String,
    pub seq: u64,
    pub created_at: u64,
    pub expires_at: u64,
    pub hop_limit: u8,
    pub path: Vec<String>,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Envelope {
    Publish(PublishItem),
    Withdraw(WithdrawItem),
}

impl Envelope {
    pub fn id(&self) -> &str {
        match self {
            Envelope::Publish(p) => &p.id,
            Envelope::Withdraw(w) => &w.id,
        }
    }

    pub fn expires_at(&self) -> u64 {
        match self {
            Envelope::Publish(p) => p.expires_at,
            Envelope::Withdraw(w) => w.expires_at,
        }
    }

    pub fn is_withdraw(&self) -> bool {
        matches!(self, Envelope::Withdraw(_))
    }

    pub fn to_frame(&self) -> Frame {
        match self {
            Envelope::Publish(p) => Frame::Publish(p.clone()),
            Envelope::Withdraw(w) => Frame::Withdraw(w.clone()),
        }
    }

    pub fn encoded_body_len(&self) -> io::Result<usize> {
        serde_json::to_vec(&self.to_frame()).map(|v| v.len()).map_err(io::Error::other)
    }

    pub fn fits_frame_limit(&self) -> bool {
        self.encoded_body_len().is_ok_and(|len| len > 0 && len <= MAX_FRAME_BYTES)
    }

    /// Wire byte length including the 4-byte big-endian length prefix (used for queue budgets).
    pub fn encoded_len(&self) -> usize {
        self.encoded_body_len().map(|len| len + 4).unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    pub code: &'static str,
    pub detail: String,
}

impl ValidationError {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self { code, detail: detail.into() }
    }
}

pub fn valid_node_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_NODE_ID_LEN
        && !s.starts_with('.')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub fn valid_item_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_ID_LEN
        && !s.contains("..")
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
}

pub fn valid_route(s: &str) -> bool {
    if s.is_empty()
        || s.len() > MAX_ROUTE_LEN
        || s.starts_with('/')
        || s.ends_with('/')
        || s.contains("//")
        || s.contains("..")
    {
        return false;
    }
    s.bytes().all(|b| {
        b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-' | b'/')
    })
}

/// Match a concrete route against an ACL pattern.
/// Supported patterns:
/// - "*" matches any valid route
/// - "<prefix>/*" matches "<prefix>/<anything>" (segment-boundary safe)
/// - exact match "<route>"
pub fn route_matches_pattern(route: &str, pattern: &str) -> bool {
    if !valid_route(route) {
        return false;
    }
    if pattern == "*" {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix("/*") {
        if prefix.is_empty() {
            return false;
        }
        return route
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/') && rest.len() > 1);
    }
    route == pattern
}

pub fn route_allowed(route: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|p| route_matches_pattern(route, p))
}

fn validate_path(
    origin: &str,
    path: &[String],
    auth_peer_id: &str,
    self_node_id: &str,
) -> Result<(), ValidationError> {
    if path.is_empty() {
        return Err(ValidationError::new("invalid_envelope", "path must be non-empty"));
    }
    if path.len() > MAX_HOPS as usize {
        return Err(ValidationError::new("invalid_envelope", "path exceeds max hops"));
    }
    let mut seen = HashSet::with_capacity(path.len());
    for hop in path {
        if !valid_node_id(hop) {
            return Err(ValidationError::new("invalid_envelope", "invalid node_id in path"));
        }
        if hop == self_node_id {
            return Err(ValidationError::new(
                "loop_detected",
                "local node_id already present in path",
            ));
        }
        if !seen.insert(hop.as_str()) {
            return Err(ValidationError::new("loop_detected", "duplicate node_id in path"));
        }
    }
    if path.first().map(String::as_str) != Some(origin) {
        return Err(ValidationError::new("origin_mismatch", "path[0] must equal origin"));
    }
    if path.last().map(String::as_str) != Some(auth_peer_id) {
        return Err(ValidationError::new(
            "identity_mismatch",
            "path last hop must equal authenticated peer_id",
        ));
    }
    Ok(())
}

pub fn validate_inbound_publish(
    item: &PublishItem,
    auth_peer_id: &str,
    self_node_id: &str,
    now_s: u64,
    max_item_bytes: usize,
    max_ttl_s: u64,
) -> Result<(), ValidationError> {
    if item.version != PROTOCOL_VERSION {
        return Err(ValidationError::new(
            "unsupported_version",
            format!("expected version {PROTOCOL_VERSION}"),
        ));
    }
    if !valid_item_id(&item.id) {
        return Err(ValidationError::new("invalid_envelope", "invalid item id"));
    }
    if !valid_route(&item.route) {
        return Err(ValidationError::new("invalid_envelope", "invalid route"));
    }
    if !valid_node_id(&item.origin) {
        return Err(ValidationError::new("invalid_envelope", "invalid origin"));
    }
    if item.seq == 0 {
        return Err(ValidationError::new("invalid_envelope", "seq must be >= 1"));
    }
    if item.classification != PUBLIC_EXPORT_CLASS || !item.export_grant {
        return Err(ValidationError::new(
            "non_public_export",
            "only explicitly granted public_export items may be federated",
        ));
    }
    if item.hop_limit == 0 || item.hop_limit > MAX_HOPS {
        return Err(ValidationError::new("invalid_envelope", "hop_limit out of range"));
    }
    validate_path(&item.origin, &item.path, auth_peer_id, self_node_id)?;
    let cap = max_item_bytes.min(MAX_PAYLOAD_BYTES);
    if item.payload.len() > cap {
        return Err(ValidationError::new(
            "policy_rejected",
            format!("payload {} bytes exceeds policy cap {}", item.payload.len(), cap),
        ));
    }
    if item.expires_at <= now_s {
        return Err(ValidationError::new("expired", "item already expired"));
    }
    if item.expires_at.saturating_sub(now_s) > max_ttl_s {
        return Err(ValidationError::new(
            "policy_rejected",
            format!("remaining ttl exceeds local policy max_ttl_s={max_ttl_s}"),
        ));
    }
    Ok(())
}

pub fn validate_inbound_withdraw(
    item: &WithdrawItem,
    auth_peer_id: &str,
    self_node_id: &str,
    now_s: u64,
    max_ttl_s: u64,
) -> Result<(), ValidationError> {
    if item.version != PROTOCOL_VERSION {
        return Err(ValidationError::new(
            "unsupported_version",
            format!("expected version {PROTOCOL_VERSION}"),
        ));
    }
    if !valid_item_id(&item.id) {
        return Err(ValidationError::new("invalid_envelope", "invalid item id"));
    }
    if !valid_route(&item.route) {
        return Err(ValidationError::new("invalid_envelope", "invalid route"));
    }
    if !valid_node_id(&item.origin) {
        return Err(ValidationError::new("invalid_envelope", "invalid origin"));
    }
    if item.seq == 0 {
        return Err(ValidationError::new("invalid_envelope", "seq must be >= 1"));
    }
    if item.reason.len() > MAX_REASON_LEN {
        return Err(ValidationError::new("invalid_envelope", "reason exceeds max length"));
    }
    if item.hop_limit == 0 || item.hop_limit > MAX_HOPS {
        return Err(ValidationError::new("invalid_envelope", "hop_limit out of range"));
    }
    validate_path(&item.origin, &item.path, auth_peer_id, self_node_id)?;
    if item.expires_at <= now_s {
        return Err(ValidationError::new("expired", "withdrawal already expired"));
    }
    if item.expires_at.saturating_sub(now_s) > max_ttl_s {
        return Err(ValidationError::new(
            "policy_rejected",
            "withdrawal TTL exceeds local max_ttl_s",
        ));
    }
    Ok(())
}

#[derive(Debug)]
pub enum FrameError {
    Eof,
    Io(io::Error),
    TooLarge(usize),
    Empty,
    InvalidJson(String),
}

pub fn write_frame<W: Write>(w: &mut W, frame: &Frame) -> io::Result<()> {
    let body = serde_json::to_vec(frame).map_err(io::Error::other)?;
    if body.is_empty() || body.len() > MAX_FRAME_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "frame size out of bounds"));
    }
    let len = (body.len() as u32).to_be_bytes();
    w.write_all(&len)?;
    w.write_all(&body)?;
    w.flush()
}

pub fn read_frame<R: Read>(r: &mut R) -> Result<Frame, FrameError> {
    let mut len_buf = [0u8; 4];
    match r.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Err(FrameError::Eof),
        Err(e) => return Err(FrameError::Io(e)),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 {
        return Err(FrameError::Empty);
    }
    if len > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge(len));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            FrameError::InvalidJson("truncated frame body".into())
        } else {
            FrameError::Io(e)
        }
    })?;
    serde_json::from_slice(&body).map_err(|e| FrameError::InvalidJson(e.to_string()))
}

#[cfg(test)]
mod tests;
