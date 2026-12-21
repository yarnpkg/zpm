//! Lazy packages: packages that are only downloaded once one of their
//! binaries gets called.
//!
//! A package is lazy when the `dependenciesMeta` field of the root manifest
//! says so (`"lazy": true`), or when it provides one of the engines of the
//! project (`.node-version`, `.python-version`), unless `dependenciesMeta`
//! says otherwise.
//! Variants of a lazy package (the per-platform builds of `@yarnpkg/node`,
//! for example) are lazy as well.
//!
//! Lazy packages are still resolved and locked like any other package. They
//! are downloaded when they're added to the project so that the lockfile
//! records their checksum (except for the packages that only apply to some
//! systems, like the per-platform builds of `@yarnpkg/node`, whose checksums
//! the lockfile doesn't record), and by installs that find them in the
//! cache; the other installs skip them. Their binaries are then exposed through
//! wrappers that download the package on first use, using the binaries
//! listed in the lockfile.
//!
//! Downloading a lazy package doesn't run an install, so that it can happen
//! while an install is running the build scripts that need it. Instead, the
//! linkers reserve a location for each lazy package they skip (its
//! unplugged folder with Plug'n'Play, its folder in `node_modules` or in the
//! store otherwise), record it in the install state, and keep whatever gets
//! extracted there; the download then only extracts the package to that
//! location. The next install links it like any other package.

use std::{collections::BTreeSet, io::{IsTerminal, Write}, sync::{Arc, atomic::{AtomicU8, Ordering}}, time::Duration};

use zpm_primitives::{Ident, Locator, Reference, VersionFilter};
use zpm_utils::{Hash64, Path, ToFileString, ToHumanString};

use crate::{
    error::Error,
    fetchers::{self, PackageData},
    http::{DOWNLOAD_PROGRESS, DownloadProgress},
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

    /// The packages providing the engines of the project, lazy by default
    engines: BTreeSet<Ident>,

    /// Packages that must be installed even if they're lazy, because the
    /// install itself needs them (the Python engine, when venv islands use
    /// it as interpreter)
    eager: BTreeSet<Ident>,
}

impl LazyPolicy {
    pub fn from_project(project: &Project) -> LazyPolicy {
        let engines
            = project.engines.descriptors().into_iter()
                .map(|descriptor| descriptor.ident)
                .collect::<BTreeSet<_>>();

        let python_ident
            = Ident::new("@yarnpkg/python");

        let venv_islands_use_the_engine
            = project.config.settings.unstable_islands.iter()
                .any(|(island_id, island)| {
                    let has_own_python = island.python_version.value.is_some()
                        || project.island_engines.get(island_id).is_some_and(|engines| engines.python.is_some());

                    island.linker.value == zpm_config::IslandLinker::Venv && !has_own_python
                });

        let mut eager
            = BTreeSet::new();

        if engines.contains(&python_ident) && venv_islands_use_the_engine {
            eager.insert(python_ident);
        }

        LazyPolicy {
            dependencies_meta: TopLevelConfiguration::from_project(project),
            engines,
            eager,
        }
    }

    /// Whether the package is lazy, according to its name and version.
    pub fn is_lazy(&self, locator: &Locator, version: &zpm_semver::Version) -> bool {
        let package_ident = match &locator.reference {
            Reference::Registry(params) => &params.ident,
            _ => &locator.ident,
        };

        if self.eager.contains(package_ident) {
            return false;
        }

        self.dependencies_meta.iter()
            .filter(|(selector, _)| selector.check(package_ident, version))
            .find_map(|(_, meta)| meta.lazy)
            .unwrap_or_else(|| self.engines.contains(package_ident))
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

/// Where a lazy package gets extracted: the location the linker reserved
/// for it during the last install.
pub fn lazy_package_location(project: &Project, locator: &Locator) -> Result<Path, Error> {
    let install_state = project.install_state.as_ref()
        .ok_or(Error::InstallStateNotFound)?;

    // The linkers record the locations under the locators of the tree,
    // which may be virtual ones
    let location
        = install_state.locations_by_package.get(locator)
            .or_else(|| install_state.locations_by_package.iter().find(|(candidate, _)| candidate.physical_locator() == *locator).map(|(_, location)| location))
            .ok_or_else(|| Error::LazyPackageNotLinked(locator.clone()))?;

    Ok(project.project_cwd.with_join(location))
}

/// Whether the lazy package has been downloaded and extracted already.
pub fn is_lazy_package_ready(project: &Project, locator: &Locator) -> bool {
    lazy_package_location(project, locator)
        .map(|location| location.with_join_str(READY_MARKER).fs_exists())
        .unwrap_or(false)
}

/// Fetches the package along with what fetching it requires (the package
/// it's bound to, the package it patches, ...).
pub fn fetch_with_dependencies<'a>(context: &'a InstallContext<'a>, locator: &'a Locator) -> futures::future::BoxFuture<'a, Result<FetchResult, Error>> {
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

    // Several processes may call the binaries of the package at the same
    // time; the first one downloads it, and the others wait for it to be
    // done rather than downloading it as well
    let lock_path
        = project.ignore_path()
            .with_join_str("lazy-locks")
            .with_join_str(format!("{}.lock", locator.slug()));

    let progress
        = DownloadProgressBar::start(project, locator);

    let result = async {
        let _lock
            = acquire_lock(lock_path, &progress).await?;

        // Another process may have downloaded it while we were waiting
        if !location.with_join_str(READY_MARKER).fs_exists() {
            progress.set_state(PROGRESS_DOWNLOADING);
            download_and_extract(project, locator, &location, &progress).await?;
        }

        Ok::<(), Error>(())
    }.await;

    progress.stop();

    result?;

    Ok(location)
}

/// Takes an exclusive lock on the given file, waiting for it as long as
/// another process holds it. The lock is released when the file is dropped
/// (including when the process exits).
async fn acquire_lock(lock_path: Path, progress: &DownloadProgressBar) -> Result<std::fs::File, Error> {
    lock_path.fs_create_parent()?;

    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path.to_path_buf())?;

    match file.try_lock() {
        Ok(()) => {
            return Ok(file);
        },

        Err(std::fs::TryLockError::WouldBlock) => {
            progress.set_state(PROGRESS_WAITING);
        },

        Err(std::fs::TryLockError::Error(error)) => {
            return Err(error.into());
        },
    }

    tokio::task::spawn_blocking(move || -> Result<std::fs::File, Error> {
        file.lock()?;
        Ok(file)
    }).await.unwrap()
}

async fn download_and_extract(project: &Project, locator: &Locator, location: &Path, progress: &DownloadProgressBar) -> Result<(), Error> {
    let package_cache
        = project.package_cache()?;

    let context
        = InstallContext::default()
            .with_package_cache(Some(&package_cache))
            .with_project(Some(project));

    let fetch_future = crate::report::with_context_result(crate::report::ReportContext::Locator(locator.clone()), async {
        fetch_with_dependencies(&context, locator).await
    });

    let fetch_result
        = DOWNLOAD_PROGRESS.scope(progress.counters.clone(), fetch_future).await?;

    progress.set_state(PROGRESS_EXTRACTING);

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

    // The folder may exist already (the packages nested inside it are
    // installed as usual), and several processes may need the package at
    // the same time. Each of them extracts the archive on its own, then
    // moves its entries into the folder, skipping those already there; the
    // marker is only written once everything is in place.
    let temp_location
        = location.dirname().unwrap()
            .with_join_str(format!(".lazy-{}-{}", std::process::id(), locator.ident.slug()));

    let _ = temp_location.fs_rm();

    crate::linker::helpers::fs_extract_archive(&temp_location, &fetch_result.package_data)?;

    location.fs_create_dir_all()?;

    for entry in temp_location.fs_read_dir()? {
        let entry
            = entry?;

        let name
            = entry.file_name().to_string_lossy().to_string();

        let target
            = location.with_join_str(&name);

        if !target.fs_exists() {
            let _ = temp_location.with_join_str(&name).fs_rename(&target);
        }
    }

    let _ = temp_location.fs_rm();

    if location.with_join_str(".ready").fs_exists() || location.with_join_str("package.json").fs_exists() {
        location
            .with_join_str(READY_MARKER)
            .fs_write(locator.to_file_string())?;
    } else {
        return Err(Error::LazyPackageExtraction(locator.clone(), location.to_print_string()));
    }

    Ok(())
}

/// A progress bar for the download of a lazy package, drawn on the standard
/// error: the binary that triggered the download may be writing on the
/// standard output, which other programs may be reading. It's only drawn
/// when the standard error is a terminal and progress bars are enabled.
struct DownloadProgressBar {
    counters: Arc<DownloadProgress>,
    state: Arc<AtomicU8>,
    thread: Option<std::thread::JoinHandle<()>>,
}

const PROGRESS_STARTING: u8 = 0;
const PROGRESS_WAITING: u8 = 1;
const PROGRESS_DOWNLOADING: u8 = 2;
const PROGRESS_EXTRACTING: u8 = 3;
const PROGRESS_DONE: u8 = 4;

impl DownloadProgressBar {
    fn start(project: &Project, locator: &Locator) -> DownloadProgressBar {
        let counters
            = Arc::new(DownloadProgress::default());
        let state
            = Arc::new(AtomicU8::new(PROGRESS_STARTING));

        let is_enabled
            = project.config.settings.enable_progress_bars.value && std::io::stderr().is_terminal();

        let thread = is_enabled.then(|| {
            let counters
                = counters.clone();
            let state
                = state.clone();
            let label
                = locator.to_print_string();

            std::thread::spawn(move || {
                let mut frame
                    = 0usize;

                loop {
                    let current_state
                        = state.load(Ordering::Relaxed);

                    let mut stderr
                        = std::io::stderr();

                    if current_state == PROGRESS_DONE {
                        let _ = write!(stderr, "\x1b[2K\r");
                        let _ = stderr.flush();
                        break;
                    }

                    let spinner
                        = SPINNER_FRAMES[frame % SPINNER_FRAMES.len()];

                    let line = match current_state {
                        PROGRESS_WAITING => Some(format!("{} Waiting for another process to download {}", spinner, label)),
                        PROGRESS_DOWNLOADING => Some(format_download_progress(spinner, &label, counters.received.load(Ordering::Relaxed), counters.total.load(Ordering::Relaxed))),
                        PROGRESS_EXTRACTING => Some(format!("{} Extracting {}", spinner, label)),
                        _ => None,
                    };

                    if let Some(line) = line {
                        let _ = write!(stderr, "\x1b[2K\r{}", line);
                        let _ = stderr.flush();
                    }

                    frame += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
            })
        });

        DownloadProgressBar {
            counters,
            state,
            thread,
        }
    }

    fn set_state(&self, state: u8) {
        self.state.store(state, Ordering::Relaxed);
    }

    fn stop(mut self) {
        self.state.store(PROGRESS_DONE, Ordering::Relaxed);

        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

const SPINNER_FRAMES: &[&str] = &["◴", "◷", "◶", "◵"];

const PROGRESS_BAR_WIDTH: u64 = 20;

fn format_bytes(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

/// The line showing how far the download went. Packages found in a mirror
/// aren't downloaded at all, servers don't always tell the size of what they
/// send, and archives have to be converted once received; those cases get
/// a spinner rather than a bar.
fn format_download_progress(spinner: &str, label: &str, received: u64, total: u64) -> String {
    if total == 0 && received == 0 {
        return format!("{} Fetching {}", spinner, label);
    }

    if total == 0 {
        return format!("{} Downloading {} ({})", spinner, label, format_bytes(received));
    }

    if received >= total {
        return format!("{} Preparing {}", spinner, label);
    }

    let filled
        = received * PROGRESS_BAR_WIDTH / total;

    format!(
        "Downloading {} [{}{}] {} / {}",
        label,
        "=".repeat(filled as usize),
        " ".repeat((PROGRESS_BAR_WIDTH - filled) as usize),
        format_bytes(received),
        format_bytes(total),
    )
}

#[cfg(test)]
mod tests {
    use super::format_download_progress;

    #[test]
    fn shows_how_far_the_download_went() {
        assert_eq!(format_download_progress("◴", "pkg", 5 * 1024 * 1024, 10 * 1024 * 1024), "Downloading pkg [==========          ] 5.0 MiB / 10.0 MiB");
        assert_eq!(format_download_progress("◴", "pkg", 1, 10 * 1024 * 1024), "Downloading pkg [                    ] 0.0 MiB / 10.0 MiB");
    }

    #[test]
    fn shows_a_spinner_once_the_download_is_complete() {
        assert_eq!(format_download_progress("◴", "pkg", 10 * 1024 * 1024, 10 * 1024 * 1024), "◴ Preparing pkg");
    }

    #[test]
    fn shows_the_amount_received_when_the_size_is_unknown() {
        assert_eq!(format_download_progress("◴", "pkg", 3 * 1024 * 1024, 0), "◴ Downloading pkg (3.0 MiB)");
    }

    #[test]
    fn shows_a_spinner_when_nothing_is_downloaded() {
        assert_eq!(format_download_progress("◴", "pkg", 0, 0), "◴ Fetching pkg");
    }
}
