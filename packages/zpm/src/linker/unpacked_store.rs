//! Folders of the global folder that hold packages unpacked once per
//! machine, for the linkers to clone, hardlink or symlink into the
//! projects rather than extracting the archives at every install.
//!
//! Entries are immutable. They're built in a temporary folder and renamed
//! in place, so an entry that exists is complete, and concurrent installs
//! can race safely.

use std::sync::atomic::{AtomicU64, Ordering};

use zpm_utils::{Hash64, IoResultExt, Path};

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

    let tmp_path
        = store_root.with_join_str(tmp_name(name));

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

/// Extracts an archive that isn't one of npm: its files are at its root.
pub fn unpack_zip(archive: &[u8], entry_path: &Path) -> Result<(), Error> {
    for entry in zpm_formats::zip::entries_from_zip(archive)? {
        let name
            = entry.name.as_str();

        if name.ends_with('/') || name.split('/').any(|segment| segment == "..") {
            continue;
        }

        let target
            = entry_path.with_join_str(name);

        target.fs_create_parent()?;
        target.fs_write(&entry.data)?;

        let mode
            = if entry.mode & 0o111 != 0 { 0o755 } else { 0o644 };

        target.fs_set_mode(mode)?;
    }

    Ok(())
}

/// The name of the folder an entry is built in.
///
/// The nonce keeps parallel extractions of the same package (the tree may
/// materialize one locator at several locations) from clobbering each
/// other's folder. The name of the entry only goes in as a hash: entries
/// can be about as long as file names are allowed to be, and the temporary
/// folder must not be what makes them too long.
fn tmp_name(name: &str) -> String {
    static STORE_TMP_NONCE: AtomicU64 = AtomicU64::new(0);

    format!(
        ".tmp-{}-{}-{}",
        std::process::id(),
        STORE_TMP_NONCE.fetch_add(1, Ordering::Relaxed),
        Hash64::from_data(name.as_bytes()).short(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_should_build_entries_whose_name_is_as_long_as_the_filesystem_allows() {
        let store_root
            = Path::temp_dir().unwrap();

        // 255 bytes is the limit of the common filesystems
        let name
            = "a".repeat(255);

        let entry_path = ensure_entry(&store_root, &name, |tmp_path| {
            tmp_path.with_join_str("file").fs_write("content")?;
            Ok(())
        }).unwrap();

        assert_eq!(entry_path, store_root.with_join_str(&name));
        assert_eq!(entry_path.with_join_str("file").fs_read_text().unwrap(), "content");

        // Nothing is left behind
        assert_eq!(store_root.fs_read_dir().unwrap().count(), 1);
    }

    #[test]
    fn it_should_keep_temporary_names_short_and_distinct() {
        let name
            = "a".repeat(255);

        let first = tmp_name(&name);
        let second = tmp_name(&name);

        assert_ne!(first, second);
        assert!(first.len() < 80, "{first}");
    }
}
