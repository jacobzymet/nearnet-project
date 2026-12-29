//! Deterministic virtual two-peer federation replay with virtual time and wire logs.
//!
//! Every transfer uses `nearnet::arrival_us` over explicit contact state and persisted
//! temporary stores. Nothing reads the wall clock or opens real network sockets.

mod link;
mod model;
mod peer;
mod run;

pub(crate) use model::VirtualFederationReport;
pub(crate) use run::run_virtual_federation;

#[cfg(test)]
pub(crate) use peer::VirtualPeer;
