//! What Yarn knows of the formats and the rules of Cargo: its manifests,
//! and the index of its registry.
//!
//! What the commands and the installs do with the crates goes through the
//! same abstractions as for the other packages, and is thus with them:
//! `ecosystems::cargo` for the solver, and `resolvers::cargo` and
//! `fetchers::cargo` for the registry.

pub mod index;
pub mod manifest;
pub mod rust_version;
