//! Orbital geometry, contact planning, CGR simulation, and verification.
//!
//! `kepler` propagates Keplerian elements, `contacts` builds contact windows and
//! outages, `sim` runs seeded discrete-event policies over the contact graph, and
//! `verify` checks analytic and brute-force routing invariants.

mod cli;
pub(crate) mod contacts;
pub(crate) mod fixtures;
pub(crate) mod kepler;
pub(crate) mod sampling;
pub(crate) mod schema;
pub(crate) mod sim;
pub(crate) mod verify;

pub use cli::cli_main;
