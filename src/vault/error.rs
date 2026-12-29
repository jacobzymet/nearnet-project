//! Structured vault error type preserving the human-readable code/message strings.

use std::fmt;

/// Coarse error category for typed handling without string-prefix sniffing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultErrorKind {
    Storage,
    StorageConflict,
    Persist,
    Capacity,
    RecordTooLarge,
    InvalidSignature,
    UntrustedPublisher,
    UnauthorizedPublisherOrigin,
    ReplayRejected,
    RevokedOnIngest,
    ExpiredOnIngest,
    InvalidGrant,
    NoItemsStored,
    DuplicateItemPath,
    InvalidRevocation,
    Policy,
    Query,
    Revalidation,
    Action,
    Operation,
}

/// Vault operation error carrying its kind and exact display message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultError {
    kind: VaultErrorKind,
    message: String,
}

impl VaultError {
    pub fn new(kind: VaultErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }

    pub fn kind(&self) -> VaultErrorKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub(crate) fn storage(message: impl Into<String>) -> Self {
        Self::new(VaultErrorKind::Storage, format!("vault_storage: {}", message.into()))
    }

    pub(crate) fn storage_conflict() -> Self {
        Self::new(
            VaultErrorKind::StorageConflict,
            "vault_storage_conflict: vault changed since open; reopen and retry",
        )
    }

    pub(crate) fn capacity(name: &str, limit: usize) -> Self {
        Self::new(
            VaultErrorKind::Capacity,
            format!("vault_capacity: {name} limit of {limit} exceeded"),
        )
    }

    pub(crate) fn record_too_large(name: &str, limit: usize) -> Self {
        Self::new(
            VaultErrorKind::RecordTooLarge,
            format!("vault_capacity: {name} limit of {limit} exceeded"),
        )
    }

    /// Build a `<code>: <detail>` error message while keeping a typed kind.
    pub(crate) fn coded(kind: VaultErrorKind, code: &str, detail: impl fmt::Display) -> Self {
        Self::new(kind, format!("{code}: {detail}"))
    }

    /// Build an error whose message is exactly `code` with no detail suffix.
    pub(crate) fn code(kind: VaultErrorKind, code: &str) -> Self {
        Self::new(kind, code)
    }
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for VaultError {}

impl From<VaultError> for String {
    fn from(error: VaultError) -> Self {
        error.message
    }
}
