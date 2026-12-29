//! Action intent creation and state-machine transitions with persisted receipts.

use crate::vault::error::{VaultError, VaultErrorKind};
use crate::vault::model::*;
use crate::vault::store::Vault;

/// The initial receipt keeps its original note across idempotent retries.
pub struct ActionCreateRequest {
    pub action_id: String,
    pub origin: String,
    pub path: String,
    pub payload: serde_json::Value,
    pub expected_revision: Option<u64>,
    pub now: u64,
    pub note: Option<String>,
}

/// Caller-supplied fields for one action state-machine transition.
pub struct ActionTransitionRequest {
    pub next: ActionStatus,
    pub now: u64,
    pub note: String,
    pub commit_seq: Option<u64>,
    pub committed_revision: Option<u64>,
    pub deduplicated: bool,
    pub conflict_reason: Option<String>,
}

impl Vault {
    pub fn action_create(
        &mut self,
        request: ActionCreateRequest,
    ) -> Result<ActionRecord, VaultError> {
        let ActionCreateRequest { action_id, origin, path, payload, expected_revision, now, note } =
            request;
        if action_id.trim().is_empty() || action_id.len() > 128 {
            return Err(VaultError::code(VaultErrorKind::Action, "invalid_action_id"));
        }
        if let Some(existing) = self.state.actions.get(&action_id) {
            if existing.origin != origin
                || existing.path != path
                || existing.payload != payload
                || existing.expected_revision != expected_revision
            {
                return Err(VaultError::coded(
                    VaultErrorKind::Action,
                    "idempotency_conflict",
                    "action ID already bound",
                ));
            }
            return Ok(existing.clone());
        }
        let rec = ActionRecord {
            action_id: action_id.clone(),
            origin,
            path,
            payload,
            expected_revision,
            status: ActionStatus::Queued,
            created_at: now,
            updated_at: now,
            attempts: 0,
            commit_seq: None,
            committed_revision: None,
            deduplicated: false,
            conflict_reason: None,
            history: vec![ActionTransition {
                from: None,
                to: ActionStatus::Queued,
                at: now,
                note: note.unwrap_or_else(|| "created locally".into()),
            }],
        };
        self.commit_action(rec)
    }

    pub fn action_transition(
        &mut self,
        action_id: &str,
        request: ActionTransitionRequest,
    ) -> Result<ActionRecord, VaultError> {
        let ActionTransitionRequest {
            next,
            now,
            note,
            commit_seq,
            committed_revision,
            deduplicated,
            conflict_reason,
        } = request;
        let mut rec = self.state.actions.get(action_id).cloned().ok_or_else(|| {
            VaultError::new(VaultErrorKind::Action, format!("unknown action_id: {action_id}"))
        })?;

        // Enforce valid state machine transitions
        let valid = match (rec.status, next) {
            (ActionStatus::Queued, ActionStatus::InFlight) => true,
            (ActionStatus::Queued, ActionStatus::Rejected) => true,
            (ActionStatus::InFlight, ActionStatus::Confirmed) => true,
            (ActionStatus::InFlight, ActionStatus::Uncertain) => true,
            (ActionStatus::InFlight, ActionStatus::Conflict) => true,
            (ActionStatus::InFlight, ActionStatus::Rejected) => true,
            (ActionStatus::Uncertain, ActionStatus::InFlight) => true,
            (ActionStatus::Uncertain, ActionStatus::Confirmed) => true,
            (ActionStatus::Uncertain, ActionStatus::Conflict) => true,
            (ActionStatus::Uncertain, ActionStatus::Rejected) => true,
            (ActionStatus::Confirmed, ActionStatus::Confirmed) => true, // idempotent confirmation
            _ => false,
        };
        if !valid {
            return Err(VaultError::new(
                VaultErrorKind::Action,
                format!("invalid_transition: {:?} -> {:?} for {}", rec.status, next, action_id),
            ));
        }

        if next == ActionStatus::Confirmed {
            if commit_seq.unwrap_or(0) == 0 || committed_revision.unwrap_or(0) == 0 {
                return Err(VaultError::coded(
                    VaultErrorKind::Action,
                    "missing_receipt",
                    "positive sequence and revision required",
                ));
            }
            if rec.status == ActionStatus::Confirmed {
                if rec.commit_seq != commit_seq || rec.committed_revision != committed_revision {
                    return Err(VaultError::coded(
                        VaultErrorKind::Action,
                        "receipt_conflict",
                        "confirmed receipt is immutable",
                    ));
                }
                return Ok(rec);
            }
        } else if commit_seq.is_some() || committed_revision.is_some() || deduplicated {
            return Err(VaultError::coded(
                VaultErrorKind::Action,
                "unexpected_receipt",
                "action is unconfirmed",
            ));
        }
        let prev = rec.status;
        if next == ActionStatus::InFlight {
            rec.attempts += 1;
        }
        rec.status = next;
        rec.updated_at = now;
        if commit_seq.is_some() {
            rec.commit_seq = commit_seq;
        }
        if committed_revision.is_some() {
            rec.committed_revision = committed_revision;
        }
        if deduplicated {
            rec.deduplicated = true;
        }
        if conflict_reason.is_some() {
            rec.conflict_reason = conflict_reason;
        }
        rec.history.push(ActionTransition { from: Some(prev), to: next, at: now, note });
        self.commit_action(rec)
    }
}
