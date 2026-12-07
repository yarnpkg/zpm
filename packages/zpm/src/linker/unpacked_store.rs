//! Folders of the global folder that hold packages unpacked once per
//! machine, for the linkers to clone, hardlink or symlink into the
//! projects rather than extracting the archives at every install.
//!
//! Entries are immutable. They're built in a temporary folder and renamed
//! in place, so an entry that exists is complete, and concurrent installs
//! can race safely.

use std::sync::atomic::{AtomicU64, Ordering};

use zpm_utils::{IoResultExt, Path};

use crate::error::Error;

/// Returns the path of the entry of a store with the given name, building
/// it first with `populate` (which receives the folder to fill) if it's
/// not there yet.
pub fn ensure_entry(store_root: &Path, name: &str, populate: impl FnOnce(&Path) -> Result<(), Error>) -> Result<Path, Error> {
    let entry_path
        = store_root.with_join_str(name);

    if entry_path.fs_exists() {
        return Ok(entry_path);
    }

    // The nonce keeps parallel extractions of the same package (the
    // tree may materialize one locator at several locations) from
    // clobbering each other's temp folder.
    static STORE_TMP_NONCE: AtomicU64 = AtomicU64::new(0);

    let tmp_path = store_root.with_join_str(format!(
        ".tmp-{}-{}-{}",
        std::process::id(),
        STORE_TMP_NONCE.fetch_add(1, Ordering::Relaxed),
        name,
    ));

    // A crashed run can leave this exact path behind (pids and the
    // nonce both reset, typically in containers); extracting over its
    // leftovers would graft stale files into an immutable store entry.
    // (Checked first, as this runs for every package and the path is
    // normally missing)
    if tmp_path.fs_exists() {
        let _ = tmp_path.fs_rm();
    }

    tmp_path.fs_create_dir_all()?;

    if let Err(error) = populate(&tmp_path) {
        let _ = tmp_path.fs_rm().ok_missing();
        return Err(error);
    }

    if let Err(error) = tmp_path.fs_rename(&entry_path) {
        let _ = tmp_path.fs_rm().ok_missing();

        // Another process finished the same entry first; use theirs.
        if !entry_path.fs_exists() {
            return Err(error.into());
        }
    }

    Ok(entry_path)
}
