//! Signed archive vault: bundles, revocations, ACLs, cache semantics, and persistence.
//!
//! `model` defines wire and stored records, `ingest` verifies signed grants and revocations,
//! `policy` normalizes origins and paths and evaluates ACL and Cache-Control rules, `query`
//! serves reads, search, and 304 revalidation, and `store` persists state atomically.

pub(crate) mod actions;
mod cli;
pub(crate) mod crypto;
pub(crate) mod ingest;
pub(crate) mod model;
pub(crate) mod policy;
pub(crate) mod query;
mod storage;
pub(crate) mod store;

pub mod error;
pub use error::{VaultError, VaultErrorKind};

pub use cli::cli_main;

#[cfg(test)]
mod tests;
