//! Lazy packages: packages that are only downloaded once one of their
//! binaries gets called.
//!
//! A package is lazy when the `dependenciesMeta` field of the root manifest
//! says so (`"lazy": true`). Variants of a lazy package (the per-platform
//! builds of `@yarnpkg/node`, for example) are lazy as well.
//!
//! Lazy packages are still resolved and locked like any other package. They
//! are downloaded when they're added to the project (so that the lockfile
//! records their checksum), and by installs that find them in the cache; the
//! other installs skip them. Their binaries are then exposed through
//! wrappers that download the package on first use, using the binaries
//! listed in the lockfile.
//!
//! Downloading a lazy package doesn't run an install: the package is
//! extracted to the location the linker reserved for it (its unplugged
//! folder with Plug'n'Play, a folder of its own otherwise), so it can happen
//! while an install is running the build scripts that need it.

use zpm_primitives::{Locator, Reference, VersionFilter};
use zpm_utils::{Hash64, Path, ToFileString, ToHumanString};

use crate::{
    error::Error,
    fetchers::{self, PackageData},
    install::{FetchResult, InstallContext, InstallOpResult},
    linker::helpers::{PackageMeta, TopLevelConfiguration},
    project::Project,
};

/// The name of the file marking a lazy package as extracted.
const READY_MARKER: &str = ".yarn-lazy-ready";

/// Which packages are lazy.
#[derive(Debug, Default)]
pub struct LazyPolicy {
    dependencies_meta: Vec<(VersionFilter, PackageMeta)>,
}

impl LazyPolicy {
    pub fn from_project(project: &Project) -> LazyPolicy {
        LazyPolicy {
            dependencies_meta: TopLevelConfiguration::from_project(project),
        }
    }

    /// Whether the package is lazy, according to its name and version.
    pub fn is_lazy(&self, locator: &Locator, version: &zpm_semver::Version) -> bool {
        let package_ident = match &locator.reference {
            Reference::Registry(params) => &params.ident,
            _ => &locator.ident,
        };

        self.dependencies_meta.iter()
            .filter(|(selector, _)| selector.check(package_ident, version))
            .find_map(|(_, meta)| meta.lazy)
            .unwrap_or(false)
    }
}

/// Which lazy packages an install downloads in addition to the ones it
/// always downloads (those newly added, and those already in the cache).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FetchLazy {
    #[default]
    None,

    /// All of them (`yarn install --fetch-lazy`)
    All,
}

/// Where a lazy package gets extracted. With Plug'n'Play it's the
/// unplugged folder of the package, which is where the PnP map points to.
/// The other linkers don't know about lazy packages: they're extracted in
/// a folder of their own, from which they're only reached through their
/// binaries until an install links them.
pub fn lazy_package_location(project: &Project, locator: &Locator) -> Result<Path, Error> {
    let folder_name
        = format!("{}-{}-{}", locator.ident.slug(), locator.reference.slug(), crate::linker::pnp::yarn_berry_hash(locator)?);

    let root = match project.config.settings.node_linker.value {
        zpm_config::NodeLinker::Pnp => project.unplugged_path(),
        _ => project.ignore_path().with_join_str("lazy"),
    };

    Ok(root
        .with_join_str(&folder_name)
        .with_join(&locator.ident.nm_subdir()))
}

/// Whether the lazy package has been downloaded and extracted already.
pub fn is_lazy_package_ready(project: &Project, locator: &Locator) -> bool {
    lazy_package_location(project, locator)
        .map(|location| location.with_join_str(READY_MARKER).fs_exists())
        .unwrap_or(false)
}

/// Fetches the package along with what fetching it requires (the package
/// it's bound to, the package it patches, ...).
fn fetch_with_dependencies<'a>(context: &'a InstallContext<'a>, locator: &'a Locator) -> futures::future::BoxFuture<'a, Result<FetchResult, Error>> {
    Box::pin(async move {
        let mut dependencies
            = vec![];

        if let Some(parent) = &locator.parent {
            dependencies.push(InstallOpResult::Fetched(fetch_with_dependencies(context, parent).await?));
        }

        if let Some(inner_locator) = locator.reference.inner_locator() {
            dependencies.push(InstallOpResult::Fetched(fetch_with_dependencies(context, inner_locator).await?));
        }

        fetchers::fetch_locator(context.clone(), locator, false, dependencies).await
    })
}

/// Downloads a lazy package (unless it's in the cache already), checks it
/// against the lockfile, and extracts it to its location. Returns that
/// location.
pub async fn ensure_lazy_package(project: &Project, locator: &Locator) -> Result<Path, Error> {
    let location
        = lazy_package_location(project, locator)?;

    if location.with_join_str(READY_MARKER).fs_exists() {
        return Ok(location);
    }

    let package_cache
        = project.package_cache()?;

    let context
        = InstallContext::default()
            .with_package_cache(Some(&package_cache))
            .with_project(Some(project));

    let fetch_result = crate::report::with_context_result(crate::report::ReportContext::Locator(locator.clone()), async {
        fetch_with_dependencies(&context, locator).await
    }).await?;

    let PackageData::Zip {archive_path, ..} = &fetch_result.package_data else {
        return Err(Error::LazyPackageNotArchive(locator.clone()));
    };

    // Platform-specific packages don't have a checksum in the lockfile; the
    // others were downloaded when they were added to the project, and must
    // be the same now
    let expected_checksum = project.lockfile().ok()
        .and_then(|lockfile| lockfile.entries.get(locator).and_then(|entry| entry.checksum.clone()));

    if let Some(expected_checksum) = expected_checksum {
        let actual_checksum
            = Hash64::from_data(&archive_path.fs_read_prealloc()?);

        if actual_checksum != expected_checksum {
            return Err(Error::ChecksumMismatch(locator.clone()));
        }
    }

    // Several processes may need the package at the same time; each
    // extracts it on its own, and the first one to be done wins
    let temp_root
        = location.dirname().unwrap()
            .with_join_str(format!(".lazy-{}-{}", std::process::id(), locator.ident.slug()));

    let _ = temp_root.fs_rm();

    let temp_location
        = temp_root.with_join_str("package");

    crate::linker::helpers::fs_extract_archive(&temp_location, &fetch_result.package_data)?;

    temp_location
        .with_join_str(READY_MARKER)
        .fs_write(locator.to_file_string())?;

    location.fs_create_parent()?;

    if temp_location.fs_rename(&location).is_err() && !location.with_join_str(READY_MARKER).fs_exists() {
        let _ = temp_root.fs_rm();
        return Err(Error::LazyPackageExtraction(locator.clone(), location.to_print_string()));
    }

    let _ = temp_root.fs_rm();

    Ok(location)
}
