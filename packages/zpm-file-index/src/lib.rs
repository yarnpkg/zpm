//! Ways to store the files of the packages so that they can be written
//! into a project (unplugged) quickly; see the `file-index-bench` binary
//! for their comparison.

pub mod io;
pub mod pack;
pub mod tree;
pub mod zip;

#[cfg(feature = "bench")]
pub mod sqlite;
