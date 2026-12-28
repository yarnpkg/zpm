//! Linker for the islands declared with `linker: cargo`. Cargo builds the
//! crates itself; it only has to be given their sources, as a folder with
//! one entry per crate (what `cargo vendor` generates). Those are symlinks
//! to folders of the global folder, unpacked once per machine. The crates of
//! each git repository have their own folder.
//!
//! What's meant to be committed (the root Cargo.toml, `Cargo.lock`, and
//! `.cargo/config.toml`) is prepared before anything is linked, for the
//! immutable installs to fail without having changed the project, but it's
//! only written once everything is linked (cf `finish_islands`): an install
//! that fails must not leave a `Cargo.lock` that the other files don't match.

use std::collections::{BTreeMap, BTreeSet};

use rayon::prelude::*;
use zpm_config::IslandLinker;
use zpm_parsers::JsonDocument;
use zpm_primitives::{CargoGitSource, Locator, Reference};
use zpm_sync::{SyncItem, SyncTree};
use zpm_utils::{DataType, Hash64, Path, ToFileString, ToHumanString};

use crate::{
    build::BuildRequests,
    cargo::{
        config::{FIRST_CARGO_WITH_INCLUDE, find_config_path, prepare_config, render_vendor_config},
        lock::{LockPackage, LockPackageId, LockSource, update_lock},
        rust_version::parse_rust_version,
        workspace::{IslandCrates, prepare_workspace_members},
    },
    error::Error,
    fetchers::{PackageData, cargo::{CHECKSUM_FILE_NAME, parse_checksum_file}},
    install::Install,
    island::ResolvedIsland,
    linker::{LinkResult, unpacked_store},
    manifests::IslandManifests,
    project::Project,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CargoFileKind {
    Manifest,
    Lock,
    Config,
}

/// A file of the project that Cargo reads and that Yarn has to update.
pub struct CargoFileUpdate {
    pub kind: CargoFileKind,
    pub path: Path,
    pub content: String,
}

impl CargoFileUpdate {
    pub fn immutable_error(&self) -> Error {
        match self.kind {
            CargoFileKind::Manifest => Error::ImmutableCargoWorkspace(self.path.clone()),
            CargoFileKind::Lock => Error::ImmutableCargoLock(self.path.clone()),
            CargoFileKind::Config => Error::ImmutableCargoConfig(self.path.clone()),
        }
    }

    pub fn write(&self, project: &mut Project) -> Result<(), Error> {
        if self.kind == CargoFileKind::Manifest {
            return project.write_manifest(&self.path, &self.content);
        }

        self.path
            .fs_create_parent()?
            .fs_change(&self.content, false)?;

        Ok(())
    }
}

/// The files of the project to update for Cargo to agree with an install.
pub fn prepare_files(project: &Project, install: &Install) -> Result<Vec<CargoFileUpdate>, Error> {
    let mut updates
        = Vec::new();

    for island in &install.resolved_islands {
        let IslandManifests::CargoToml(crates) = &island.manifests else {
            continue;
        };

        let workspace_path
            = crates.workspace.root_path();

        if let Some((path, content)) = prepare_workspace_members(&crates.workspace)? {
            updates.push(CargoFileUpdate {kind: CargoFileKind::Manifest, path, content});
        }

        let lock_path
            = crates.workspace.lock_path();
        let current_lock
            = lock_path.fs_read_text_if_exists()?;

        let packages
            = lock_packages(project, install, island, crates)?;

        let rust_versions = crates.packages.values()
            .filter_map(|package| package.rust_version)
            .collect::<Vec<_>>();

        if let Some(content) = update_lock(&lock_path, current_lock.as_deref(), &packages, &rust_versions)? {
            updates.push(CargoFileUpdate {kind: CargoFileKind::Lock, path: lock_path, content});
        }

        let config_path
            = island_path(project, &island.id).with_join_str("config.toml");

        if let Some((path, content)) = prepare_config(&workspace_path, &config_path)? {
            updates.push(CargoFileUpdate {kind: CargoFileKind::Config, path, content});
        }
    }

    Ok(updates)
}

/// The packages of an island as `Cargo.lock` lists them.
fn lock_packages(project: &Project, install: &Install, island: &ResolvedIsland, crates: &IslandCrates) -> Result<BTreeMap<LockPackageId, LockPackage>, Error> {
    let descriptor_to_locator
        = &install.install_state.island_descriptor_to_locator[&island.id];
    let resolutions
        = &install.install_state.island_normalized_resolutions[&island.id];

    let get_id = |locator: &Locator| match &locator.reference {
        Reference::CargoShorthand(params) => Ok(LockPackageId {
            name: locator.ident.as_str().to_string(),
            version: params.version.parse(),
            source: Some(LockSource::CratesIo),
        }),

        Reference::CargoGit(params) => Ok(LockPackageId {
            name: locator.ident.as_str().to_string(),
            version: params.version.parse(),
            source: Some(LockSource::from_git_reference(params)),
        }),

        _ => {
            let package = crates.packages.get(&locator.ident)
                .ok_or_else(|| Error::InvalidResolution(format!("{} isn't a crate of the project", locator.to_print_string())))?;

            Ok(LockPackageId {
                name: package.name.clone(),
                version: package.version.parse(),
                source: None,
            })
        },
    };

    resolutions.par_iter()
        .map(|(locator, resolution)| {
            let dependencies = resolution.dependencies.values()
                .map(|descriptor| {
                    let dependency = descriptor_to_locator.get(descriptor)
                        .ok_or_else(|| Error::InvalidResolution(format!("{} isn't resolved", descriptor.to_print_string())))?;

                    get_id(dependency)
                })
                .collect::<Result<_, Error>>()?;

            let checksum = match &locator.reference {
                Reference::CargoShorthand(_) => Some(read_checksum(project, install, locator)?),
                _ => None,
            };

            Ok((get_id(locator)?, LockPackage {checksum, dependencies}))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Unpacked crates
// ---------------------------------------------------------------------------

fn store_root(project: &Project) -> Path {
    project.config.settings.global_folder.value
        .with_join_str("cargo-unpacked")
}

fn get_archive_path<'a>(install: &'a Install, locator: &Locator) -> Result<&'a Path, Error> {
    match install.package_data.get(locator) {
        Some(PackageData::Zip {archive_path, ..}) => Ok(archive_path),
        _ => Err(Error::InvalidResolution(format!("Expected {} to be in the cache", locator.to_print_string()))),
    }
}

/// `<name>-<version>`, which is unique among the crates of an island that
/// come from the same source.
fn crate_folder_name(locator: &Locator) -> Result<String, Error> {
    let version = match &locator.reference {
        Reference::CargoShorthand(params) => &params.version,
        Reference::CargoGit(params) => &params.version,
        _ => return Err(Error::InvalidResolution(format!("{} isn't a crate named by its own name", locator.to_print_string()))),
    };

    Ok(format!("{}-{}", locator.ident.as_str(), version.to_file_string()))
}

/// The folder of the crates of a repository, within the one of the crates of
/// the registry: they are all replaced at once this way. Cargo ignores the
/// hidden folders when it lists the latter.
fn git_folder_name(source: &CargoGitSource) -> String {
    format!(".git-{}", Hash64::from_data(source.canonical().to_file_string().as_bytes()).short())
}

/// The name of a crate in the store. It depends on the content of the
/// archive, for the registry of a project not to have a say in what the
/// other projects of the machine build.
fn store_entry_name(locator: &Locator, archive_checksum: &Hash64) -> Result<String, Error> {
    Ok(format!("{}-{}", crate_folder_name(locator)?, archive_checksum.short()))
}

/// The checksum of the archive of a crate: the one the fetch got, or else
/// the one of the lockfile; the archive is only read when neither has it.
fn get_archive_checksum(install: &Install, locator: &Locator) -> Result<Hash64, Error> {
    if let Some(PackageData::Zip {checksum: Some(checksum), ..}) = install.package_data.get(locator) {
        return Ok(checksum.clone());
    }

    let locked_checksum = install.lockfile.entries.get(locator)
        .and_then(|entry| entry.checksum.clone());

    match locked_checksum {
        Some(checksum) => Ok(checksum),
        None => Ok(Hash64::from_data(&get_archive_path(install, locator)?.fs_read()?)),
    }
}

/// The sha256 of the archive a crate got published as, which the fetcher
/// stores along with its files. It's read from the unpacked crate, which
/// the link step needs anyway.
fn read_checksum(project: &Project, install: &Install, locator: &Locator) -> Result<String, Error> {
    let checksum_file = ensure_unpacked(project, install, locator)?
        .with_join_str(CHECKSUM_FILE_NAME)
        .fs_read_if_exists()?
        .ok_or_else(|| Error::InvalidResolution(format!("The archive of {} doesn't tell its checksum; {} makes Yarn download it again", locator.to_print_string(), DataType::Code.colorize("yarn cache clean"))))?;

    parse_checksum_file(&checksum_file)?
        .ok_or_else(|| Error::InvalidResolution(format!("The archive of {} doesn't tell its checksum", locator.to_print_string())))
}

fn ensure_unpacked(project: &Project, install: &Install, locator: &Locator) -> Result<Path, Error> {
    let archive_path
        = get_archive_path(install, locator)?;

    let checksum
        = get_archive_checksum(install, locator)?;

    unpacked_store::ensure_entry(&store_root(project), &store_entry_name(locator, &checksum)?, |entry_path| {
        let archive
            = archive_path.fs_read()?;

        // The archives that are already in the cache aren't checked against
        // the lockfile. The cache may be the one of the project, whereas all
        // the projects of the machine trust the name of the entry
        if Hash64::from_data(&archive) != checksum {
            return Err(Error::ChecksumMismatch(locator.clone()));
        }

        unpacked_store::unpack_zip(&archive, entry_path)
    })
}

// ---------------------------------------------------------------------------
// Link step
// ---------------------------------------------------------------------------

/// Lists the files that an install left for Cargo.
const INSTALLED_FILES_NAME: &str = "installed.json";

/// Where the files generated for the islands go.
fn islands_path(project: &Project) -> Path {
    project.ignore_path()
        .with_join_str("cargo")
}

fn island_folder_name(island_id: &str) -> String {
    let is_portable = !island_id.starts_with('.') && island_id.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));

    match is_portable {
        true => island_id.to_string(),
        false => Hash64::from_data(island_id.as_bytes()).short(),
    }
}

fn island_path(project: &Project, island_id: &str) -> Path {
    islands_path(project)
        .with_join_str(island_folder_name(island_id))
}

/// Removes what was generated for the islands that Cargo doesn't install
/// anymore: their crates would otherwise still be used.
pub fn cleanup_inactive_islands(project: &Project) -> Result<(), Error> {
    let active_names = project.config.settings.unstable_islands.iter()
        .filter(|(_, island)| island.linker.value == IslandLinker::Cargo)
        .map(|(island_id, _)| island_folder_name(island_id))
        .collect::<BTreeSet<_>>();

    let Some(islands_path) = islands_path(project).if_dir() else {
        return Ok(());
    };

    for entry in islands_path.fs_read_dir()?.flatten() {
        let name
            = entry.file_name().to_string_lossy().to_string();

        if !active_names.contains(&name) {
            islands_path.with_join_str(&name).fs_rm()?;
        }
    }

    Ok(())
}

/// Remembers the files of the project that an install left for Cargo; they
/// can change without the manifests nor the lockfile of Yarn doing so.
fn record_files(project: &Project, island_path: &Path, paths: impl IntoIterator<Item = Path>) -> Result<(), Error> {
    let mut hashes
        = BTreeMap::new();

    for path in paths {
        let rel_path = path.relative_to(&project.project_cwd)
            .expect("Assertion failed: The files should be within the project");

        hashes.insert(rel_path, Hash64::from_data(&path.fs_read()?));
    }

    island_path.with_join_str(INSTALLED_FILES_NAME)
        .fs_change(JsonDocument::to_string(&hashes)?, false)?;

    Ok(())
}

/// Whether what the last install generated for Cargo is still there.
pub fn are_islands_installed(project: &Project) -> bool {
    project.config.settings.unstable_islands.iter()
        .filter(|(_, island)| island.linker.value == IslandLinker::Cargo)
        .all(|(island_id, _)| is_island_installed(project, island_id).unwrap_or(false))
}

fn is_island_installed(project: &Project, island_id: &str) -> Result<bool, Error> {
    let island_path
        = island_path(project, island_id);

    if !island_path.with_join_str("vendor").fs_is_dir() {
        return Ok(false);
    }

    let Some(installed_files) = island_path.with_join_str(INSTALLED_FILES_NAME).fs_read_if_exists()? else {
        return Ok(false);
    };

    let hashes: BTreeMap<Path, Hash64>
        = JsonDocument::hydrate_from_slice(&installed_files)?;

    for (rel_path, hash) in hashes {
        let current_hash = project.project_cwd.with_join(&rel_path)
            .fs_read_if_exists()?
            .map(|content| Hash64::from_data(&content));

        if current_hash != Some(hash) {
            return Ok(false);
        }
    }

    Ok(true)
}

pub async fn link_island_cargo(project: &Project, install: &Install, island: &ResolvedIsland) -> Result<LinkResult, Error> {
    let mut packages_by_location
        = BTreeMap::new();

    for workspace in &project.workspaces {
        if island.workspace_idents.contains(&workspace.name) {
            packages_by_location.insert(workspace.rel_path.clone(), workspace.locator());
        }
    }

    let island_path
        = island_path(project, &island.id);
    let vendor_path
        = island_path.with_join_str("vendor");

    // What's there doesn't match any install until this one is over
    if let Some(installed_files_path) = island_path.with_join_str(INSTALLED_FILES_NAME).if_file() {
        installed_files_path.fs_rm_file()?;
    }

    let crate_locators = install.install_state.island_normalized_resolutions[&island.id].keys()
        .filter(|locator| !locator.reference.is_workspace_reference())
        .collect::<Vec<_>>();

    let unpacked_crates = crate_locators.into_par_iter()
        .map(|locator| Ok((locator, ensure_unpacked(project, install, locator)?)))
        .collect::<Result<Vec<_>, Error>>()?;

    let mut vendor_tree
        = SyncTree::new();

    vendor_tree.dry_run = false;
    vendor_tree.link_type
        = project.config.settings.win_link_type.value.into();

    let mut git_folders
        = BTreeMap::new();

    for (locator, unpacked_path) in unpacked_crates {
        let mut crate_path
            = Path::new();

        if let Reference::CargoGit(params) = &locator.reference {
            let folder_name
                = git_folder_name(&params.source);

            crate_path = crate_path.with_join_str(&folder_name);
            git_folders.insert(params.source.clone(), folder_name);
        }

        crate_path = crate_path.with_join_str(crate_folder_name(locator)?);

        let location = vendor_path.with_join(&crate_path)
            .relative_to(&project.project_cwd)
            .expect("Assertion failed: The crates should be linked within the project");

        packages_by_location.insert(location, locator.clone());

        vendor_tree.register_entry(crate_path, SyncItem::Symlink {
            target_path: unpacked_path,
        })?;
    }

    // Built aside, for the configuration that Cargo already reads not to
    // point at a folder that's half updated
    let next_vendor_path
        = island_path.with_join_str("vendor.next");

    if next_vendor_path.fs_exists() {
        next_vendor_path.fs_rm()?;
    }

    next_vendor_path.fs_create_dir_all()?;
    vendor_tree.run(next_vendor_path.clone())?;

    if vendor_path.fs_exists() {
        vendor_path.fs_rm()?;
    }

    next_vendor_path.fs_rename(&vendor_path)?;

    let config
        = render_vendor_config(&format!("{}/vendor", island_folder_name(&island.id)), &git_folders);
    let config_path
        = island_path.with_join_str("config.toml");

    config_path.fs_change(&config, false)?;

    Ok(LinkResult {
        packages_by_location,
        build_requests: BuildRequests {
            entries: vec![],
            dependencies: BTreeMap::new(),
        },
    })
}

/// Has Cargo use the crates that got linked: writes the files it reads, and
/// checks that it accepts them.
pub async fn finish_islands(project: &mut Project, install: &Install, updates: &[CargoFileUpdate]) -> Result<(), Error> {
    for update in updates {
        update.write(project)?;
    }

    for island in &install.resolved_islands {
        let IslandManifests::CargoToml(crates) = &island.manifests else {
            continue;
        };

        let island_path
            = island_path(project, &island.id);
        let workspace_path
            = crates.workspace.root_path();

        record_files(project, &island_path, [crates.workspace.lock_path(), find_config_path(&workspace_path)])?;

        if !install.skip_build {
            check_with_cargo(crates, &workspace_path, &island_path).await?;
        }
    }

    Ok(())
}

/// Makes sure that Cargo, when there's one, accepts what got installed.
/// It has the last word on it, and it's better to know right away.
///
/// The packages may not be for this machine to build, so this only ever
/// warns. It's skipped when nothing changed since Cargo last accepted it,
/// and when the install shouldn't build anything: the project picks the
/// toolchain, so running Cargo may run what the project wants (say, the
/// `path` of a `rust-toolchain.toml`).
async fn check_with_cargo(crates: &IslandCrates, workspace_path: &Path, island_path: &Path) -> Result<(), Error> {
    let state_path
        = island_path.with_join_str("checked");

    let Some(version) = run_cargo(workspace_path, &["--version"]).await.and_then(Result::ok) else {
        return Ok(());
    };

    // Cargo compares the versions of the lockfile with what the manifests
    // ask for, and another version of it may not agree
    let mut state
        = format!("{}\0{}", version.trim(), crates.workspace.lock_path().fs_read_text()?);

    for (ident, dependencies) in &crates.dependencies {
        state.push_str(&format!("\0{}", ident.to_file_string()));

        for descriptor in dependencies.values() {
            state.push_str(&format!(" {}", descriptor.to_file_string()));
        }
    }

    let state
        = Hash64::from_data(state.as_bytes()).to_file_string();

    if state_path.fs_read_text_if_exists()?.as_deref() == Some(state.as_str()) {
        return Ok(());
    }

    // `cargo 1.94.0 (<commit> <date>)`
    let version = version.split(' ').nth(1)
        .and_then(parse_rust_version);

    if let Some(version) = version.filter(|version| *version < FIRST_CARGO_WITH_INCLUDE) {
        let (major, minor, patch) = version;
        let (first_major, first_minor, _) = FIRST_CARGO_WITH_INCLUDE;

        warn(format!("Cargo {}.{}.{} can't use the crates installed by Yarn, and will download them on its own; upgrade to {}.{} or later", major, minor, patch, first_major, first_minor)).await;
    }

    // The configuration is given explicitly for the older versions
    let config_path
        = island_path.with_join_str("config.toml").to_native_string();

    let result
        = run_cargo(workspace_path, &["metadata", "--format-version=1", "--locked", "--offline", "--config", &config_path]).await;

    match result {
        Some(Ok(_)) => {
            state_path.fs_change(&state, false)?;
        },

        Some(Err(message)) => {
            warn(format!("Cargo doesn't accept what Yarn installed: {}", message.trim())).await;
        },

        None => {},
    }

    Ok(())
}

async fn warn(message: String) {
    crate::report::if_active_async(|report| {
        report.warn(message);
    }).await;
}

/// The standard output of Cargo, or what it complains about. None if it
/// couldn't be run.
async fn run_cargo(cwd: &Path, args: &[&str]) -> Option<Result<String, String>> {
    let output = tokio::process::Command::new("cargo")
        .args(args)
        .current_dir(cwd.to_path_buf())
        .stdin(std::process::Stdio::null())
        // An install shouldn't be what downloads a Rust toolchain
        .env("RUSTUP_AUTO_INSTALL", "0")
        // Cargo asks the compiler for its version, even though what we run
        // doesn't compile anything; the one the configuration of the
        // project names (`build.rustc`, `build.rustc-wrapper`, ...) isn't
        // needed for that
        .env("RUSTC", "rustc")
        .env("RUSTC_WRAPPER", "")
        .env("RUSTC_WORKSPACE_WRAPPER", "")
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;

    Some(match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        false => Err(String::from_utf8_lossy(&output.stderr).into_owned()),
    })
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case("rust", true)]
    #[case("my_island-2.0", true)]
    #[case("..", false)]
    #[case("a/b", false)]
    #[case("a b", false)]
    fn it_should_only_use_portable_folder_names(#[case] island_id: &str, #[case] is_kept: bool) {
        assert_eq!(island_folder_name(island_id) == island_id, is_kept);
    }
}
