//! The files of each package, extracted in their own folder of the store;
//! that's what the `node-modules` linker's store uses (cloned with
//! `clonefile` on macOS) and, with a content-addressed layout, what pnpm
//! links from.

use std::{io, path::Path};

use crate::io::{DirCreator, write_file};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeImport {
    /// `std::fs::copy`: `copy_file_range` on Linux, `fclonefileat` (a
    /// copy-on-write clone, on APFS) on macOS.
    Copy,

    /// Hardlinks: no data is copied, but the files are shared with the
    /// store (writing into one writes into the other).
    Hardlink,

    /// `FICLONE` on Linux: the files share their blocks with the store
    /// until written to; only on Btrfs, XFS, and bcachefs.
    #[cfg(target_os = "linux")]
    Reflink,

    /// One `clonefile` call for the whole package folder, on APFS.
    #[cfg(target_os = "macos")]
    CloneFolder,
}

pub fn write_tree(target: &Path, files: &[(String, u32, &[u8])]) -> io::Result<()> {
    let mut dirs
        = DirCreator::new(target)?;

    for (path, mode, data) in files {
        let target_path
            = target.join(path);

        dirs.create_parent(&target_path)?;
        write_file(&target_path, *mode, data)?;
    }

    Ok(())
}

pub fn materialize_tree(source: &Path, target: &Path, import: TreeImport) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if import == TreeImport::CloneFolder {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }

        return crate::io::clonefile(source, target);
    }

    std::fs::create_dir_all(target)?;

    import_folder(source, target, import)
}

fn import_folder(source: &Path, target: &Path, import: TreeImport) -> io::Result<()> {
    for entry in std::fs::read_dir(source)? {
        let entry
            = entry?;

        let source_path
            = entry.path();
        let target_path
            = target.join(entry.file_name());

        if entry.file_type()?.is_dir() {
            std::fs::create_dir(&target_path)?;
            import_folder(&source_path, &target_path, import)?;
            continue;
        }

        match import {
            TreeImport::Copy => {
                std::fs::copy(&source_path, &target_path)?;
            },

            TreeImport::Hardlink => {
                std::fs::hard_link(&source_path, &target_path)?;
            },

            #[cfg(target_os = "linux")]
            TreeImport::Reflink => {
                use std::os::unix::fs::PermissionsExt;

                let input
                    = std::fs::File::open(&source_path)?;
                let mode
                    = input.metadata()?.permissions().mode();

                let output
                    = crate::io::create_file(&target_path, mode)?;

                crate::io::reflink(&input, &output)?;
            },

            #[cfg(target_os = "macos")]
            TreeImport::CloneFolder => unreachable!(),
        }
    }

    Ok(())
}
