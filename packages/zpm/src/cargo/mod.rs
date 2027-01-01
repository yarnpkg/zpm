//! What Yarn knows of the formats and the rules of Cargo: its manifests,
//! its lockfile, its configuration, the index of its registry, and how the
//! features of the crates change what they depend on.
//!
//! What the commands and the installs do with the crates goes through the
//! same abstractions as for the other packages, and is thus with them:
//! `ecosystems::cargo` for the solver, `resolvers::cargo` and
//! `fetchers::cargo` for the registry, `fetchers::cargo_git` for the crates of
//! the git repositories, `linker::cargo` for the installs, and
//! `manifests::cargo_toml` for the edits of the manifests.

pub mod config;
pub mod git;
pub mod index;
pub mod lock;
pub mod manifest;
pub mod requirement;
pub mod rust_version;
pub mod summary;
pub mod workspace;
