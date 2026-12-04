//! Imports of the lockfiles written by other package managers (Yarn Classic,
//! npm, pnpm).
//!
//! Those lockfiles can't be reused as-is, but they tell us which version each
//! package was locked to. The imports return them as pins (descriptors along
//! with the locator of the version they were locked to) and preferred
//! versions, so that the first install keeps the versions the project was
//! locked to instead of resolving everything to the latest versions
//! available.
//!
//! The registry each package is fetched from depends on the configuration of
//! the project: the imports take a function returning it (`registry_for`),
//! and return its errors as-is. A lockfile that can't be read isn't an error
//! (`ForeignLockfileImport::Unreadable`): the install then resolves the
//! dependencies again.

mod classic;
mod error;
mod foreign;
mod importer;
mod npm;
mod pnpm;

pub use crate::{
    classic::{import_classic_lockfile, is_classic_lockfile},
    error::Error,
    foreign::{find_foreign_lockfile, import_foreign_lockfile, ForeignLockfile, ForeignLockfileFormat, ForeignLockfileImport},
    importer::{ImportContext, LockfileImport},
};
