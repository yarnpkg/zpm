use std::{collections::{BTreeMap, BTreeSet, HashSet}, io::ErrorKind, sync::{Arc, mpsc}, time::{Duration, UNIX_EPOCH}};

use colored::Colorize;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use zpm_config::{Configuration, ConfigurationContext, IslandDefinition, IslandLinker, Settings, Source};
use zpm_macro_enum::zpm_enum;
use zpm_parsers::JsonDocument;
use zpm_primitives::{Descriptor, EcosystemName, Ident, Locator, Range, Reference, WorkspaceIdentReference, WorkspaceMagicRange, WorkspacePathReference};
use zpm_switch::get_bin_version;
use zpm_tasks::{apply_workspace_defaults, extract_workspace_defaults, parse as parse_taskfile, strip_workspace_defaults, ResolvedTasks, Task, TaskFile, TaskId, TaskName};
use zpm_utils::{DataType, Glob, Hash64, Hash64Writer, IoResultExt, LastModifiedAt, Path, System, ToFileString, ToHumanString, is_terminal};
use serde::Deserialize;
use zpm_formats::zip::ZipSupport;
use zpm_import::{find_foreign_lockfile, import_classic_lockfile, import_foreign_lockfile, is_classic_lockfile, ForeignLockfile, ForeignLockfileImport, ImportContext};

use crate::{
    cache::{CompositeCache, DiskCache},
    content_flags,
    declarations::Declaration,
    diff_finder::CacheEntry,
    error::Error,
    git::{GitOperation, detect_git_operation},
    http::HttpClient,
    http_npm,
    metadata_cache,
    install::{InstallContext, InstallManager, InstallResult, InstallState},
    install_lock::InstallLock,
    linker,
    lockfile::{Lockfile, LockfileMetadata, LockfileProject, from_legacy_berry_lockfile, from_lockfile_import},
    lockfile_migration::{LockfileMigration, migrate_legacy_lockfile_settings},
    manifest::{Manifest, helpers::read_manifest_with_size},
    cargo::{manifest::{CARGO_MANIFEST_NAME, CargoWorkspace}, workspace::{LoadedCrates, load_crates}},
    ecosystems::{DependencyScope, EcosystemExt, EcosystemOption},
    manifest_finder::{CachedManifestFinder, FoundManifest},
    manifests::{CrateManifest, DependencyKind, ManifestKind, WorkspaceDependency, WorkspaceManifest},
    npm::NpmEntryExt,
    primitives_exts::RangeExt,
    report::{StreamReport, StreamReportConfig, async_section, current_report, with_report_result},
    resolvers::workspace::resolve_locator_ident,
    script::{Binary, ScriptEnvironment},
    tasks::TASK_FILE_NAME,
    tree_resolver::ResolutionTree,
    trust::{ensure_project_trusted, ProjectTrustReason},
};

pub const LOCKFILE_NAME: &str = "yarn.lock";
pub const MANIFEST_NAME: &str = "package.json";
pub const PNP_CJS_NAME: &str = ".pnp.cjs";
pub const PNP_ESM_NAME: &str = ".pnp.loader.mjs";
pub const PNP_DATA_NAME: &str = ".pnp.data.json";
pub const PACKAGE_MAP_NAME: &str = ".package-map.json";
const LOCKFILE_DIFF_LINE_LIMIT: usize = 100;
const LOCKFILE_DIFF_TIMEOUT: Duration = Duration::from_secs(3);

fn colorize_diff_line(line: &str) -> String {
    if line.starts_with("+") && !line.starts_with("+++") {
        line.green().to_string()
    } else if line.starts_with("-") && !line.starts_with("---") {
        line.red().to_string()
    } else if line.starts_with("@@") {
        DataType::Info.colorize(line)
    } else if line.starts_with("+++") || line.starts_with("---") {
        DataType::Path.colorize(line)
    } else {
        line.to_string()
    }
}

/// The packages whose checksum an install would add to the lockfile, if
/// that's the only change it would make to it. Lockfiles only record the
/// checksums of the packages installs download, which for the packages
/// restricted to some systems depends on `systemSet` and `systemFetch`.
fn added_checksums_only(current_content: &[u8], lockfile: &Lockfile) -> Result<Option<Vec<Locator>>, Error> {
    let Ok(current_text) = std::str::from_utf8(current_content) else {
        return Ok(None);
    };

    let current_text
        = current_text.replace("\r\n", "\n");

    let Ok(current_lockfile) = JsonDocument::hydrate_from_str::<Lockfile>(&current_text) else {
        return Ok(None);
    };

    let mut stripped_lockfile
        = lockfile.clone();

    let mut locators
        = Vec::new();

    for (locator, entry) in stripped_lockfile.entries.iter_mut() {
        let lacked_checksum = current_lockfile.entries.get(locator)
            .is_some_and(|current_entry| current_entry.checksum.is_none());

        if lacked_checksum && entry.checksum.is_some() {
            entry.checksum = None;
            locators.push(locator.clone());
        }
    }

    if locators.is_empty() {
        return Ok(None);
    }

    let stripped_content
        = format!("{}\n", JsonDocument::to_string_pretty(&stripped_lockfile)?);

    Ok((stripped_content == current_text).then_some(locators))
}

fn describe_locators(locators: &[Locator]) -> String {
    const MAX_LISTED: usize = 3;

    let mut description = locators.iter()
        .take(MAX_LISTED)
        .map(|locator| locator.to_print_string())
        .collect::<Vec<_>>()
        .join(", ");

    match locators.len().saturating_sub(MAX_LISTED) {
        0 => {},
        1 => description.push_str(", and 1 other"),
        n => description.push_str(&format!(", and {n} others")),
    }

    description
}

fn describe_current_system() -> String {
    let system
        = System::current();

    let fields = [
        system.os.as_ref().map(|os| format!("os: {}", os.to_file_string())),
        system.arch.as_ref().map(|cpu| format!("cpu: {}", cpu.to_file_string())),
        system.libc.as_ref().map(|libc| format!("libc: {}", libc.to_file_string())),
    ];

    let fields = fields.into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");

    DataType::Code.colorize(&format!("{{{fields}}}"))
}

fn render_lockfile_diff(current: Option<Vec<u8>>, expected: Vec<u8>) -> Option<String> {
    let (tx, rx) = mpsc::channel();

    std::thread::spawn(move || {
        let current_text = current
            .as_deref()
            .map(String::from_utf8_lossy)
            .unwrap_or_else(|| "".into())
            .into_owned();
        let expected_text
            = String::from_utf8_lossy(&expected).into_owned();

        let diff = similar::TextDiff::from_lines(&current_text, &expected_text)
            .unified_diff()
            .header("current yarn.lock", "generated yarn.lock")
            .to_string();

        let mut truncated = false;
        let mut lines = Vec::new();

        for (idx, line) in diff.lines().enumerate() {
            if idx >= LOCKFILE_DIFF_LINE_LIMIT {
                truncated = true;
                break;
            }

            lines.push(colorize_diff_line(line));
        }

        if truncated {
            lines.push(DataType::Code.colorize(&format!(
                "... Diff truncated after {} lines.",
                LOCKFILE_DIFF_LINE_LIMIT,
            )));
        }

        let _ = tx.send(lines.join("\n"));
    });

    rx.recv_timeout(LOCKFILE_DIFF_TIMEOUT).ok()
}

#[zpm_enum(or_else = |s| Err(Error::InvalidInstallMode(s.to_string())))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMode {
    /// Don't run the build scripts.
    #[pattern("skip-build")]
    #[to_file_string(|| "skip-build".to_string())]
    #[to_print_string(|| "skip-build".to_string())]
    SkipBuild,

    /// Just update the lockfile, skip the fetching and linking.
    #[pattern("update-lockfile")]
    #[to_file_string(|| "update-lockfile".to_string())]
    #[to_print_string(|| "update-lockfile".to_string())]
    UpdateLockfile,
}


#[derive(Default)]
pub struct RunInstallOptions {
    pub check_checksums: bool,
    pub check_resolutions: bool,
    pub enforced_resolutions: BTreeMap<Descriptor, Option<Locator>>,
    /// Cf `InstallContext::island_enforced_versions`
    pub island_enforced_versions: BTreeMap<String, Vec<Locator>>,
    pub prune_dev_dependencies: bool,
    pub mode: Option<InstallMode>,
    pub refresh_lockfile: bool,
    pub roots: Option<BTreeSet<Ident>>,
    pub silent_or_error: bool,
    /// What to show, along with a spinner, while a `silent_or_error`
    /// install has nothing to print.
    pub silent_progress: Option<String>,
    /// Temporary installs have no constraints configuration to check.
    pub skip_constraints_check: bool,
    pub skip_auto_dedupe: bool,
    pub json: bool,
    pub inline_builds: bool,
    pub force: bool,
    /// Changes to the manifests that the install would have made but
    /// isn't allowed to (immutable installs), as listed in the error the
    /// install fails with once it checked the lockfile.
    pub refused_manifest_changes: Option<String>,
    /// The lazy packages to download even if they aren't needed yet
    pub fetch_lazy: crate::lazy::FetchLazy,
}

/// What has to be written for the lockfile on disk to match the one an
/// install came up with. Only `Project::prepare_lockfile` makes them, so
/// the lockfile can't be written without having been checked first.
pub struct LockfileUpdate {
    /// `None` when the lockfile on disk is already the right one.
    contents: Option<String>,
}

/// What a command needs the last install to have put in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallRequest {
    /// The workspaces whose dependencies must be installed; `None` for
    /// all of them.
    pub workspaces: Option<BTreeSet<Ident>>,

    /// Whether their devDependencies must be installed as well.
    pub dev_dependencies: bool,

    /// Whether the install must have gone all the way, with nothing left
    /// for `yarn install` to do or to repair: builds, constraints, linker
    /// artifacts. Commands that only need the packages to be there (lazy
    /// installs) don't ask for it.
    pub complete: bool,
}

impl InstallRequest {
    /// Whether what the install put on disk includes what's asked for.
    fn is_covered_by(&self, install_state: &InstallState) -> bool {
        if self.dev_dependencies && install_state.production {
            return false;
        }

        match (&install_state.installed_workspaces, &self.workspaces) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(installed_workspaces), Some(workspaces)) => workspaces.is_subset(installed_workspaces),
        }
    }
}

/// How the last install compares to an `InstallRequest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallCheck {
    /// It satisfies the request; there's nothing to install.
    Satisfied,

    /// It doesn't, but it was a focused install that can remain one:
    /// installing these workspaces (the ones it covered, plus the ones
    /// the request needs) is enough.
    ExtendFocus(BTreeSet<Ident>),

    /// The whole project has to be installed.
    InstallAll,
}

pub struct Project {
    pub project_cwd: Path,
    pub package_cwd: Path,
    pub shell_cwd: Path,

    pub config: Configuration,
    pub workspaces: Vec<Workspace>,
    pub workspaces_by_ident: BTreeMap<Ident, usize>,
    pub workspaces_by_rel_path: BTreeMap<Path, usize>,

    /// The Cargo workspace of each Cargo island.
    cargo_workspaces: BTreeMap<String, Result<CargoWorkspace, Error>>,

    pub last_modified_at: LastModifiedAt,
    pub install_state: Option<InstallState>,
    pub http_client: std::sync::Arc<HttpClient>,
    pub clone_limiter: std::sync::Arc<tokio::sync::Semaphore>,

    /// Whether an install got far enough to write the lockfile; from this
    /// point on the lockfile describes the manifests the project was loaded from.
    pub lockfile_written: bool,

    /// The runtimes of the project (`.node-version`, `.python-version`)
    pub engines: crate::engines::Engines,

    /// The engines the islands declare in the folders of their workspaces,
    /// which override those of the project in these islands (only the
    /// islands with version files of their own are listed)
    pub island_engines: BTreeMap<String, crate::engines::Engines>,

    /// The version files whose content Yarn can't use
    pub ignored_version_files: Vec<crate::engines::IgnoredVersionFile>,
}

impl Project {
    pub fn find_closest_project(start: Path) -> Result<(Path, Path), Error> {
        let mut p = start.clone();

        let mut closest_pkg = None;
        let mut farthest_pkg = None;

        loop {
            let lock_p
                = p.with_join_str(LOCKFILE_NAME);

            if lock_p.fs_exists() {
                return Ok((p.clone(), closest_pkg.unwrap_or(p)));
            }

            let pkg_p
                = p.with_join_str(MANIFEST_NAME);

            if pkg_p.fs_exists() {
                farthest_pkg = Some(p.clone());

                if closest_pkg.is_none() {
                    closest_pkg = Some(p.clone());
                }
            }

            if let Some(dirname) = p.dirname() {
                p = dirname;
            } else {
                break
            }
        }

        let farthest_pkg = farthest_pkg
            .ok_or(Error::ProjectNotFound(start))?;

        Ok((farthest_pkg, closest_pkg.unwrap()))
    }

    pub async fn new(cwd: Option<Path>) -> Result<Project, Error> {
        let user_cwd
            = Path::home_dir()?;

        let shell_cwd = cwd
            .map(Ok)
            .unwrap_or_else(|| Path::current_dir())?;

        let (project_cwd, package_cwd)
            = Project::find_closest_project(shell_cwd.clone())?;

        let mut last_modified_at
            = LastModifiedAt::new();

        let configuration_context = ConfigurationContext {
            env: std::env::vars().collect(),
            user_cwd: user_cwd.clone(),
            project_cwd: Some(project_cwd.clone()),
            package_cwd: Some(package_cwd.clone()),
        };

        let mut config
            = Configuration::load(&configuration_context, &mut last_modified_at)
                .map_err(|e| Error::ConfigurationParseError(Arc::new(e)))?;

        if config.requires_trust {
            ensure_project_trusted(&project_cwd, ProjectTrustReason::ConfigurationInterpolation).await?;
        }

        if config.settings.enable_migration_mode.value {
            config.settings.enable_global_cache.value = true;
            config.settings.enable_global_cache.source = config.settings.enable_migration_mode.source;

            // The root lockfile keeps the format of the release we migrate
            // from, so we can't persist the lockfile migration settings; we
            // apply them to every command instead (so that the install config
            // hash stays stable between installs).
            if let Some(migration) = LockfileMigration::detect(&config, &project_cwd)? {
                let source
                    = config.settings.enable_migration_mode.source;

                migration.apply(&mut config.settings, source);
            }
        }

        let clone_concurrency
            = config.settings.clone_concurrency.value;

        if clone_concurrency == 0 {
            return Err(Error::InvalidConfigValue("cloneConcurrency".to_string(), "must be >= 1".to_string()));
        }

        let clone_limiter
            = Arc::new(tokio::sync::Semaphore::new(clone_concurrency));

        let root_workspace
            = Workspace::from_root_path(&project_cwd)?;

        let (mut workspaces, crate_folders) = root_workspace
            .workspaces_and_crates().await?;

        // Add root workspace to the beginning
        workspaces.insert(0, root_workspace);

        let LoadedCrates {last_changed_at, cargo_workspaces}
            = load_crates(&project_cwd, &config.settings.unstable_islands, &mut workspaces, &crate_folders)?;

        last_modified_at.update(last_changed_at);

        assign_islands(&config.settings.unstable_islands, &mut workspaces);

        // The package cwd was only looked for among the package.json files
        let package_cwd = workspaces.iter()
            .filter(|workspace| workspace.crate_manifest().is_some() && workspace.path.contains(&shell_cwd) && package_cwd.contains(&workspace.path))
            .map(|workspace| workspace.path.clone())
            .max_by_key(|path| path.as_str().len())
            .unwrap_or(package_cwd);

        let mut workspaces_by_ident
            = BTreeMap::new();
        let mut workspaces_by_rel_path
            = BTreeMap::new();

        for (idx, workspace) in workspaces.iter().enumerate() {
            workspaces_by_ident.insert(workspace.name.clone(), idx);

            workspaces_by_rel_path.insert(workspace.rel_path.clone(), idx);

            last_modified_at.update(workspace.last_changed_at);
        }

        let http_client
            = HttpClient::new(&config)?;

        let (engines, mut ignored_version_files)
            = crate::engines::Engines::load(&project_cwd)?;

        let mut island_engines
            = BTreeMap::new();

        for island_id in config.settings.unstable_islands.keys() {
            let members = workspaces.iter()
                .filter(|workspace| workspace.island.as_ref() == Some(island_id))
                .collect::<Vec<_>>();

            // Crates don't run in Node.js nor Python
            if members.iter().any(|workspace| workspace.ecosystem == EcosystemName::Cargo) {
                continue;
            }

            // The root folder holds the version files of the project
            let workspace_folders = members.iter()
                .filter(|workspace| !workspace.rel_path.is_empty())
                .map(|workspace| workspace.rel_path.clone())
                .collect::<Vec<_>>();

            let (engines, ignored)
                = crate::engines::Engines::load_island(&project_cwd, island_id, &workspace_folders)?;

            ignored_version_files.extend(ignored);

            if !engines.is_empty() {
                island_engines.insert(island_id.clone(), engines);
            }
        }

        Ok(Project {
            shell_cwd: shell_cwd.relative_to(&project_cwd)?,
            package_cwd: package_cwd.relative_to(&project_cwd)?,
            project_cwd,

            config,
            workspaces,
            workspaces_by_ident,
            workspaces_by_rel_path,
            cargo_workspaces,

            last_modified_at,
            install_state: None,
            http_client,
            clone_limiter,

            lockfile_written: false,

            engines,
            island_engines,
            ignored_version_files,
        })
    }

    /// The Cargo workspace made of the crates of an island, unless one of
    /// their manifests is invalid.
    pub fn cargo_workspace(&self, island_id: &str) -> Result<&CargoWorkspace, Error> {
        self.cargo_workspaces.get(island_id)
            .ok_or_else(|| Error::EmptyIsland(island_id.to_string()))?
            .as_ref()
            .map_err(|error| error.clone())
    }

    pub fn manifest_path(&self) -> Path {
        self.project_cwd.with_join_str(MANIFEST_NAME)
    }

    pub fn lockfile_path(&self) -> Path {
        if self.config.settings.enable_migration_mode.value {
            self.migration_path().with_join_str(LOCKFILE_NAME)
        } else {
            self.project_cwd.with_join_str(LOCKFILE_NAME)
        }
    }

    pub fn pnp_path(&self) -> Path {
        self.project_cwd.with_join_str(PNP_CJS_NAME)
    }

    pub fn pnp_data_path(&self) -> Path {
        self.project_cwd.with_join_str(PNP_DATA_NAME)
    }

    pub fn pnp_loader_path(&self) -> Path {
        self.project_cwd.with_join_str(PNP_ESM_NAME)
    }

    pub fn nm_path(&self) -> Path {
        self.project_cwd.with_join_str("node_modules")
    }

    pub fn package_map_path(&self, workspace: Option<&Workspace>) -> Path {
        workspace
            .map(|workspace| workspace.path.with_join_str("node_modules"))
            .unwrap_or_else(|| self.nm_path())
            .with_join_str(PACKAGE_MAP_NAME)
    }

    pub fn ignore_path(&self) -> Path {
        self.project_cwd.with_join_str(".yarn/ignore")
    }

    pub fn versioning_path(&self) -> Path {
        let path
            = &self.config.settings.deferred_version_folder.value;

        self.project_path(path)
    }

    pub fn project_path(&self, path: &Path) -> Path {
        if path.is_relative() {
            self.project_cwd.with_join(path)
        } else {
            path.clone()
        }
    }

    pub fn patch_folder_path(&self) -> Path {
        self.project_path(&self.config.settings.patch_folder.value)
    }

    pub fn migration_path(&self) -> Path {
        self.ignore_path().with_join_str("migration")
    }

    pub fn unplugged_path(&self) -> Path {
        self.project_path(&self.config.settings.pnp_unplugged_folder.value)
    }

    pub fn install_state_path(&self) -> Path {
        self.ignore_path().with_join_str("install")
    }

    pub fn install_lock_path(&self) -> Path {
        self.ignore_path().with_join_str("install.lock")
    }

    /// Keeps the other Yarn processes from installing the project until the
    /// returned lock is dropped (see `install_lock`). The second value tells
    /// whether another process held it first, in which case it probably
    /// installed the project in the meantime.
    pub async fn acquire_install_lock(&self) -> Result<(InstallLock, bool), Error> {
        InstallLock::acquire(self.install_lock_path()).await
    }

    pub fn build_state_path(&self) -> Path {
        self.ignore_path().with_join_str("build")
    }

    pub fn global_cache_path(&self) -> Path {
        self.config.settings.global_folder.value
            .with_join_str("cache")
    }

    pub fn local_cache_path(&self) -> Path {
        self.config.settings.cache_folder.value.clone()
    }

    pub fn preferred_cache_path(&self) -> Path {
        if self.config.settings.enable_global_cache.value {
            self.global_cache_path()
        } else {
            self.local_cache_path()
        }
    }

    pub fn lockfile(&self) -> Result<Lockfile, Error> {
        let lockfile_path
            = self.lockfile_path();

        let mut lockfile
            = self.lockfile_from(&lockfile_path)?;

        if self.config.settings.enable_migration_mode.value {
            let source_lockfile_path
                = self.project_cwd.with_join_str(LOCKFILE_NAME);

            let source_lockfile
                = self.lockfile_from(&source_lockfile_path)?;

            // Only set when the source is the lockfile of another package
            // manager; they fill the gaps of its resolutions
            for (ident, versions) in source_lockfile.preferred_versions {
                lockfile.preferred_versions.entry(ident)
                    .or_default()
                    .extend(versions);
            }

            // The resolutions from the main lockfile take precedence so that
            // migrated installs follow the changes made by the other
            // contributors. They must come with their entries, or with a
            // lockfile version that tells the install to only use them as
            // pins (lockfiles from other Yarn releases don't have usable
            // entries).
            let source_has_entries
                = source_lockfile.metadata.version == lockfile.metadata.version;

            let mut requires_pinning
                = false;

            for (descriptor, locator) in source_lockfile.resolutions {
                if !lockfile.entries.contains_key(&locator) {
                    match source_lockfile.entries.get(&locator) {
                        Some(entry) if source_has_entries => {
                            lockfile.entries.insert(locator.clone(), entry.clone());
                        },

                        _ => {
                            requires_pinning = true;
                        },
                    }
                }

                lockfile.resolutions.insert(descriptor, locator);
            }

            if requires_pinning {
                lockfile.metadata.version = source_lockfile.metadata.version;
            }
        }

        Ok(lockfile)
    }

    fn lockfile_from(&self, lockfile_path: &Path) -> Result<Lockfile, Error> {
        let config
            = &self.config;

        if !lockfile_path.fs_exists() {
            // Projects migrating from another package manager keep the
            // versions it locked
            if let Some(project_cwd) = lockfile_path.dirname() {
                if let Some((foreign_lockfile, ignored_lockfiles)) = find_foreign_lockfile(&project_cwd) {
                    return self.lockfile_from_foreign(&project_cwd, foreign_lockfile, ignored_lockfiles);
                }
            }

            return Ok(Lockfile::new());
        }

        let src = lockfile_path
            .fs_read_text()?;

        if src.is_empty() {
            return Ok(Lockfile::new());
        }

        if is_classic_lockfile(&src) {
            // Migrating the lockfile is a modification like any other, but
            // we prefer to explain why it happens rather than show a diff
            if config.settings.enable_immutable_installs.value {
                return Err(Error::ClassicLockfileImmutableMigration);
            }

            let import
                = import_classic_lockfile(&src, &|ident| http_npm::get_registry_for_ident(config, Some(ident), false))?;

            crate::report::if_active(|report| {
                report.info(format!("Migrating from a Yarn Classic lockfile; {} descriptors will keep the version they were locked to", import.pins.len()));

                for warning in &import.warnings {
                    report.warn(warning.clone());
                }
            });

            return Ok(from_lockfile_import(import));
        }

        if src.starts_with('#') {
            return from_legacy_berry_lockfile(&src);
        }

        let lockfile: Lockfile
            = JsonDocument::hydrate_from_str(&src)
                .map_err(|e| Error::LockfileParseError(e))?;

        Ok(lockfile)
    }

    fn lockfile_from_foreign(&self, project_cwd: &Path, foreign_lockfile: &ForeignLockfile, ignored_lockfiles: Vec<&ForeignLockfile>) -> Result<Lockfile, Error> {
        // Same as for Yarn Classic lockfiles: importing the lockfile is a
        // modification like any other, but we prefer to explain why it
        // happens rather than show a diff
        if self.config.settings.enable_immutable_installs.value {
            return Err(Error::ForeignLockfileImmutableMigration(foreign_lockfile.rel_path.to_string()));
        }

        let lockfile_name
            = DataType::Path.colorize(foreign_lockfile.rel_path);
        let tool_name
            = foreign_lockfile.format.tool_name();

        let src = project_cwd
            .with_join_str(foreign_lockfile.rel_path)
            .fs_read_text()?;

        let registry_for
            = |ident: &Ident| http_npm::get_registry_for_ident(&self.config, Some(ident), false);

        let context = ImportContext::new(
            self.workspaces.iter().map(|workspace| workspace.rel_path.to_file_string()),
            &registry_for,
        );

        let import = match import_foreign_lockfile(foreign_lockfile, &src, &context)? {
            ForeignLockfileImport::Imported(import) => import,

            ForeignLockfileImport::Unreadable(error) => {
                crate::report::if_active(|report| {
                    report.warn(format!("Can't import {} ({}); the dependencies will be resolved again", lockfile_name, error));
                });

                return Ok(Lockfile::new());
            },
        };

        crate::report::if_active(|report| {
            let preferred_count = import.preferred_versions.values()
                .map(|versions| versions.len())
                .sum::<usize>();

            report.info(format!(
                "Migrating from {} ({}); {} descriptors will keep the version they were locked to, and the others will prefer the {} versions it lists",
                tool_name,
                lockfile_name,
                import.pins.len(),
                preferred_count,
            ));

            for ignored_lockfile in ignored_lockfiles {
                report.warn(format!(
                    "{} has been ignored, since {} takes precedence over it",
                    DataType::Path.colorize(ignored_lockfile.rel_path),
                    lockfile_name,
                ));
            }

            for warning in &import.warnings {
                report.warn(warning.clone());
            }

            report.info(format!(
                "{} has been left untouched; delete it once the project doesn't use {} anymore",
                lockfile_name,
                tool_name,
            ));
        });

        Ok(from_lockfile_import(import))
    }

    pub fn import_install_state(&mut self) -> Result<&mut Self, Error> {
        let install_state_path
            = self.install_state_path();

        if !install_state_path.fs_exists() {
            return Err(Error::InstallStateNotFound);
        }

        let src = install_state_path
            .fs_read()?;

        let install_state
            = rkyv::from_bytes::<InstallState, rkyv::rancor::BoxedError>(&src)
                .map_err(|_| Error::InvalidInstallState)?;

        self.install_state
            = Some(install_state);

        Ok(self)
    }

    /// Loads the install state so that `check_install` can be asked about
    /// it; a missing or unreadable one is the same as no install at all.
    pub fn refresh_install_state(&mut self) -> Result<(), Error> {
        match self.import_install_state() {
            Ok(_) => Ok(()),

            Err(Error::InstallStateNotFound | Error::InvalidInstallState) => {
                // Don't use stale install states.
                self.install_state = None;
                Ok(())
            },

            Err(e) => Err(e),
        }
    }

    pub fn attach_install_state(&mut self, install_state: InstallState) -> Result<(), Error> {
        if self.install_state.as_ref().map(|s| *s != install_state).unwrap_or(true) {
            self.write_install_state(&install_state)?;
        }

        self.install_state = Some(install_state);

        Ok(())
    }

    fn write_install_state(&mut self, install_state: &InstallState) -> Result<(), Error> {
        let link_info_path
            = self.install_state_path();

        let contents
            = rkyv::to_bytes::<rkyv::rancor::BoxedError>(install_state)
                .map_err(|_| Error::InvalidInstallState)?
                .to_vec();

        // let re_parsed: InstallState
        //     = serde_json::from_str(&contents)?;

        // if re_parsed != *install_state {
        //     let install_state_formatted = format!("{:#?}", install_state);
        //     let re_parsed_formatted = format!("{:#?}", re_parsed);

        //     Path::from("/tmp/zpm-install-state-before.json")
        //         .fs_write_text(install_state_formatted)?;
        //     Path::from("/tmp/zpm-install-state-after.json")
        //         .fs_write_text(re_parsed_formatted)?;

        //     panic!("The generated install state does not match the original install state. See /tmp/zpm-install-state-{{before,after}}.json for details.");
        // }

        link_info_path
            .fs_create_parent()?
            .fs_change(contents, false)?;

        Ok(())
    }

    /// Compares the lockfile an install came up with to the one on disk,
    /// and fails if they differ while the install isn't allowed to change
    /// it (immutable installs). Nothing is written: the returned update
    /// is what `write_lockfile` later applies.
    ///
    /// Installs call this as soon as the content of their lockfile is
    /// final, so that the ones that get refused leave the project as they
    /// found it.
    pub fn prepare_lockfile(&self, lockfile: &Lockfile) -> Result<LockfileUpdate, Error> {
        // The lockfile is missing on first install; work on the io::Result
        // so that this doesn't build an error
        let current_content
            = std::fs::read(self.lockfile_path().to_path_buf())
                .ok_missing()?;

        let contents
            = format!("{}\n", JsonDocument::to_string_pretty(lockfile)?);

        // Lockfiles checked out on Windows often use CRLF line endings (Git's
        // default); we preserve them rather than reporting them as changes.
        let contents = match &current_content {
            Some(current) if current.windows(2).any(|w| w == b"\r\n") => contents.replace('\n', "\r\n"),
            _ => contents,
        };

        if current_content.as_deref() == Some(contents.as_bytes()) {
            return Ok(LockfileUpdate {contents: None});
        }

        if self.config.settings.enable_immutable_installs.value {
            // The migration lockfile is derived from the main lockfile (which
            // may have been updated by other contributors since it was last
            // written, or may not have been converted yet), so immutable
            // installs are allowed to refresh it as long as they don't add or
            // change any resolution
            let is_allowed_refresh
                = self.config.settings.enable_migration_mode.value && self.is_lockfile_refresh(lockfile)?;

            if !is_allowed_refresh {
                let diff
                    = render_lockfile_diff(current_content.clone(), contents.into_bytes());

                if let Some(diff) = diff {
                    crate::report::if_active(|report| {
                        report.add_log_format("Lockfile changes".to_string(), diff);
                    });
                }

                return Err(match current_content {
                    Some(current_content) => match added_checksums_only(&current_content, lockfile)? {
                        Some(locators) => Error::ImmutableLockfileMissingChecksums {packages: describe_locators(&locators), system: describe_current_system()},
                        None => Error::ImmutableLockfileModification,
                    },

                    None => Error::ImmutableLockfileCreation,
                });
            }
        }

        Ok(LockfileUpdate {contents: Some(contents)})
    }

    /// Writes a manifest generated by the install, which then doesn't count
    /// as a change that another install would have to look at.
    pub fn write_manifest(&mut self, path: &Path, content: &str) -> Result<(), Error> {
        path.fs_change(content, false)?;

        let changed_at = path.fs_metadata()?.modified()?
            .duration_since(UNIX_EPOCH).unwrap()
            .as_nanos();

        self.last_modified_at.update(changed_at);

        Ok(())
    }

    pub fn write_lockfile(&mut self, update: LockfileUpdate) -> Result<(), Error> {
        if let Some(contents) = update.contents {
            // The migration lockfile lives in a folder that may not exist yet
            self.lockfile_path()
                .fs_create_parent()?
                .fs_write(contents)?;
        }

        self.lockfile_written = true;

        Ok(())
    }

    fn is_lockfile_refresh(&self, lockfile: &Lockfile) -> Result<bool, Error> {
        let recorded_lockfile
            = self.lockfile()?;

        // Workspaces are always resolved from the project itself, and
        // builtin patches follow the resolution of the package they patch
        // (other Yarn releases also record them in a different format)
        let is_refresh = lockfile.resolutions.iter()
            .filter(|(_, locator)| !locator.reference.is_workspace_reference())
            .filter(|(descriptor, _)| !matches!(&descriptor.range, Range::Patch(params) if params.path == "<builtin>"))
            .all(|(descriptor, locator)| recorded_lockfile.resolutions.get(descriptor) == Some(locator));

        Ok(is_refresh)
    }

    pub fn package_cache(&self) -> Result<CompositeCache, Error> {
        let global_cache_path
            = self.global_cache_path();
        let local_cache_path
            = self.local_cache_path();

        global_cache_path.fs_create_dir_all()?;

        if !self.config.settings.enable_global_cache.value {
            if !self.config.settings.enable_immutable_cache.value {
                local_cache_path.fs_create_dir_all()?;
            } else if !local_cache_path.fs_exists() {
                return Err(Error::MissingCacheFolder(local_cache_path));
            }
        }

        let compression_algorithm
            = self.config.settings.compression_level.value;

        let enable_global_cache
            = self.config.settings.enable_global_cache.value;
        let enable_mirror
            = self.config.settings.enable_mirror.value;

        let enable_immutable_cache
            = self.config.settings.enable_immutable_cache.value;

        // We only prune the local cache when it lives in the folder Yarn picks by
        // default; a custom cacheFolder may be shared or contain unrelated files.
        let cleanable_local_cache
            = self.config.settings.enable_local_cache_cleanup.value
                && matches!(self.config.settings.cache_folder.source, Source::Default);

        let name_suffix = match compression_algorithm {
            Some(zpm_formats::CompressionAlgorithm::Deflate(_)) => format!("-d{}", compression_algorithm.unwrap().to_file_string()),
            None => "".to_string(),
        };

        let global_cache = (enable_global_cache || enable_mirror)
            .then(|| DiskCache::new(global_cache_path, name_suffix.clone(), enable_immutable_cache, false));

        let local_cache = (!enable_global_cache)
            .then(|| DiskCache::new(local_cache_path, name_suffix, enable_immutable_cache, cleanable_local_cache));

        Ok(CompositeCache::new(
            compression_algorithm,
            global_cache,
            local_cache,
        ))
    }

    pub fn package_json_workspaces(&self) -> impl Iterator<Item = &Workspace> {
        self.workspaces.iter()
            .filter(|workspace| workspace.package_json().is_some())
    }

    pub fn root_workspace(&self) -> &Workspace {
        &self.workspaces[0]
    }

    /// The package.json at the root of the project, which every project
    /// has.
    pub fn root_manifest(&self) -> &Manifest {
        self.root_workspace().package_json()
            .expect("Assertion failed: The root workspace should be a package")
    }

    pub fn root_workspace_mut(&mut self) -> &mut Workspace {
        &mut self.workspaces[0]
    }

    pub fn active_package(&self) -> Result<Locator, Error> {
        let install_state
            = self.install_state.as_ref()
                .ok_or(Error::InstallStateNotFound)?;

        let Some(active_package) = install_state.packages_by_location.get(&self.package_cwd) else {
            let is_workspace
                = self.try_workspace_by_rel_path(&self.package_cwd)?
                    .is_some();

            return Err(if is_workspace {
                Error::WorkspaceNotInstalled
            } else {
                Error::ActivePackageNotFound
            });
        };

        Ok(active_package.clone())
    }

    fn active_workspace_locator(&self) -> Result<Locator, Error> {
        let active_package = if self.install_state.is_some() {
            self.active_package()?
        } else {
            self.workspaces.iter().find(|w| w.rel_path == self.package_cwd)
                .ok_or(Error::ActivePackageNotWorkspace)?
                .locator()
        };

        let Reference::WorkspaceIdent(_) = &active_package.reference else {
            return Err(Error::ActivePackageNotWorkspace);
        };

        Ok(active_package)
    }

    pub fn active_workspace_idx(&self) -> Result<usize, Error> {
        let active_package = self.active_workspace_locator()?;

        let Reference::WorkspaceIdent(params) = &active_package.reference else {
            return Err(Error::ActivePackageNotWorkspace);
        };

        let &idx = self.workspaces_by_ident.get(&params.ident)
            .ok_or_else(|| Error::WorkspaceNotFound(params.ident.clone()))?;

        Ok(idx)
    }

    pub fn active_workspace(&self) -> Result<&Workspace, Error> {
        let idx
            = self.active_workspace_idx()?;

        Ok(&self.workspaces[idx])
    }

    pub fn active_workspace_mut(&mut self) -> Result<&mut Workspace, Error> {
        let idx
            = self.active_workspace_idx()?;

        Ok(&mut self.workspaces[idx])
    }

    /// The workspace that the npm package of this name would be; the crates
    /// aren't any.
    pub fn try_package_workspace_by_ident(&self, ident: &Ident) -> Option<&Workspace> {
        self.workspace_by_ident(ident).ok()
            .filter(|workspace| workspace.package_json().is_some())
    }

    pub fn workspace_by_ident(&self, ident: &Ident) -> Result<&Workspace, Error> {
        let idx = self.workspaces_by_ident.get(ident)
            .ok_or_else(|| Error::WorkspaceNotFound(ident.clone()))?;

        Ok(&self.workspaces[*idx])
    }

    /// Rewrites workspace locators to their path form
    /// (`name@workspace:packages/foo`) so same-ident workspaces are
    /// distinguishable. Non-workspace locators pass through.
    pub fn displayable_locator(&self, locator: &Locator) -> Locator {
        match &locator.reference {
            Reference::WorkspaceIdent(params) => {
                self.workspaces_by_ident.get(&params.ident)
                    .map(|&idx| self.workspaces[idx].locator_path())
                    .unwrap_or_else(|| locator.clone())
            },

            _ => locator.clone(),
        }
    }

    pub fn try_workspace_by_locator(&self, locator: &Locator) -> Result<Option<&Workspace>, Error> {
        match &locator.reference {
            Reference::WorkspaceIdent(params) => {
                Ok(Some(self.workspace_by_ident(&params.ident)?))
            },

            Reference::WorkspacePath(params) => {
                Ok(Some(self.workspace_by_rel_path(&params.path)?))
            },

            _ => {
                Ok(None)
            },
        }
    }

    pub fn workspace_by_locator(&self, locator: &Locator) -> Result<&Workspace, Error> {
        self.try_workspace_by_locator(locator)?
            .ok_or(Error::WorkspaceNotFound(locator.ident.clone()))
    }

    pub fn try_workspace_by_descriptor(&self, descriptor: &Descriptor) -> Result<Option<&Workspace>, Error> {
        self.workspace_set().try_by_descriptor(descriptor, self.config.settings.enable_transparent_workspaces.value, |workspace| workspace.package_json())
    }

    /// The workspaces of the project, without anything else from it.
    pub fn workspace_set(&self) -> WorkspaceSet<'_> {
        WorkspaceSet {
            workspaces: &self.workspaces,
            by_ident: &self.workspaces_by_ident,
            by_rel_path: &self.workspaces_by_rel_path,
        }
    }

    pub fn try_workspace_by_rel_path(&self, rel_path: &Path) -> Result<Option<&Workspace>, Error> {
        let workspace
            = self.workspaces_by_rel_path.get(rel_path)
                .map(|idx| &self.workspaces[*idx]);

        Ok(workspace)
    }

    /// Makes sure that the workspaces only depend on the workspaces of their
    /// own format: a package can't depend on a crate, which is only
    /// installed for the other crates (and the other way around). It's for
    /// the installs to report, so that the commands editing the manifests
    /// can still fix them.
    fn check_workspace_dependencies(&self) -> Result<(), Error> {
        for workspace in &self.workspaces {
            for dependency in self.dependencies_on_workspaces(workspace) {
                let Some(declared) = dependency.declared else {
                    continue;
                };

                if dependency.workspace.manifest_kind() != workspace.manifest_kind() {
                    return Err(Error::CrossFormatDependency {
                        workspace: workspace.name.clone(),
                        descriptor: declared.descriptor,
                        kind: dependency.workspace.manifest_kind(),
                    });
                }
            }
        }

        Ok(())
    }

    /// The dependencies of a workspace on the other workspaces of the
    /// project: those leading to one, and those named after one of the same
    /// format (a `package.json` never depends on a crate, whatever their
    /// names).
    pub fn dependencies_on_workspaces<'a>(&'a self, workspace: &'a Workspace) -> Vec<WorkspaceDependency<'a>> {
        let kind
            = workspace.manifest_kind();

        let named = |ident: &Ident| self.workspace_by_ident(ident).ok()
            .filter(|target| target.manifest_kind() == kind);

        let dependencies = workspace.manifest.dependencies().into_iter().filter_map(|declared| {
            let target = self.try_workspace_by_descriptor(&declared.descriptor).ok().flatten()
                .or_else(|| named(&declared.descriptor.ident))?;

            Some(WorkspaceDependency {workspace: target, declared: Some(declared)})
        });

        let peer_dependencies = workspace.manifest.peer_dependencies().into_iter()
            .filter_map(|(ident, _)| Some(WorkspaceDependency {workspace: named(&ident)?, declared: None}));

        dependencies.chain(peer_dependencies).collect()
    }

    pub fn workspace_by_rel_path(&self, rel_path: &Path) -> Result<&Workspace, Error> {
        self.try_workspace_by_rel_path(rel_path)?
            .ok_or(Error::WorkspacePathNotFound(rel_path.clone()))
    }

    pub fn workspace_dependency_closure(&self, roots: impl IntoIterator<Item = Ident>, include_dev_dependencies: bool) -> Result<BTreeSet<Ident>, Error> {
        let mut processed_queue
            = BTreeSet::new();

        let mut process_queue
            = roots.into_iter().collect::<Vec<_>>();

        while let Some(ident) = process_queue.pop() {
            if !processed_queue.insert(ident.clone()) {
                continue;
            }

            for dependency in self.dependencies_on_workspaces(self.workspace_by_ident(&ident)?) {
                let Some(declared) = &dependency.declared else {
                    continue;
                };

                let is_relevant = match declared.kind {
                    DependencyKind::Regular | DependencyKind::Optional => true,
                    DependencyKind::Dev => include_dev_dependencies,
                };

                // The ranges only named after a workspace get their package
                // from elsewhere
                if is_relevant && self.try_workspace_by_descriptor(&declared.descriptor)?.is_some() {
                    process_queue.push(dependency.workspace.name.clone());
                }
            }
        }

        Ok(processed_queue)
    }

    /// Returns the dependencies of each workspace the way installs resolve
    /// them, ie. after the workspace profiles, catalogs, overrides, and the
    /// likes have all been applied.
    pub fn workspace_dependencies(&self) -> BTreeMap<Ident, Result<BTreeMap<Ident, Descriptor>, Error>> {
        let context
            = InstallContext::default()
                .with_project(Some(self));

        self.workspace_dependencies_with(&context)
    }

    pub fn workspace_dependencies_with(&self, context: &InstallContext<'_>) -> BTreeMap<Ident, Result<BTreeMap<Ident, Descriptor>, Error>> {
        self.workspaces.iter()
            .map(|workspace| {
                let dependencies
                    = resolve_locator_ident(context, &workspace.locator(), &WorkspaceIdentReference {ident: workspace.name.clone()})
                        .map(|result| result.resolution.dependencies);

                (workspace.name.clone(), dependencies)
            })
            .collect()
    }

    pub fn try_workspace_by_file_path(&self, rel_path: &Path) -> Result<Option<&Workspace>, Error> {
        let workspace
            = self.workspaces.iter()
                .find(|w| w.rel_path.contains(rel_path));

        Ok(workspace)
    }

    pub fn try_closest_workspace_by_rel_path(&self, rel_path: &Path) -> Option<&Workspace> {
        for candidate_path in rel_path.iter_path().rev() {
            if let Some(workspace) = self.try_workspace_by_rel_path(&candidate_path).ok().flatten() {
                return Some(workspace);
            }
        }

        None
    }

    /// Whether an island resolves and links the dependencies of the
    /// workspace, instead of the project.
    pub fn is_island_workspace(&self, workspace: &Workspace) -> bool {
        workspace.island.is_some()
    }

    /// The dependencies the manifests of the workspaces of the given
    /// ecosystems declare. Those a file declares for several workspaces (the
    /// ones the crates inherit from the root manifest, say) are only listed
    /// once.
    pub fn list_declarations(&self, ecosystems: &BTreeSet<EcosystemName>) -> Result<Vec<Declaration>, Error> {
        let mut declarations
            = Vec::new();
        let mut listed
            = BTreeSet::new();

        for workspace in &self.workspaces {
            if !ecosystems.contains(&workspace.ecosystem) {
                continue;
            }

            for declaration in workspace.manifest.declarations(self, workspace)? {
                if listed.insert((declaration.file_path.clone(), declaration.field_path.clone(), declaration.scope.clone())) {
                    declarations.push(declaration);
                }
            }
        }

        Ok(declarations)
    }

    /// The ecosystem of an island: the one its linker installs.
    pub fn island_ecosystem(&self, island_id: &str) -> Option<EcosystemName> {
        self.config.settings.unstable_islands.get(island_id)
            .map(|island| linker::island_linker_ecosystem(island.linker.value))
    }

    /// What the dependencies of a workspace are about: its ecosystem, and
    /// the island installing it if any.
    pub fn dependency_scope(&self, workspace: &Workspace) -> DependencyScope {
        DependencyScope {
            ecosystem: workspace.ecosystem,
            islands: workspace.island.iter().cloned().collect(),
        }
    }

    /// The ecosystems the commands working on several workspaces apply to:
    /// those requested by the user, or else the one of the workspace the
    /// command is run from.
    pub fn select_ecosystems(&self, requested: &[EcosystemOption]) -> BTreeSet<EcosystemName> {
        if !requested.is_empty() {
            return requested.iter().map(|option| option.0).collect();
        }

        let current_workspace = self.try_closest_workspace_by_rel_path(&self.package_cwd)
            .unwrap_or_else(|| self.root_workspace());

        BTreeSet::from([current_workspace.ecosystem])
    }

    pub fn try_island_by_rel_path(&self, rel_path: &Path, linker: IslandLinker) -> Option<&Workspace> {
        let workspace
            = self.try_closest_workspace_by_rel_path(rel_path)?;

        workspace.island.as_ref()
            .and_then(|island_id| self.config.settings.unstable_islands.get(island_id))
            .is_some_and(|island| island.linker.value == linker)
            .then_some(workspace)
    }

    /// The tree to read an installed package from when all we have is its
    /// locator (cf `InstallState::resolution_trees`).
    ///
    /// A workspace is read from the tree it gets its dependencies from. Any
    /// other package is read from the tree of the workspace its location
    /// belongs to: a package installed by several islands only has one
    /// location recorded, and what we return for it must be consistent
    /// with the copy that location points to.
    pub fn package_resolution_tree(&self, locator: &Locator) -> Result<&ResolutionTree, Error> {
        let install_state = self.install_state.as_ref()
            .ok_or(Error::InstallStateNotFound)?;

        let owner = match self.try_workspace_by_locator(&locator.physical_locator())? {
            Some(workspace) => Some(workspace),

            None => install_state.locations_by_package.get(locator)
                .and_then(|location| self.try_closest_workspace_by_rel_path(location)),
        };

        let preferred_tree
            = owner.map(|workspace| install_state.workspace_resolution_tree(&workspace.name));

        let tree = preferred_tree.into_iter()
            .chain(install_state.resolution_trees())
            .find(|tree| tree.locator_resolutions.contains_key(locator))
            .unwrap_or(&install_state.resolution_tree);

        Ok(tree)
    }

    pub fn package_location(&self, locator: &Locator) -> Result<&Path, Error> {
        if let Some(locator_workspace) = self.try_workspace_by_locator(locator)? {
            return Ok(&locator_workspace.path);
        }

        let install_state = self.install_state.as_ref()
            .ok_or(Error::InstallStateNotFound)?;

        let package_location = install_state.locations_by_package.get(locator)
            .unwrap_or_else(|| panic!("Expected {} to have a package location", locator.to_print_string()));

        Ok(package_location)
    }

    fn package_binaries_at(&self, locator: &Locator, package_location: &Path) -> Result<BTreeMap<String, Binary>, Error> {
        // Link dependencies never have any package.json, so we mustn't even try to read them.
        if locator.reference.is_link() {
            return Ok(BTreeMap::new());
        }

        let install_state = self.install_state.as_ref()
            .ok_or(Error::InstallStateNotFound)?;

        let content_flags = install_state.content_flags.get(&locator.physical_locator())
            .unwrap_or_else(|| panic!("Expected {} to have content flags", locator.to_print_string()));

        let binaries = content_flags.binaries.iter()
            .map(|(name, binary)| {
                let binary = match binary {
                    content_flags::Binary::Node(path) => {
                        Binary::new_path(self, package_location.with_join(path))
                    },

                    content_flags::Binary::Python {module, object} => {
                        Binary::new_python(
                            name.clone(),
                            self.project_cwd.with_join(package_location),
                            module.clone(),
                            object.clone(),
                        )
                    },
                };

                (name.clone(), binary)
            })
            .collect();

        Ok(binaries)
    }

    pub fn package_self_binaries(&self, locator: &Locator) -> Result<BTreeMap<String, Binary>, Error> {
        let install_state = self.install_state.as_ref()
            .ok_or(Error::InstallStateNotFound)?;

        let package_location = install_state.locations_by_package.get(locator)
            .unwrap_or_else(|| panic!("Expected {} to have a package location", locator.to_print_string()));

        self.package_binaries_at(locator, package_location)
    }

    pub fn is_lockfile_fresh(&self) -> Result<bool, Error> {
        if self.config.settings.enable_hardened_mode.value {
            return Ok(false);
        }

        if self.install_state.as_ref().and_then(|install_state| install_state.install_config_hash.as_ref()) != Some(&self.install_config_hash()) {
            return Ok(false);
        }

        if !self.config.settings.unstable_islands.is_empty() {
            return Ok(false);
        }

        if self.workspaces.iter().any(|workspace| workspace.package_json().is_some_and(|manifest| !manifest.resolutions.is_empty())) {
            return Ok(false);
        }

        let lockfile
            = self.lockfile()?;

        if lockfile.metadata.version != LockfileMetadata::new().version {
            return Ok(false);
        }

        if !lockfile.islands.is_empty() {
            return Ok(false);
        }

        let mut used_resolutions
            = BTreeMap::<Descriptor, Locator>::new();

        let mut used_entries
            = BTreeSet::<Locator>::new();

        let mut process_queue
            = self.workspaces.iter()
                .map(|workspace| workspace.locator())
                .collect::<Vec<_>>();

        let mut processed_queue
            = BTreeSet::new();

        while let Some(locator) = process_queue.pop() {
            if !processed_queue.insert(locator.clone()) {
                continue;
            }

            let dependency_descriptors
                = if let Some(workspace) = self.try_workspace_by_locator(&locator)? {
                    // The projects with islands don't get there, so all the
                    // workspaces are packages
                    let Some(manifest) = workspace.package_json() else {
                        return Ok(false);
                    };

                    // The engines of the project are dependencies of its
                    // root workspace (unless it declares them itself)
                    let engines = match workspace.rel_path == self.root_workspace().rel_path {
                        true => self.engines.descriptors(),
                        false => vec![],
                    };

                    let engines = engines.into_iter()
                        .filter(|descriptor| manifest.iter_hard_dependencies().all(|dependency| dependency.ident != &descriptor.ident));

                    manifest.remote.dependencies.values()
                        .chain(manifest.remote.optional_dependencies.values())
                        .chain(manifest.dev_dependencies.values())
                        .cloned()
                        .chain(engines)
                        .collect::<Vec<_>>()
                } else {
                    let Some(entry) = lockfile.entries.get(&locator) else {
                        return Ok(false);
                    };

                    if entry.resolution.locator != locator {
                        return Ok(false);
                    }

                    used_entries.insert(locator.clone());

                    entry.resolution.dependencies.values()
                        .chain(entry.resolution.variants.iter())
                        .cloned()
                        .collect::<Vec<_>>()
                };

            for mut descriptor in dependency_descriptors {
                // Installs resolve normalized descriptors, so the workspace
                // lookup has to happen on the normalized form as well: plain
                // semver ranges only match a workspace once they became
                // registry ranges (and workspaces aren't in the lockfile).
                // The projects with islands don't get there, so the ranges
                // of the workspaces are all for npm.
                descriptor.range
                    = EcosystemName::of_dependent(&locator).qualify_range(&descriptor.ident, &descriptor.range)?;

                if let Some(workspace) = self.try_workspace_by_descriptor(&descriptor)? {
                    process_queue.push(workspace.locator());
                    continue;
                }

                let range_details
                    = descriptor.range.details();

                if range_details.transient_resolution
                    || range_details.fetch_before_resolve
                    || matches!(descriptor.range, Range::Catalog(_))
                {
                    return Ok(false);
                }

                let Some(dependency_locator) = lockfile.resolutions.get(&descriptor) else {
                    return Ok(false);
                };

                let Some(entry) = lockfile.entries.get(dependency_locator) else {
                    return Ok(false);
                };

                if entry.resolution.locator != *dependency_locator {
                    return Ok(false);
                }

                used_resolutions.insert(descriptor, dependency_locator.clone());
                used_entries.insert(dependency_locator.clone());
                process_queue.push(dependency_locator.clone());
            }
        }

        if lockfile.resolutions != used_resolutions {
            return Ok(false);
        }

        if lockfile.entries.keys().cloned().collect::<BTreeSet<_>>() != used_entries {
            return Ok(false);
        }

        // If we can't compute the project section the install won't go
        // well either, but it'll be in a better position to report it.
        let resolutions
            = lockfile.entries.values()
                .chain(lockfile.transient_entries.values())
                .map(|entry| &entry.resolution);

        let Ok(project_section) = LockfileProject::from_project(self, resolutions) else {
            return Ok(false);
        };

        if lockfile.project != project_section {
            return Ok(false);
        }

        Ok(true)
    }

    pub(crate) fn install_config_hash(&self) -> Hash64 {
        let mut writer
            = Hash64Writer::new();

        // The binary version participates so that an upgraded Yarn
        // always runs one full install: builtin patches, linker
        // layouts, and install fix-ups can all change across releases
        // in ways the other freshness checks can't see.
        writer.update(get_bin_version().as_bytes());

        // The system decides which variants of the packages get installed,
        // and a same folder can be shared between different ones (think of
        // a project mounted into an Alpine container).
        writer.update(System::current().to_file_string().as_bytes());

        // The engines are declared by files rather than by the manifests, so
        // nothing else would notice that they changed
        let island_engines = self.island_engines.iter()
            .flat_map(|(island_id, engines)| [(Some(island_id), &engines.node), (Some(island_id), &engines.python)]);

        for (island_id, range) in [(None, &self.engines.node), (None, &self.engines.python)].into_iter().chain(island_engines) {
            writer.update(island_id.map(|island_id| island_id.as_str()).unwrap_or_default().as_bytes());
            writer.update(range.as_ref().map(|range| range.to_file_string()).unwrap_or_default().as_bytes());
            writer.update(b"\0");
        }

        let mut settings
            = serde_json::to_value(&self.config.settings)
                .expect("configuration settings should always be serializable");

        // Settings marked with `"affectsInstall": false` in the schema only
        // validate an install or shape the output, so they can't change
        // what gets installed. Hashing them would make every `--immutable`
        // install (which forces enableImmutableInstalls) invalidate the
        // next lazy install.
        if let Some(settings) = settings.as_object_mut() {
            for key in Settings::install_insensitive_setting_names() {
                settings.remove(*key);
            }
        }

        writer.update(serde_json::to_vec(&settings)
            .expect("configuration settings should always be serializable"));

        writer.finalize()
    }

    /// The "quick pass" behind the up-to-date fast path: re-derives
    /// the content hashes feeding transient resolutions (`file:`
    /// tarballs and folders, `exec:` scripts, patch files, portal
    /// manifests) and compares them with the locators recorded by the
    /// previous install. Registry-backed ranges (including `npm:`
    /// aliases) are immutable and never checked, so this costs nothing
    /// for projects without local sources. Returns `false` when
    /// anything changed - the regular install then redoes the work for
    /// real - or when a hash can't be re-derived cheaply.
    fn transient_resolutions_unchanged(&self, install_state: &InstallState) -> Result<bool, Error> {
        fn resolve_local_path(context_directory: &Path, raw_path: &str) -> Result<Path, Error> {
            let path = Path::try_from(raw_path)?;

            Ok(if path.is_absolute() {
                path
            } else {
                context_directory.with_join(&path)
            })
        }

        let mut cache_packer
            = None;

        for (descriptor, locator) in &install_state.descriptor_to_locator {
            let range = descriptor.range.physical_range().unqualified_range();

            if !matches!(range, Range::Tarball(_) | Range::Folder(_) | Range::Exec(_) | Range::Patch(_) | Range::Portal(_)) {
                continue;
            }

            if let Range::Patch(params) = range {
                // Builtin patches ship with the binary; nothing on
                // disk to watch.
                if params.path == "<builtin>" {
                    continue;
                }

                // A patch over another transient package would need
                // its inner source re-derived through the parent
                // chain; too exotic to bother, never skip.
                if matches!(
                    params.inner.0.range.physical_range(),
                    Range::Tarball(_) | Range::Folder(_) | Range::Exec(_) | Range::Portal(_),
                ) {
                    return Ok(false);
                }
            }

            // Relative paths hang from the parent package. Workspace
            // parents are mutable and re-derivable; zip-backed parents
            // are immutable snapshots whose inner files can't change
            // under us; disk-backed parents (portals, links) are
            // mutable but can't be verified from here.
            let context_directory = match &descriptor.parent {
                Some(parent) => {
                    let physical = parent.physical_locator();

                    match self.try_workspace_by_locator(&physical)? {
                        Some(workspace) => workspace.path.clone(),

                        None => {
                            let parent_reference = physical.reference.physical_reference();

                            if parent_reference.is_portal() || parent_reference.is_link() {
                                return Ok(false);
                            }

                            continue;
                        },
                    }
                },

                None => self.project_cwd.clone(),
            };

            let unchanged = match (range, locator.reference.physical_reference().unqualified_reference()) {
                (Range::Tarball(_), Reference::Tarball(reference_params)) => {
                    let tarball_path
                        = resolve_local_path(&context_directory, &reference_params.path)?;

                    match tarball_path.fs_read() {
                        Ok(data) => reference_params.hash == Some(Hash64::from_data(data)),
                        Err(_) => false,
                    }
                },

                (Range::Exec(_), Reference::Exec(reference_params)) => {
                    let script_path
                        = resolve_local_path(&context_directory, &reference_params.path)?;

                    match script_path.fs_read() {
                        Ok(data) => {
                            reference_params.hash
                                == Some(crate::resolvers::exec::compute_exec_script_hash(&data))
                        },
                        Err(_) => false,
                    }
                },

                (Range::Folder(_), Reference::Folder(reference_params)) => {
                    let folder_path
                        = resolve_local_path(&context_directory, &reference_params.path)?;

                    let packer = match &cache_packer {
                        Some(packer) => packer,
                        None => cache_packer.insert(self.package_cache()?.packer()),
                    };

                    // Mirrors `resolvers::folder::compute_folder_hash`.
                    let hash = zpm_formats::entries_from_folder(&folder_path)
                        .map_err(Error::from)
                        .and_then(|entries| {
                            entries
                                .into_iter()
                                .prepare_npm_entries(&descriptor.ident.nm_subdir())
                                .map_err(Error::from)
                        })
                        .and_then(|entries| packer.pack(entries).map_err(Error::from))
                        .map(|archive| {
                            let mut writer = Hash64Writer::new();
                            writer.update(b"file-folder-v2");
                            writer.update(archive);

                            writer.finalize()
                        });

                    match hash {
                        Ok(hash) => reference_params.hash == Some(hash),
                        Err(_) => false,
                    }
                },

                (Range::Portal(_), Reference::Portal(reference_params)) => {
                    let manifest_path = resolve_local_path(&context_directory, &reference_params.path)?
                        .with_join_str(MANIFEST_NAME);

                    match manifest_path.fs_read_text() {
                        Ok(manifest_text) => {
                            reference_params.hash
                                == Some(crate::resolvers::portal::compute_portal_manifest_hash(&manifest_text))
                        },
                        Err(_) => false,
                    }
                },

                (Range::Patch(_), Reference::Patch(reference_params)) => {
                    // Path handling mirrors the patch fetcher: `~/` is
                    // project-relative, anything else resolves against
                    // the parent.
                    let patch_path = match reference_params.path.as_str() {
                        path if path.starts_with("~/") => self.project_cwd.with_join_str(&path[2..]),
                        path => resolve_local_path(&context_directory, path)?,
                    };

                    match patch_path.fs_read_text() {
                        Ok(patch_content) => {
                            reference_params.checksum
                                == Some(crate::fetchers::patch::compute_patch_checksum(&patch_content))
                        },
                        Err(_) => false,
                    }
                },

                // The recorded locator doesn't match the range shape;
                // never skip on inconsistent state.
                _ => false,
            };

            if !unchanged {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Modification time of the lockfile (in migration mode, the most
    /// recent of the migration and main lockfiles), in nanoseconds since
    /// the epoch; `None` when the lockfile doesn't exist.
    pub fn lockfile_changed_at(&self) -> Result<Option<u128>, Error> {
        let Some(changed_at) = Project::file_changed_at(&self.lockfile_path())? else {
            return Ok(None);
        };

        // Migrated installs also read the main lockfile, so the install must
        // be considered stale when it changes (for example after a pull)
        if self.config.settings.enable_migration_mode.value {
            let mut source_changed_at
                = Project::file_changed_at(&self.project_cwd.with_join_str(LOCKFILE_NAME))?;

            // Or the lockfile of the package manager the project migrates from
            if source_changed_at.is_none() {
                if let Some((foreign_lockfile, _)) = find_foreign_lockfile(&self.project_cwd) {
                    source_changed_at = Project::file_changed_at(&self.project_cwd.with_join_str(foreign_lockfile.rel_path))?;
                }
            }

            return Ok(Some(changed_at.max(source_changed_at.unwrap_or(0))));
        }

        Ok(Some(changed_at))
    }

    fn file_changed_at(path: &Path) -> Result<Option<u128>, Error> {
        let metadata = match path.fs_metadata() {
            Ok(metadata) => metadata,
            Err(err) => return match err.io_kind() {
                Some(ErrorKind::NotFound) | Some(ErrorKind::NotADirectory) => Ok(None),
                _ => Err(err.into()),
            },
        };

        Ok(Some(metadata.modified()?
            .duration_since(UNIX_EPOCH).unwrap()
            .as_nanos()))
    }

    /// Tells whether the last install (as recorded by the install state,
    /// see `refresh_install_state`) satisfies a request, and how much has
    /// to be installed when it doesn't.
    ///
    /// Every decision to skip an install or to narrow it is taken here,
    /// from the request alone: `yarn install` asks for the whole project
    /// and a complete install, lazy installs for the workspaces of the
    /// command they precede. Anything that makes an install worth less
    /// than another one belongs here, where no caller can overlook it.
    ///
    /// Lazy installs ask before every script, so what doesn't depend on
    /// `request.complete` must remain a handful of `stat` calls.
    /// Whether a file that the last install read outside the workspaces
    /// changed or disappeared since then (cf `InstallState::watched_manifests`).
    fn has_watched_manifest_changed(&self, install_state: &InstallState) -> bool {
        install_state.watched_manifests.iter().any(|(rel_path, installed_modified_at)| {
            crate::install::modified_at(&self.project_cwd.with_join(rel_path)) != Some(*installed_modified_at)
        })
    }

    pub fn check_install(&self, request: &InstallRequest) -> Result<InstallCheck, Error> {
        let Some(install_state) = &self.install_state else {
            return Ok(InstallCheck::InstallAll);
        };

        let cache_exists
            = self.preferred_cache_path().fs_exists();

        // Did the install cover what's requested, and is the project still
        // what it installed: same manifests and configuration files, same
        // settings, same lockfile (which can change without anything else
        // changing: think `git pull`), packages still in the cache?
        let is_satisfied = request.is_covered_by(install_state)
            && cache_exists
            && !self.last_modified_at.has_changed_since(install_state.last_installed_at)
            && !self.has_watched_manifest_changed(install_state)
            && install_state.lockfile_changed_at == self.lockfile_changed_at()?
            && install_state.install_config_hash.as_ref() == Some(&self.install_config_hash())
            && (!request.complete || self.is_install_complete(install_state)?);

        if is_satisfied {
            return Ok(InstallCheck::Satisfied);
        }

        // A focused install only resolved part of the project. As long as
        // the lockfile doesn't need to change, the next one can do the same
        // and add the requested workspaces to those it already covered.
        if let (Some(installed_workspaces), Some(workspaces)) = (&install_state.installed_workspaces, &request.workspaces) {
            if cache_exists && self.is_lockfile_fresh()? {
                let roots = installed_workspaces.iter()
                    .chain(workspaces.iter())
                    .cloned();

                return Ok(InstallCheck::ExtendFocus(self.workspace_dependency_closure(roots, request.dev_dependencies)?));
            }
        }

        Ok(InstallCheck::InstallAll)
    }

    /// The part of `check_install` that only `yarn install` cares about:
    /// whether a full install would find something left to do or to
    /// repair. Anything uncertain counts as something to do.
    fn is_install_complete(&self, install_state: &InstallState) -> Result<bool, Error> {
        // Builds or constraints didn't go through (or didn't run at all);
        // only another install can tell whether they now do.
        if !install_state.complete {
            return Ok(false);
        }

        // Full installs always leave a lockfile behind them.
        if install_state.lockfile_changed_at.is_none() {
            return Ok(false);
        }

        // Explicit dedupe commands may have checked without changing anything,
        // or only deduplicated selected patterns. Don't treat such a graph as
        // current when a full install would still automatically deduplicate it.
        if self.config.settings.enable_auto_dedupe.value
            && !crate::dedupe::prepare_highest_dedupe(install_state, &[]).is_empty()
        {
            return Ok(false);
        }

        // Islands are covered by the same checks as the rest of the project
        // (manifests, configuration, lockfile); we only need to make sure
        // that their venvs haven't been removed, and that the files Cargo
        // reads are still those the install wrote.
        let venvs_missing = self.workspaces.iter()
            .filter(|workspace| self.try_island_by_rel_path(&workspace.rel_path, IslandLinker::Venv).is_some())
            .any(|workspace| !workspace.path.with_join_str(".venv/bin/python").fs_exists());

        if venvs_missing || !crate::linker::cargo::are_islands_installed(self) {
            return Ok(false);
        }

        let linker_artifact = match self.config.settings.node_linker.value {
            zpm_config::NodeLinker::Pnp
                => self.pnp_path(),
            zpm_config::NodeLinker::NodeModules | zpm_config::NodeLinker::Pnpm
                => self.package_map_path(None),
        };

        if !linker_artifact.fs_exists() {
            return Ok(false);
        }

        // Both node_modules linkers create this folder for every workspace.
        // A missing one needs relinking; damage inside it still needs --force.
        // The node-modules linker leaves the workspaces of the islands to
        // them though, and the venv islands don't create any such folder.
        if matches!(self.config.settings.node_linker.value, zpm_config::NodeLinker::NodeModules | zpm_config::NodeLinker::Pnpm) {
            let all_workspace_trees_present = self.package_json_workspaces()
                .filter(|workspace| {
                    self.config.settings.node_linker.value != zpm_config::NodeLinker::NodeModules
                        || self.try_island_by_rel_path(&workspace.rel_path, IslandLinker::Venv).is_none()
                })
                .all(|workspace| workspace.path.with_join_str("node_modules").fs_exists());

            if !all_workspace_trees_present {
                return Ok(false);
            }
        }

        // PnP installs materialize some packages on disk (build scripts,
        // `prefer_extracted`, optional zips); if any package may be in
        // that situation, a missing unplugged folder means the project
        // needs a repair pass. Over-approximating is fine — it only
        // costs a full install when the folder is legitimately absent.
        if self.config.settings.node_linker.value == zpm_config::NodeLinker::Pnp {
            let needs_unplugged = !install_state.optional_packages.is_empty()
                || install_state.content_flags.values().any(|flags| {
                    flags.prefer_extracted
                        .unwrap_or(flags.suggest_extracted || !flags.build_commands.is_empty())
                });

            if needs_unplugged && !self.unplugged_path().fs_exists() {
                return Ok(false);
            }
        }

        // Lazy packages downloaded since the install (because one of their
        // binaries got called) are now in the cache; an install links them
        // like the other packages, which they can then be required from.
        let lazy_packages_downloaded = install_state.lazy_locators.iter()
            .any(|locator| crate::lazy::is_lazy_package_ready(self, locator));

        if lazy_packages_downloaded {
            return Ok(false);
        }

        // Transient ranges (file:, exec:, patches, portals) resolve
        // from content that can change without any manifest or
        // lockfile edit; re-derive their hashes and compare them with
        // the recorded resolutions. This is the costliest check
        // (packing file: folders reads them in full), so it runs last.
        if !self.transient_resolutions_unchanged(install_state)? {
            return Ok(false);
        }

        Ok(true)
    }

    fn find_visible_dependency_location(&self, issuer_location: &Path, ident: &Ident, locator: &Locator) -> Result<Option<Path>, Error> {
        let install_state = self.install_state.as_ref()
            .ok_or(Error::InstallStateNotFound)?;

        for candidate_issuer_location in issuer_location.iter_path().rev() {
            let candidate = candidate_issuer_location
                .with_join_str("node_modules")
                .with_join_str(ident.as_str());

            if install_state.packages_by_location.get(&candidate) == Some(locator) {
                return Ok(Some(candidate));
            }
        }

        Ok(install_state.locations_by_package.get(locator).cloned())
    }

    /// The binaries of the engines of the project (`.node-version`,
    /// `.python-version`). They're dependencies of the root workspace only,
    /// but their binaries are visible from every package of the project, so
    /// that all scripts run with the same engines.
    pub fn engine_binaries(&self) -> Result<BTreeMap<String, (Locator, Binary)>, Error> {
        let install_state = self.install_state.as_ref()
            .ok_or(Error::InstallStateNotFound)?;

        let root_workspace
            = self.root_workspace();

        let mut all_bins
            = BTreeMap::new();

        let engines
            = self.engines.descriptors();

        if engines.is_empty() {
            return Ok(all_bins);
        }

        // The root workspace gets the engines from its own tree, which is
        // the one of an island if it's part of one
        let root_tree
            = install_state.workspace_resolution_tree(&root_workspace.name);

        // The root workspace may not be part of the install (for example
        // when focusing on a subset of the workspaces)
        let Some(root_resolution) = root_tree.locator_resolutions.get(&root_workspace.locator()) else {
            return Ok(all_bins);
        };

        for engine in engines {
            // Production installs don't install the engines
            let Some(descriptor) = root_resolution.dependencies.get(&engine.ident) else {
                continue;
            };

            let Some(dependency_locator) = root_tree.descriptor_to_locator.get(descriptor) else {
                continue;
            };

            if install_state.lazy_locators.contains(dependency_locator) {
                all_bins.extend(self.lazy_package_binaries(dependency_locator)?.into_iter()
                    .map(|(name, binary)| (name, (dependency_locator.clone(), binary))));

                continue;
            }

            let Some(dependency_location) = install_state.locations_by_package.get(dependency_locator) else {
                continue;
            };

            all_bins.extend(self.package_binaries_at(dependency_locator, dependency_location)?.into_iter()
                .map(|(name, binary)| (name, (dependency_locator.clone(), binary))));
        }

        Ok(all_bins)
    }

    /// The binaries of a lazy package the install didn't download, as
    /// listed in its resolution. Until the package is downloaded, calling
    /// them downloads it (cf the `lazy` module).
    pub fn lazy_package_binaries(&self, locator: &Locator) -> Result<BTreeMap<String, Binary>, Error> {
        let install_state = self.install_state.as_ref()
            .ok_or(Error::InstallStateNotFound)?;

        let Some(resolution) = install_state.normalized_resolutions.get(locator) else {
            return Ok(BTreeMap::new());
        };

        let location
            = crate::lazy::lazy_package_location(self, locator)?;

        let is_ready
            = crate::lazy::is_lazy_package_ready(self, locator);

        let binaries = resolution.bin.iter()
            .map(|(name, path)| {
                let binary = match is_ready {
                    true => Binary::new_path(self, location.with_join(path)),
                    false => Binary::Lazy {
                        project_cwd: self.project_cwd.clone(),
                        locator: locator.clone(),
                        name: name.clone(),
                    },
                };

                (name.clone(), binary)
            })
            .collect();

        Ok(binaries)
    }

    /// Downloads the lazy package providing the binary, if it's lazy, and
    /// returns the binary as it is once downloaded.
    pub async fn ensure_binary(&self, binary: Binary) -> Result<Binary, Error> {
        let Binary::Lazy {locator, name, ..} = &binary else {
            return Ok(binary);
        };

        let location
            = crate::lazy::ensure_lazy_package(self, locator).await?;

        let path = self.install_state.as_ref()
            .and_then(|install_state| install_state.normalized_resolutions.get(locator))
            .and_then(|resolution| resolution.bin.get(name))
            .ok_or_else(|| Error::LazyBinaryNotFound(locator.clone(), name.clone()))?;

        Ok(Binary::new_path(self, location.with_join(path)))
    }

    pub fn package_visible_binaries(&self, locator: &Locator) -> Result<BTreeMap<String, Binary>, Error> {
        let binaries = self.package_visible_binaries_with_providers(locator)?
            .into_iter()
            .map(|(name, (_, binary))| (name, binary))
            .collect();

        Ok(binaries)
    }

    /// Same as `package_visible_binaries`, but also returns the locator of
    /// the package that provides each binary.
    pub fn package_visible_binaries_with_providers(&self, locator: &Locator) -> Result<BTreeMap<String, (Locator, Binary)>, Error> {
        let install_state = self.install_state.as_ref()
            .ok_or(Error::InstallStateNotFound)?;

        let tree
            = self.package_resolution_tree(locator)?;

        let resolution = tree.locator_resolutions.get(locator)
            .expect("Expected active package to have a resolution tree");

        let package_location = install_state.locations_by_package.get(locator)
            .unwrap_or_else(|| panic!("Expected {} to have a package location", locator.to_print_string()));

        // The engines come first, so that the binaries of the package's own
        // dependencies take precedence over them
        let mut all_bins
            = self.engine_binaries()?;

        for (ident, descriptor) in &resolution.dependencies {
            let dependency_locator = tree.descriptor_to_locator.get(descriptor)
                .expect("Expected resolution to be found in the resolution tree");

            if install_state.lazy_locators.contains(dependency_locator) {
                all_bins.extend(self.lazy_package_binaries(dependency_locator)?.into_iter()
                    .map(|(name, binary)| (name, (dependency_locator.clone(), binary))));

                continue;
            }

            // Packages may be missing from locations_by_package when they
            // haven't been installed due to being unsupported on the current
            // platform. In this case, we ignore its binaries.
            //
            if let Some(dependency_location) = self.find_visible_dependency_location(package_location, ident, dependency_locator)? {
                all_bins.extend(self.package_binaries_at(dependency_locator, &dependency_location)?.into_iter()
                    .map(|(name, binary)| (name, (dependency_locator.clone(), binary))));
            }
        }

        all_bins.extend(self.package_binaries_at(locator, package_location)?.into_iter()
            .map(|(name, binary)| (name, (locator.clone(), binary))));

        Ok(all_bins)
    }

    pub fn find_binary(&self, name: &str) -> Result<Binary, Error> {
        let active_package
            = self.active_package()?;

        self.package_visible_binaries(&active_package)?
            .remove(name)
            .ok_or(Error::BinaryNotFound(name.to_string()))
    }

    pub fn find_script(&self, name: &str) -> Result<(Locator, String), Error> {
        let active_package
            = self.active_package()?;

        self.find_package_script(&active_package, name)
    }

    pub fn find_package_script(&self, locator: &Locator, name: &str) -> Result<(Locator, String), Error> {
        #[derive(Debug, Clone, Deserialize)]
        struct ScriptManifest {
            pub scripts: Option<BTreeMap<String, String>>,
        }

        let package_location
            = self.package_location(locator)?;

        // The folder of a crate doesn't have a package.json
        let is_crate = self.try_workspace_by_locator(locator)?
            .is_some_and(|workspace| workspace.crate_manifest().is_some());

        let scripts = match is_crate {
            true => None,

            false => {
                let manifest_text = self.project_cwd
                    .with_join(&package_location)
                    .with_join_str(MANIFEST_NAME)
                    .fs_read_text_with_zip()?;

                JsonDocument::hydrate_from_str::<ScriptManifest>(&manifest_text)?.scripts
            },
        };

        if let Some(script) = scripts.as_ref().and_then(|scripts| scripts.get(name)) {
            return Ok((locator.clone(), script.clone()));
        }

        if !name.contains(':') {
            return Err(Error::ScriptNotFound(name.to_string()));
        }

        let mut iterator
            = self.workspaces.iter();

        let script_match = iterator
            .find_map(|w| w.package_json()?.scripts.get(name).map(|s| (w.locator(), s.clone())));

        if script_match.is_none() {
            return Err(Error::GlobalScriptNotFound(name.to_string()));
        }

        if iterator.any(|w| w.package_json().is_some_and(|manifest| manifest.scripts.contains_key(name))) {
            return Err(Error::AmbiguousScriptName(name.to_string()));
        }

        Ok(script_match.unwrap())
    }

    pub async fn lazy_install(&mut self) -> Result<(), Error> {
        self.lazy_install_with_auto_dedupe(true).await
    }

    pub(crate) async fn lazy_install_with_auto_dedupe(&mut self, auto_dedupe: bool) -> Result<(), Error> {
        let roots
            = self.try_workspace_by_rel_path(&self.package_cwd)?
                .map(|workspace| workspace.name.clone())
                .into_iter()
                .collect::<BTreeSet<_>>();

        self.lazy_install_workspaces(roots, auto_dedupe).await
    }

    /// Makes sure the dependencies of the given workspaces are installed
    /// (those of all the workspaces in the default `lazyInstallMode`),
    /// installing them if need be. Without any workspace (commands running
    /// outside of them, say from the folder of a dependency), only makes
    /// sure the project got installed at all.
    pub async fn lazy_install_workspaces(&mut self, roots: BTreeSet<Ident>, auto_dedupe: bool) -> Result<(), Error> {
        self.refresh_install_state()?;

        if self.check_install(&self.lazy_install_request(&roots)?)? == InstallCheck::Satisfied {
            return Ok(());
        }

        // Concurrent commands (tasks running in parallel, ...) would all
        // find the project needing an install; only one of them must run
        // it, and the others must then find it done. The lock is only taken
        // once an install is known to be needed, so that the commands that
        // don't need one never wait for it.
        let (_install_lock, _)
            = self.acquire_install_lock().await?;

        self.refresh_install_state()?;

        let request
            = self.lazy_install_request(&roots)?;

        let install_roots = match self.check_install(&request)? {
            InstallCheck::Satisfied => return Ok(()),
            InstallCheck::ExtendFocus(workspaces) => Some(workspaces),
            InstallCheck::InstallAll => None,
        };

        // The spinner is the report's to draw: it's the one that knows when
        // the install has something to print instead
        let silent_progress
            = is_terminal().then(|| "Installing dependencies...".to_string());

        self.run_install(RunInstallOptions {
            check_checksums: false,
            check_resolutions: false,
            enforced_resolutions: BTreeMap::new(),
            prune_dev_dependencies: !request.dev_dependencies,
            refresh_lockfile: false,
            silent_or_error: true,
            silent_progress,
            skip_auto_dedupe: !auto_dedupe,
            mode: None,
            roots: install_roots,
            ..Default::default()
        }).await?;

        Ok(())
    }

    /// What a lazy install of the given workspaces needs the last install
    /// to have put in place (see `lazy_install_workspaces`).
    fn lazy_install_request(&self, roots: &BTreeSet<Ident>) -> Result<InstallRequest, Error> {
        // After a production install, the user explicitly asked to leave
        // devDependencies out; don't undo that by extending the install
        let production
            = self.install_state.as_ref().is_some_and(|install_state| install_state.production);
        let include_dev_dependencies
            = !production;

        let workspaces = match self.config.settings.lazy_install_mode.value {
            // Commands that run outside of the workspaces (say, from
            // the folder of a dependency) don't need any of them
            _ if roots.is_empty() => Some(BTreeSet::new()),

            zpm_config::LazyInstallMode::All => None,
            zpm_config::LazyInstallMode::Focused => Some(self.workspace_dependency_closure(roots.iter().cloned(), include_dev_dependencies)?),
        };

        Ok(InstallRequest {
            workspaces,

            dev_dependencies: include_dev_dependencies,

            // The packages are all the command needs; what a previous
            // install left to do (builds that were skipped or that failed,
            // constraints) is for `yarn install` to bring up.
            complete: false,
        })
    }

    pub async fn run_install(&mut self, options: RunInstallOptions) -> Result<InstallResult, Error> {
        self.check_workspace_dependencies()?;

        // No two installs of a project may run at the same time (see
        // `install_lock`); lazy installs already hold the lock by now
        let (_install_lock, waited)
            = self.acquire_install_lock().await?;

        // The install state we loaded (if any) may predate the install the
        // other process just ran
        if waited {
            self.refresh_install_state()?;
        }

        // Useful for optimization purposes as we can reuse some information such as content flags.
        // Discard errors; worst case scenario we just recompute the whole state from scratch.
        if self.install_state.is_none() {
            let _ = self.import_install_state();
        }

        let report = StreamReport::new(StreamReportConfig {
            include_version: true,
            json: options.json,
            silent_or_error: options.silent_or_error,
            silent_progress: options.silent_progress,
            ..StreamReportConfig::from_config(&self.config)
        });

        let system_fetch
            = crate::system_fetch::SystemFetchPolicy::from_config(&self.config);

        let background_writes
            = Arc::new(metadata_cache::BackgroundWrites::new());

        let drain_background_writes
            = background_writes.clone();

        let install_outcome = with_report_result(report, async {
            // Must run before anything reads the settings it may change
            // (linker, git approvals, age gate, build scripts), since the
            // legacy lockfile gets replaced at the end of this install.
            migrate_legacy_lockfile_settings(self)?;

            let package_cache
                = self.package_cache()?;

            let mut lockfile
                = self.lockfile();

            async_section("Project validation", async {
                let report_guard = current_report().await;
                let Some(report) = report_guard.as_ref() else {
                    return;
                };

                for workspace in self.workspaces.iter().skip(1) {
                    if workspace.package_json().is_none_or(|manifest| manifest.resolutions.is_empty()) {
                        continue;
                    }

                    // Island workspaces apply their resolutions to their island
                    if self.is_island_workspace(workspace) {
                        continue;
                    }

                    report.warn(format!(
                        "{}: Resolutions field will be ignored",
                        workspace.pretty_name(),
                    ));
                }
            }).await;

            if let Err(Error::LockfileParseError(_)) = lockfile {
                let lockfile_path
                    = self.lockfile_path();

                let lockfile_content = lockfile_path
                    .fs_read_text()?;

                if lockfile_content.contains("<<<<<<<") {
                    if self.config.settings.enable_immutable_installs.value {
                        return Err(Error::ImmutableLockfileAutofix);
                    }

                    let git_operation
                        = detect_git_operation(&self.project_cwd)
                            .await?
                            .unwrap_or(GitOperation::Merge);

                    ScriptEnvironment::new()?
                        .with_cwd(self.project_cwd.clone())
                        .run_exec("git", vec!["checkout", git_operation.true_theirs(), &lockfile_path.to_native_string()])
                        .await?
                        .ok()
                        .map_err(|e| Error::LockfileAutofixGitError(e.to_string()))?;

                    lockfile
                        = self.lockfile();
                }
            }

            let mut install_context
                = InstallContext::default()
                    .with_package_cache(Some(&package_cache))
                    .with_project(Some(self))
                    .set_check_checksums(options.check_checksums)
                    .set_check_resolutions(options.check_resolutions)
                    .set_enforced_resolutions(options.enforced_resolutions)
                    .set_island_enforced_versions(options.island_enforced_versions)
                    .set_prune_dev_dependencies(options.prune_dev_dependencies)
                    .set_refresh_lockfile(options.refresh_lockfile)
                    .set_mode(options.mode)
                    .set_inline_builds(options.inline_builds)
                    .with_lazy_policy(Some(Arc::new(crate::lazy::LazyPolicy::from_project(self))))
                    .set_fetch_lazy(options.fetch_lazy.clone())
                    .with_system_fetch(Some(&system_fetch))
                    .with_background_writes(Some(background_writes.clone()));

            let roots: BTreeSet<_>
                = self.workspaces.iter()
                    .filter(|w| options.roots.as_ref().map_or(true, |r| r.contains(&w.name)))
                    .map(|w| w.descriptor())
                    .collect();

            let make_manager = |context, lockfile| {
                InstallManager::new()
                    .with_context(context)
                    .with_lockfile(lockfile)
                    .with_previous_state(self.install_state.as_ref())
                    .with_roots(roots.clone())
                    .with_installed_workspaces(options.roots.clone())
                    .with_constraints_check(!options.silent_or_error && !options.skip_constraints_check && self.config.settings.enable_constraints_checks.value && options.roots.is_none())
                    .with_skip_link_step(options.mode == Some(InstallMode::UpdateLockfile))
                    .with_skip_lockfile_update(options.roots.is_some())
                    .with_force(options.force)
                    .with_refused_manifest_changes(options.refused_manifest_changes.clone())
            };

            let mut install = make_manager(install_context.clone(), lockfile?)
                .resolve_and_fetch().await?;

            // Use the freshly resolved graph so versions introduced by this
            // install can be reused. Focused installs preserve the lockfile's
            // resolutions.
            if self.config.settings.enable_auto_dedupe.value && !options.skip_auto_dedupe && options.roots.is_none() {
                let dedupe_resolutions = crate::dedupe::prepare_highest_dedupe(&install.install_state, &[]);

                if !dedupe_resolutions.is_empty() {
                    install_context.enforced_resolutions = dedupe_resolutions.into_iter()
                        .map(|(descriptor, locator)| (descriptor, Some(locator)))
                        .collect();

                    install = make_manager(install_context, install.lockfile)
                        .resolve_and_fetch().await?;
                }
            }

            let install_result = install.link_and_build(self).await?;

            Ok(install_result)
        }).await;

        // Always drain so the cache writes don't outlive the runtime.
        drain_background_writes.drain().await;

        install_outcome
    }

    /// Parse the `@defaultTask` default tasks declared in the root taskfile.
    pub fn workspace_task_defaults(&self) -> BTreeMap<TaskName, Task> {
        self.try_workspace_task_defaults().unwrap_or_default()
    }

    /// Like `workspace_task_defaults`, but returns `None` when the root
    /// taskfile exists and can't be parsed (rather than no defaults).
    pub fn try_workspace_task_defaults(&self) -> Option<BTreeMap<TaskName, Task>> {
        let root_task_file_path
            = self.root_workspace().taskfile_path();

        let Ok(content) = root_task_file_path.fs_read_text() else {
            return Some(BTreeMap::new());
        };

        let root_task_file
            = parse_taskfile(&content).ok()?;

        Some(extract_workspace_defaults(&root_task_file))
    }

    /// Load the effective taskfile of a workspace: its own `taskfile` layered
    /// over the `@defaultTask` defaults of the root taskfile. Returns the paths
    /// of the files that were read so callers can watch them.
    pub fn load_workspace_taskfile(&self, workspace: &Workspace, defaults: &BTreeMap<TaskName, Task>) -> (Option<TaskFile>, Vec<Path>) {
        let task_file_path
            = workspace.taskfile_path();

        let local_task_file
            = task_file_path.fs_read_text().ok()
                .and_then(|content| parse_taskfile(&content).ok());

        let mut sources
            = Vec::new();

        if local_task_file.is_some() {
            sources.push(task_file_path);
        }

        // The defaults are templates for the other workspaces; like with
        // turbo, the root workspace only runs the tasks it declares itself.
        if workspace.rel_path == Path::new() {
            let task_file = local_task_file.map(|mut task_file| {
                strip_workspace_defaults(&mut task_file);
                task_file
            });

            return (task_file, sources);
        }

        if !defaults.is_empty() {
            sources.push(self.root_workspace().taskfile_path());
        }

        let task_file
            = apply_workspace_defaults(local_task_file, defaults, |name| {
                workspace.package_json().is_some_and(|manifest| manifest.scripts.contains_key(name))
            });

        (task_file, sources)
    }

    /// Resolve a task and all its dependencies.
    pub fn resolve_task(&self, root_task: &TaskId) -> Result<ResolveTaskResult, Error> {
        self.resolve_tasks(std::slice::from_ref(root_task), None)
    }

    /// Resolve multiple tasks (typically the same task across many
    /// workspaces) into a single deduplicated graph. When `workspace_filter`
    /// is set, cross-workspace dependencies (`*:build`, `pkg:build`) pointing
    /// outside of it are ignored (turbo's `--only`).
    pub fn resolve_tasks(&self, root_tasks: &[TaskId], workspace_filter: Option<&BTreeSet<Ident>>) -> Result<ResolveTaskResult, Error> {
        self.resolve_tasks_detached(root_tasks, workspace_filter, |_| false)
    }

    /// Like `resolve_tasks`, but the dependencies matching `is_detached`
    /// are listed without their own dependencies (see
    /// `zpm_tasks::resolve_many_detached`).
    pub fn resolve_tasks_detached(&self, root_tasks: &[TaskId], workspace_filter: Option<&BTreeSet<Ident>>, is_detached: impl Fn(&Task) -> bool) -> Result<ResolveTaskResult, Error> {
        let source_files
            = std::cell::RefCell::new(Vec::<Path>::new());

        let defaults
            = self.workspace_task_defaults();

        // A workspace that doesn't exist is an error; one without taskfile
        // merely has no tasks
        let get_task_file = |ident: &Ident, path: Option<&str>| {
            let workspace
                = self.workspace_by_ident(ident)
                    .map_err(|_| zpm_tasks::Error::WorkspaceNotFound(ident.clone()))?;

            if let Some(custom_path) = path {
                let task_file_path
                    = workspace.path.with_join_str(custom_path);

                let task_file
                    = task_file_path.fs_read_text().ok()
                        .and_then(|content| parse_taskfile(&content).ok());

                if task_file.is_some() {
                    source_files.borrow_mut().push(task_file_path);
                }

                return Ok(task_file);
            }

            let (task_file, sources)
                = self.load_workspace_taskfile(workspace, &defaults);

            source_files.borrow_mut().extend(sources);
            Ok(task_file)
        };

        let resolve_ident_glob = |glob: &zpm_primitives::IdentGlob, context: &Ident| {
            // Get the context workspace to check its dependencies
            let Some(context_ws) = self.workspace_by_ident(context).ok() else {
                return Ok(vec![]);
            };

            let is_context_dependency = |ident: &Ident| context_ws.package_json().is_some_and(|manifest| {
                manifest.remote.dependencies.contains_key(ident)
                    || manifest.dev_dependencies.contains_key(ident)
            });

            // A glob skips the workspaces whose tasks can't be depended on;
            // a reference without wildcard names one, so it's a mistake
            if let Some(ident) = glob.as_ident() {
                if self.workspace_by_ident(&ident).is_err() {
                    return Err(zpm_tasks::Error::DependencyWorkspaceNotFound {
                        workspace: context.clone(),
                        dependency: ident,
                    });
                }

                if !is_context_dependency(&ident) {
                    return Err(zpm_tasks::Error::DependencyNotListed {
                        workspace: context.clone(),
                        dependency: ident,
                    });
                }
            }

            // Only match workspaces that are dependencies of the context workspace
            Ok(self.workspaces
                .iter()
                .filter(|ws| {
                    glob.check(&ws.name)
                        && is_context_dependency(&ws.name)
                        && workspace_filter.map_or(true, |filter| filter.contains(&ws.name))
                })
                .map(|ws| ws.name.clone())
                .collect())
        };

        let is_dependency = |workspace: &Ident, include_ident: &Ident| {
            let Some(ws) = self.workspace_by_ident(workspace).ok() else {
                return false;
            };

            // Check if include_ident is in workspace's dependencies or devDependencies
            ws.package_json().is_some_and(|manifest| {
                manifest.remote.dependencies.contains_key(include_ident)
                    || manifest.dev_dependencies.contains_key(include_ident)
            })
        };

        let resolved = zpm_tasks::resolve_many_detached(root_tasks, get_task_file, resolve_ident_glob, is_dependency, is_detached)
            .map_err(Error::TaskResolveError)?;

        let mut source_files
            = source_files.into_inner();

        source_files.sort();
        source_files.dedup();

        Ok(ResolveTaskResult {
            resolved,
            source_files,
        })
    }

    /// Like `get_workspace_taskfile`, but returns an error when the
    /// workspace taskfile or the root one (for its defaults) exists and can't
    /// be parsed, so that callers can keep the previous version.
    pub fn try_get_workspace_taskfile(&self, workspace: &Workspace) -> Result<Option<(TaskFile, Vec<Path>)>, ()> {
        let defaults = match workspace.rel_path == Path::new() {
            true => BTreeMap::new(),
            false => self.try_workspace_task_defaults().ok_or(())?,
        };

        if let Ok(content) = workspace.taskfile_path().fs_read_text() {
            parse_taskfile(&content).map_err(|_| ())?;
        }

        Ok(self.get_workspace_taskfile_with(workspace, &defaults))
    }

    /// Return the definition of a task as seen from a workspace (local
    /// taskfile, then root defaults, then includes), without resolving
    /// its dependencies.
    pub fn find_workspace_task(&self, workspace: &Workspace, task_name: &TaskName, defaults: &BTreeMap<TaskName, Task>) -> Option<Task> {
        let (task_file, _)
            = self.load_workspace_taskfile(workspace, defaults);

        let task_file
            = task_file?;

        if let Some(task) = task_file.tasks.get(task_name.as_str()) {
            return Some(task.clone());
        }

        for include in &task_file.includes {
            let Ok(inc_ws) = self.workspace_by_ident(&include.ident) else {
                continue;
            };

            let inc_path = match &include.path {
                Some(p) => inc_ws.path.with_join_str(p),
                None => inc_ws.taskfile_path(),
            };

            let included
                = inc_path.fs_read_text().ok()
                    .and_then(|content| parse_taskfile(&content).ok());

            if let Some(task) = included.and_then(|tf| tf.tasks.get(task_name.as_str()).cloned()) {
                return Some(task);
            }
        }

        None
    }

    /// Get the effective taskfile (including root defaults) and its source
    /// file paths for a workspace. Returns `None` if the workspace has no tasks.
    pub fn get_workspace_taskfile(&self, workspace: &Workspace) -> Option<(TaskFile, Vec<Path>)> {
        let defaults
            = self.workspace_task_defaults();

        self.get_workspace_taskfile_with(workspace, &defaults)
    }

    fn get_workspace_taskfile_with(&self, workspace: &Workspace, defaults: &BTreeMap<TaskName, Task>) -> Option<(TaskFile, Vec<Path>)> {
        let (task_file, mut sources)
            = self.load_workspace_taskfile(workspace, defaults);

        let task_file
            = task_file?;

        for include in &task_file.includes {
            if let Ok(inc_ws) = self.workspace_by_ident(&include.ident) {
                let inc_path = match &include.path {
                    Some(p) => inc_ws.path.with_join_str(p),
                    None => inc_ws.taskfile_path(),
                };
                sources.push(inc_path);
            }
        }

        Some((task_file, sources))
    }
}

/// Result of resolving a task, including the source files that were read.
pub struct ResolveTaskResult {
    pub resolved: ResolvedTasks,
    pub source_files: Vec<Path>,
}

/// Whether a workspace is one of an island: its patterns match it, and its
/// linker installs its ecosystem (the patterns can thus match workspaces of
/// other ecosystems, which aren't the island's).
pub fn is_island_workspace(island: &IslandDefinition, workspace: &Workspace) -> bool {
    island.matches_workspace(&workspace.name)
        && linker::island_linker_ecosystem(island.linker.value) == workspace.ecosystem
}

/// Gives each workspace the island it's one of. Every command loads the
/// project, including those that would fix the islands, so what the islands
/// can't install is reported by the installs (cf `island::resolve_islands`),
/// which check that a workspace is in a single island; until then, the first
/// of them is the one it's in.
fn assign_islands(islands: &BTreeMap<String, IslandDefinition>, workspaces: &mut [Workspace]) {
    for workspace in workspaces {
        workspace.island = islands.iter()
            .find(|(_, island)| is_island_workspace(island, workspace))
            .map(|(island_id, _)| island_id.clone());
    }
}

#[derive(Debug, Clone)]
pub struct Workspace {
    pub name: Ident,
    pub path: Path,
    pub rel_path: Path,
    pub manifest: WorkspaceManifest,

    /// What the dependencies of the workspace are about: the `ecosystem`
    /// field of its package.json (npm by default), or cargo for a crate
    pub ecosystem: EcosystemName,

    /// The island whose patterns match the workspace and whose linker
    /// installs its ecosystem, which installs it instead of the project
    pub island: Option<String>,

    pub last_changed_at: u128,
}

/// The workspaces of a project, and nothing more. Whoever holds this can
/// tell which workspace a descriptor points to, but can't look at the
/// configuration; that's what the code reconstructing past dependency trees
/// is given, so that it can't come to depend on settings that only exist in
/// the working tree.
#[derive(Clone, Copy)]
pub struct WorkspaceSet<'a> {
    workspaces: &'a [Workspace],
    by_ident: &'a BTreeMap<Ident, usize>,
    by_rel_path: &'a BTreeMap<Path, usize>,
}

impl<'a> WorkspaceSet<'a> {
    pub fn root(&self) -> &'a Workspace {
        &self.workspaces[0]
    }

    pub fn iter(&self) -> std::slice::Iter<'a, Workspace> {
        self.workspaces.iter()
    }

    pub fn try_by_ident(&self, ident: &Ident) -> Option<&'a Workspace> {
        self.by_ident.get(ident)
            .map(|idx| &self.workspaces[*idx])
    }

    /// The workspace that the npm package of this name can be, which leaves
    /// out the crates sharing it.
    pub fn try_package_by_ident(&self, ident: &Ident) -> Option<&'a Workspace> {
        self.try_by_ident(ident)
            .filter(|workspace| workspace.package_json().is_some())
    }

    fn by_ident(&self, ident: &Ident) -> Result<&'a Workspace, Error> {
        self.try_by_ident(ident)
            .ok_or_else(|| Error::WorkspaceNotFound(ident.clone()))
    }

    fn by_rel_path(&self, rel_path: &Path) -> Result<&'a Workspace, Error> {
        self.by_rel_path.get(rel_path)
            .map(|idx| &self.workspaces[*idx])
            .ok_or_else(|| Error::WorkspacePathNotFound(rel_path.clone()))
    }

    /// Returns the workspace a descriptor resolves to, if any.
    ///
    /// The ranges of the registry go to the workspaces whose manifest (as
    /// returned by the callback, which isn't always the one from the working
    /// tree) has a matching version; `None` means that they can't go to the
    /// workspace. The ranges naming a workspace go to it whatever it is.
    ///
    /// `transparent_workspaces` tells whether registry ranges can resolve
    /// to workspaces whose version match. It's a parameter rather than
    /// something we'd read from the configuration: the install passes the
    /// setting, and those who work from a lockfile don't need it (a range
    /// that went to the registry has an entry there).
    pub fn try_by_descriptor<'m>(&self, descriptor: &Descriptor, transparent_workspaces: bool, manifest_of: impl Fn(&'a Workspace) -> Option<&'m Manifest>) -> Result<Option<&'a Workspace>, Error> {
        let workspace = match &descriptor.range {
            Range::WorkspaceIdent(params) => {
                Some(self.by_ident(&params.ident)?)
            },

            Range::WorkspacePath(params) => {
                Some(self.by_rel_path(&params.path)?)
            },

            Range::WorkspaceSemver(_) => {
                Some(self.by_ident(&descriptor.ident)?)
            },

            Range::WorkspaceMagic(_) => {
                Some(self.by_ident(&descriptor.ident)?)
            },

            Range::RegistryTag(_) if transparent_workspaces => {
                self.try_package_by_ident(&descriptor.ident)
            },

            Range::RegistrySemver(params) if transparent_workspaces => {
                let Some(workspace) = self.try_package_by_ident(params.ident.as_ref().unwrap_or(&descriptor.ident)) else {
                    return Ok(None);
                };

                let Some(manifest) = manifest_of(workspace) else {
                    return Ok(None);
                };

                return Ok(params.range.check(&manifest.remote.version.clone().unwrap_or_default()).then_some(workspace));
            },

            _ => {
                None
            },
        };

        Ok(workspace)
    }
}

/// Tells which folders are covered by the `workspaces` patterns of a
/// workspace. The project loader goes through it to list the workspaces,
/// and so does whoever needs to know which folders were workspaces in a
/// past revision of the project; they can't disagree on what a pattern
/// means.
pub struct WorkspacePatterns {
    positive: GlobSet,
    negative: GlobSet,
}

impl WorkspacePatterns {
    /// `base_path` is the folder of the workspace declaring the patterns,
    /// relative to the project root (as are the paths later matched).
    pub fn new(base_path: &Path, patterns: &[String]) -> Result<Self, Error> {
        let mut positive
            = GlobSetBuilder::new();
        let mut negative
            = GlobSetBuilder::new();

        for pattern in patterns {
            let (pattern, builder) = match pattern.strip_prefix('!') {
                Some(pattern) => (pattern, &mut negative),
                None => (pattern.as_str(), &mut positive),
            };

            let pattern_path
                = base_path.with_join_str(pattern);

            let glob = GlobBuilder::new(pattern_path.as_str())
                .literal_separator(true)
                .build()?;

            builder.add(glob);
        }

        Ok(Self {
            positive: positive.build()?,
            negative: negative.build()?,
        })
    }

    pub fn is_match(&self, rel_path: &Path) -> bool {
        self.positive.is_match(rel_path.as_str()) && !self.negative.is_match(rel_path.as_str())
    }
}

pub struct WorkspaceInfo {
    pub rel_path: Path,
    pub manifest: Manifest,
    pub last_changed_at: u128,
}

impl Workspace {
    pub fn from_root_path(root: &Path) -> Result<Workspace, Error> {
        let manifest_path = root
            .with_join_str(MANIFEST_NAME);

        let manifest_meta = manifest_path.fs_metadata().map_err(|err| match err.io_kind() {
            Some(ErrorKind::NotFound) | Some(ErrorKind::NotADirectory) => Error::ManifestNotFound(manifest_path.clone()),
            _ => err.into(),
        })?;

        let last_changed_at = manifest_meta.modified()?
            .duration_since(UNIX_EPOCH).unwrap()
            .as_nanos();

        let manifest
            = read_manifest_with_size(&manifest_path, manifest_meta.len())?;

        Workspace::from_info(root, WorkspaceInfo {
            rel_path: Path::new(),
            manifest,
            last_changed_at,
        })
    }

    pub fn from_info(root: &Path, info: WorkspaceInfo) -> Result<Workspace, Error> {
        let path = root
            .with_join(&info.rel_path);

        let name = info.manifest.name.clone().unwrap_or_else(|| {
            Ident::new(if info.rel_path == Path::new() {
                "root-workspace".to_string()
            } else {
                info.rel_path.basename().map_or_else(|| "unnamed-workspace".to_string(), |b| b.to_string())
            })
        });

        // The crates are described by their Cargo.toml
        let ecosystem = match info.manifest.ecosystem {
            Some(EcosystemName::Cargo) => return Err(Error::UnsupportedManifestEcosystem(path.with_join_str(MANIFEST_NAME), EcosystemName::Cargo, CARGO_MANIFEST_NAME)),
            Some(name) => name,
            None => EcosystemName::DEFAULT,
        };

        Ok(Workspace {
            name,
            path,
            rel_path: info.rel_path,
            manifest: WorkspaceManifest::PackageJson(info.manifest),
            ecosystem,
            island: None,
            last_changed_at: info.last_changed_at,
        })
    }

    pub fn from_crate(root: &Path, rel_path: &Path, crate_name: String, last_changed_at: u128) -> Workspace {
        Workspace {
            name: Ident::new(&crate_name),
            path: root.with_join(rel_path),
            rel_path: rel_path.clone(),
            manifest: WorkspaceManifest::CargoToml(CrateManifest {name: crate_name, dependencies: vec![]}),
            ecosystem: EcosystemName::Cargo,
            island: None,
            last_changed_at,
        }
    }

    /// The package.json of the workspace, unless it's a crate.
    pub fn package_json(&self) -> Option<&Manifest> {
        match &self.manifest {
            WorkspaceManifest::PackageJson(manifest) => Some(manifest),
            WorkspaceManifest::CargoToml(_) => None,
        }
    }

    /// Same as `package_json`, for the commands that only work on packages.
    pub fn required_package_json(&self) -> Result<&Manifest, Error> {
        self.package_json()
            .ok_or_else(|| Error::UnsupportedCrateWorkspace(self.name.clone()))
    }

    /// The crate of the workspace, unless it's a package.
    pub fn crate_manifest(&self) -> Option<&CrateManifest> {
        match &self.manifest {
            WorkspaceManifest::PackageJson(_) => None,
            WorkspaceManifest::CargoToml(crate_manifest) => Some(crate_manifest),
        }
    }

    pub fn manifest_kind(&self) -> ManifestKind {
        self.manifest.kind()
    }

    /// The version of the package, as its package.json tells. The versions
    /// of the crates are left to Cargo.
    pub fn version(&self) -> Option<&zpm_semver::Version> {
        self.package_json()?.remote.version.as_ref()
    }

    pub fn descriptor(&self) -> Descriptor {
        Descriptor::new(self.name.clone(), WorkspaceMagicRange {
            magic: zpm_semver::RangeKind::Caret,
        }.into())
    }

    /// Berry-compatible `prettyWorkspace`: unnamed workspaces append
    /// a 6-hex sha512 of the relative cwd so collisions are visible.
    pub fn pretty_name(&self) -> String {
        use sha2::{Digest, Sha512};

        if self.package_json().is_none_or(|manifest| manifest.name.is_some()) {
            return self.name.to_print_string();
        }

        let rel_input = if self.rel_path == Path::new() {
            ".".to_string()
        } else {
            self.rel_path.to_file_string()
        };

        let digest = Sha512::digest(rel_input.as_bytes());
        let hex_prefix = &hex::encode(&digest)[..6];

        format!("{}-{}", self.name.as_str(), hex_prefix)
    }

    pub fn locator(&self) -> Locator {
        Locator::new(self.name.clone(), WorkspaceIdentReference {
            ident: self.name.clone(),
        }.into())
    }

    pub fn locator_path(&self) -> Locator {
        Locator::new(self.name.clone(), WorkspacePathReference {
            path: self.rel_path.clone(),
        }.into())
    }

    pub fn manifest_path(&self) -> Path {
        self.path.with_join_str(MANIFEST_NAME)
    }

    pub fn taskfile_path(&self) -> Path {
        self.path.with_join_str(TASK_FILE_NAME)
    }

    pub async fn workspaces(&self) -> Result<Vec<Workspace>, Error> {
        Ok(self.workspaces_and_crates().await?.0)
    }

    /// The workspaces below this one, along with the folders that its
    /// patterns (or those of these workspaces) match and that have a
    /// Cargo.toml, with the time of its last change.
    pub async fn workspaces_and_crates(&self) -> Result<(Vec<Workspace>, BTreeMap<Path, u128>), Error> {
        let mut workspaces = vec![];
        let mut crate_folders = BTreeMap::new();

        let Some(manifest) = self.package_json() else {
            return Ok((workspaces, crate_folders));
        };

        if !manifest.workspaces.is_empty() {
            let patterns = &manifest.workspaces.packages;
            let roots
                = patterns.iter().filter_map(|pattern| {
                    if pattern.starts_with('!') {
                        return None;
                    }

                    let Ok(glob) = Glob::parse(pattern.as_str()) else {
                        return None;
                    };

                    let Ok(prefix) = glob.prefix() else {
                        return None;
                    };

                    Some(prefix)
                })
                .collect::<Vec<_>>();

            let mut manifest_finder
                = CachedManifestFinder::new(self.path.clone(), roots);

            manifest_finder.rsync()?;

            let lookup_state
                = manifest_finder.into_state();

            let mut workspace_queue = vec![
                (Path::new(), patterns.clone()),
            ];

            let mut processed_workspaces
                = HashSet::new();

            while let Some((base_path, current_patterns)) = workspace_queue.pop() {
                let workspace_patterns
                    = WorkspacePatterns::new(&base_path, &current_patterns)?;

                let workspace_paths
                    = lookup_state.cache.iter()
                        .filter(|(_, entry)| {
                            matches!(entry, CacheEntry::File(_, _) | CacheEntry::Error(_))
                        })
                        .filter(|(p, _)| {
                            let candidate_workspace_rel_dir
                                = p.dirname()
                                    .expect("Expected this path to have a parent directory, since it's supposed to be the relative path to a package.json file");

                            workspace_patterns.is_match(&candidate_workspace_rel_dir)
                        })
                        .collect::<Vec<_>>();

                for (manifest_rel_path, cache_entry) in workspace_paths {
                    match cache_entry {
                        CacheEntry::File(last_changed_at, FoundManifest::CargoToml) => {
                            crate_folders.insert(manifest_rel_path.dirname().unwrap(), *last_changed_at);
                        },

                        CacheEntry::File(last_changed_at, FoundManifest::PackageJson(manifest)) => {
                            let workspace_rel_path
                                = manifest_rel_path.dirname().unwrap();

                            if !processed_workspaces.insert(workspace_rel_path.clone()) {
                                continue;
                            }

                            workspaces.push(Workspace::from_info(&self.path, WorkspaceInfo {
                                rel_path: workspace_rel_path.clone(),
                                manifest: manifest.clone(),
                                last_changed_at: *last_changed_at,
                            })?);

                            if !manifest.workspaces.packages.is_empty() {
                                workspace_queue.push((workspace_rel_path, manifest.workspaces.packages.clone()));
                            }
                        },

                        CacheEntry::Error(error) => {
                            return Err(error.as_ref().unwrap().clone());
                        },

                        CacheEntry::Directory(_) => {
                            unreachable!();
                        },
                    }
                }
            }

            workspaces.sort_by(|w1, w2| {
                w1.rel_path.cmp(&w2.rel_path)
            });
        }

        Ok((workspaces, crate_folders))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idents(names: &[&str]) -> BTreeSet<Ident> {
        names.iter()
            .map(|name| Ident::new(*name))
            .collect()
    }

    fn install_state(installed_workspaces: Option<&[&str]>, production: bool) -> InstallState {
        InstallState {
            installed_workspaces: installed_workspaces.map(idents),
            production,
            ..Default::default()
        }
    }

    fn request(workspaces: Option<&[&str]>, dev_dependencies: bool) -> InstallRequest {
        InstallRequest {
            workspaces: workspaces.map(idents),
            dev_dependencies,
            complete: false,
        }
    }

    #[test]
    fn full_install_covers_every_request() {
        let state
            = install_state(None, false);

        assert!(request(None, true).is_covered_by(&state));
        assert!(request(None, false).is_covered_by(&state));
        assert!(request(Some(&["foo"]), true).is_covered_by(&state));
    }

    #[test]
    fn production_install_does_not_cover_dev_dependencies() {
        let state
            = install_state(None, true);

        assert!(!request(None, true).is_covered_by(&state));
        assert!(!request(Some(&["foo"]), true).is_covered_by(&state));

        assert!(request(None, false).is_covered_by(&state));
        assert!(request(Some(&["foo"]), false).is_covered_by(&state));
    }

    #[test]
    fn focused_install_only_covers_its_workspaces() {
        let state
            = install_state(Some(&["foo", "bar"]), false);

        assert!(!request(None, true).is_covered_by(&state));
        assert!(!request(None, false).is_covered_by(&state));
        assert!(!request(Some(&["foo", "baz"]), true).is_covered_by(&state));

        assert!(request(Some(&["foo"]), true).is_covered_by(&state));
        assert!(request(Some(&["foo", "bar"]), false).is_covered_by(&state));
        assert!(request(Some(&[]), true).is_covered_by(&state));
    }

    #[test]
    fn focused_production_install_covers_neither() {
        let state
            = install_state(Some(&["foo"]), true);

        assert!(!request(None, false).is_covered_by(&state));
        assert!(!request(Some(&["foo"]), true).is_covered_by(&state));
        assert!(!request(Some(&["bar"]), false).is_covered_by(&state));

        assert!(request(Some(&["foo"]), false).is_covered_by(&state));
    }
}
