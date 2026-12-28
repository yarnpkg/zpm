use std::{collections::BTreeSet, fs::{FileType, Metadata}};

use zpm_switch::get_bin_version;
use zpm_utils::Path;

use crate::{cargo::manifest::CARGO_MANIFEST_NAME, diff_finder::{CacheState, DiffController, DiffFinder}, error::Error, manifest::{helpers::read_manifest_with_size, Manifest}, project::MANIFEST_NAME};

#[derive(Debug)]
pub enum PollResult {
    Changed,
    NotFound,
}

/// What the finder keeps of the manifests it finds.
#[derive(Debug, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum FoundManifest {
    PackageJson(Manifest),

    /// Only where they are matters; the crates are read once the project
    /// has a Cargo island
    CargoToml,
}

pub trait ManifestFinder {
    fn rsync(&mut self) -> Result<Vec<Path>, Error>;
}
/**
 * The CachedManifestFinder struct is meant to very quickly locate all the
 * manifests in a given directory, no matter how deep the directory structure
 * is, by caching the mtime of each directory it checks.
 *
 * This strategy is similar to how `git status` works; subsequent invocations
 * only need to compare the cached mtime for each directory with the current
 * mtime to figure out whether they need perform the costly readdir syscall.
 */
#[derive(Debug)]
pub struct CachedManifestFinder {
    pub diff_finder: DiffFinder<CachedManifestFinder>,
    pub save_state_path: Path,
}

impl CachedManifestFinder {
    pub fn new(root_path: Path, roots: Vec<Path>) -> Self {
        let save_state_path
            = root_path.with_join_str(".yarn/ignore/manifests");

        // The cached manifests are discarded when Yarn gets upgraded, as
        // the new version may parse some of their fields differently
        let save_state
            = save_state_path
                .fs_read_if_exists()
                .ok()
                .flatten()
                .and_then(|save_data| CacheState::from_slice(&save_data).ok())
                .filter(|save_state: &CacheState<FoundManifest>| save_state.version == get_bin_version())
                .unwrap_or_else(|| CacheState::new(Vec::new()));

        let mut diff_finder
            = DiffFinder::new(root_path, roots, save_state);

        diff_finder.state.version
            = get_bin_version();

        Self {
            diff_finder,
            save_state_path,
        }
    }

    fn save(&self) -> Result<(), Error> {
        let data
            = self.diff_finder.state.to_vec()?;

        let _
            = self.save_state_file(&data);

        Ok(())
    }

    fn save_state_file(&self, data: &[u8]) -> Result<(), Error> {
        self.save_state_path
            .fs_create_parent()?
            .fs_write(&data)?;

        Ok(())
    }

    pub fn rsync(&mut self) -> Result<(bool, BTreeSet<Path>), Error> {
        let (has_changed, changeset)
            = self.diff_finder.rsync()?;

        if has_changed {
            self.save()?;
        }

        Ok((has_changed, changeset))
    }

    pub fn into_state(self) -> CacheState<FoundManifest> {
        self.diff_finder.into_state()
    }
}

impl DiffController for CachedManifestFinder {
    type Data = FoundManifest;

    fn is_relevant_entry(file_name: &str, file_type: &FileType) -> bool {
        if file_type.is_dir() {
            return file_name != ".yarn" && file_name != "node_modules";
        }

        if file_type.is_file() {
            return file_name == MANIFEST_NAME || file_name == CARGO_MANIFEST_NAME;
        }

        false
    }

    /// The folders that tools mark as holding a cache, and the target
    /// folders of Cargo (which have copies of the crates it packages).
    fn is_skipped_directory(path: &Path) -> bool {
        let is_cargo_target = path.basename() == Some("target")
            && path.dirname().is_some_and(|parent| parent.with_join_str(CARGO_MANIFEST_NAME).fs_exists());

        is_cargo_target || path.with_join_str("CACHEDIR.TAG").fs_exists()
    }

    fn get_file_data(path: &Path, metadata: &Metadata) -> Result<Self::Data, Error> {
        match path.basename() == Some(CARGO_MANIFEST_NAME) {
            true => Ok(FoundManifest::CargoToml),
            false => Ok(FoundManifest::PackageJson(read_manifest_with_size(&path, metadata.len())?)),
        }
    }
}
