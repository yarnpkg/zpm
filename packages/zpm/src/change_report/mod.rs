//! What a branch changes in a project that a reviewer can't easily read
//! from its diff: the packages it installs, where they come from, and the
//! workspaces it releases.

use std::{collections::{BTreeMap, BTreeSet}, str::FromStr};

use futures::StreamExt;
use serde::Serialize;
use zpm_config::{Configuration, ConfigurationContext};
use zpm_git::GitSource;
use zpm_parsers::JsonDocument;
use zpm_primitives::{Ident, Locator, Reference, Registry};
use zpm_semver::Version;
use zpm_utils::{LastModifiedAt, Path, ToFileString};

use crate::{
    error::Error,
    git_utils::{self, ChangesetRange},
    http_npm,
    install::{self, InstallContext},
    lockfile::{from_legacy_berry_lockfile, Lockfile},
    project::{Project, LOCKFILE_NAME},
    script::ScriptEnvironment,
};

pub mod diff;
pub mod github;
pub mod html;
pub mod metadata;
pub mod packages;
pub mod releases;
pub mod settings;
pub mod sources;

use self::{
    diff::{PackageDiff, MAX_COMPARED_PACKAGE_SIZE},
    github::GithubContext,
    metadata::PackageInfo,
    packages::{package_name, physical_reference, LockedPackages, Origin, PackageChanges, UpdateKind},
    releases::ReleaseChanges,
    sources::SourceChanges,
};

/// Where the pages of the packages are.
const WEBSITE_URL: &str = "https://v6.yarnpkg.com";

/// How many packages we ask the registry about. A branch that changes more
/// than that isn't one whose packages get reviewed one by one.
const MAX_DETAILED_PACKAGES: usize = 400;

/// How many updates we download both versions of to compare them.
const MAX_COMPARED_PACKAGES: usize = 60;

/// How many updates are compared at the same time; each of them holds two
/// unpacked tarballs in memory.
const COMPARE_CONCURRENCY: usize = 4;

/// How much room the diffs can take in the report, all packages together.
const MAX_INLINE_DIFF_BYTES: usize = 512 * 1024;

/// The formats `yarn info --report` can write the report in, besides
/// printing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    /// A page that stands on its own (no scripts, nothing loaded from the
    /// network); it's also what gets published on pull requests
    Html,
}

impl FromStr for ExportFormat {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "html"
                => Ok(Self::Html),

            _
                => Err(Error::InvalidReportExportFormat(s.to_string())),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ReportOptions {
    /// The ref to compare the project with, rather than the commit the
    /// branch forked from
    pub since: Option<String>,

    /// The workflow run the report is generated from, if any
    pub github: Option<GithubContext>,

    /// Whether to ask the registries about the packages that changed
    pub fetch_details: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportProject {
    pub name: String,

    /// The commit the project is compared with
    pub base: String,

    /// The commit that is checked out, or the head of the pull request
    pub head: Option<String>,

    /// The GitHub repository, as `owner/name`
    pub repository: Option<String>,
    pub repository_url: Option<String>,
    pub pull_request: Option<u64>,

    /// Whether the report covers changes that aren't committed yet
    pub uncommitted: bool,

    pub generated_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeReport {
    pub project: ReportProject,
    pub packages: PackageChanges,

    /// The settings the configuration of the project changed
    pub settings: Vec<settings::SettingChange>,

    pub sources: SourceChanges,
    pub releases: ReleaseChanges,

    /// What the report couldn't tell, and why
    pub notes: Vec<String>,
}

impl ChangeReport {
    /// Whether the branch changes nothing of what the report is about.
    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
            && self.settings.is_empty()
            && self.sources.added.is_empty()
            && self.releases.workspaces.is_empty()
            && self.notes.is_empty()
    }
}

/// Prints a file as it was at a git ref; none if it didn't exist there.
pub(crate) async fn git_show(project: &Project, git_ref: &str, rel_path: &str) -> Result<Option<String>, Error> {
    let result = ScriptEnvironment::new()?
        .with_cwd(project.project_cwd.clone())
        // The leading `./` makes the path relative to the cwd rather than
        // to the repository root
        .run_exec("git", ["show", &format!("{}:./{}", git_ref, rel_path)])
        .await?;

    if !result.success() {
        return Ok(None);
    }

    Ok(Some(result.stdout_text()?))
}

async fn git_output(project: &Project, args: &[&str]) -> Result<Option<String>, Error> {
    let result = ScriptEnvironment::new()?
        .with_cwd(project.project_cwd.clone())
        .run_exec("git", args)
        .await?;

    if !result.success() {
        return Ok(None);
    }

    Ok(Some(result.stdout_text()?))
}

/// Finds the commit the project is compared with: the ref we're told to
/// use, or the commit the branch forked from.
async fn resolve_base(project: &Project, options: &ReportOptions) -> Result<String, Error> {
    let range = ChangesetRange {
        base: options.since.clone(),
        head: None,
    }.with_env_defaults();

    // Tells apart the projects that aren't in a repository from the ones
    // whose repository lacks the commits we need
    git_utils::find_root(&project.project_cwd)?;

    if let Some(base) = &range.base {
        let commit
            = git_output(project, &["rev-parse", "--verify", "--quiet", &format!("{}^{{commit}}", base)]).await?;

        return commit
            .ok_or_else(|| Error::ReportBaseNotFound(base.clone()));
    }

    // Pull requests say which commit they target, which spares us from
    // guessing the name of the branch they'll be merged into
    let pull_request_base
        = options.github.as_ref()
            .and_then(|context| context.pull_request.as_ref())
            .and_then(|pull_request| pull_request.base_sha.as_ref());

    if let Some(base_sha) = pull_request_base {
        if let Some(base) = git_output(project, &["merge-base", "HEAD", base_sha]).await? {
            return Ok(base);
        }
    }

    git_utils::fetch_branch_base(project).await
        .map_err(|_| Error::ReportBaseUnknown)
}

enum ParsedLockfile {
    Missing,
    Readable(Lockfile),
    Unreadable,
}

/// Reads a lockfile without the side effects of an install: nothing gets
/// migrated, and a lockfile we can't read isn't an error.
fn parse_lockfile(content: Option<&str>) -> ParsedLockfile {
    let Some(content) = content.filter(|content| !content.trim().is_empty()) else {
        return ParsedLockfile::Missing;
    };

    // Yarn Classic lockfiles only record the versions the ranges resolved
    // to, not the packages themselves
    if zpm_import::is_classic_lockfile(content) {
        return ParsedLockfile::Unreadable;
    }

    let lockfile = match content.starts_with('#') {
        true => from_legacy_berry_lockfile(content).ok(),
        false => JsonDocument::hydrate_from_str::<Lockfile>(content).ok(),
    };

    match lockfile {
        Some(lockfile) => ParsedLockfile::Readable(lockfile),
        None => ParsedLockfile::Unreadable,
    }
}

/// Loads the configuration the project had on the base commit, so that we
/// can tell when a branch changes the registries the packages come from.
/// Loads the configuration of the project as it was on the base, along with
/// the folder it was loaded from; none when the configuration file didn't
/// change.
async fn load_base_configuration(project: &Project, base: &str, changed_files: &BTreeSet<Path>) -> Option<(Configuration, String)> {
    let rc_path
        = project.config.project_config_path.as_ref()?;

    if !changed_files.contains(rc_path) {
        return None;
    }

    let rc_name
        = rc_path.basename()?;

    let rc_content
        = git_show(project, base, rc_name).await.ok()?;

    let temp_dir
        = Path::temp_dir_pattern("yarn-report-<>").ok()?;

    let configuration = (|| {
        if let Some(rc_content) = &rc_content {
            temp_dir.with_join_str(rc_name).fs_write_text(rc_content).ok()?;
        }

        let context = ConfigurationContext {
            project_cwd: Some(temp_dir.clone()),
            package_cwd: Some(temp_dir.clone()),
            ..project.config.context.clone()
        };

        Configuration::load(&context, &mut LastModifiedAt::new()).ok()
    })();

    let _ = temp_dir.fs_rm();

    configuration.map(|configuration| (configuration, temp_dir.to_file_string()))
}

fn locked_versions(lockfile: &Lockfile) -> impl Iterator<Item = (&Locator, &Version)> {
    lockfile.entries.iter()
        .chain(lockfile.transient_entries.iter())
        .filter(|(locator, _)| !locator.reference.is_workspace_reference())
        .map(|(locator, entry)| (locator, &entry.resolution.version))
}

/// The workspaces that list each package in their own dependencies, by
/// package name and version.
fn collect_dependents(project: &Project, lockfile: &Lockfile) -> BTreeMap<(String, String), BTreeSet<String>> {
    let mut dependents: BTreeMap<(String, String), BTreeSet<String>>
        = BTreeMap::new();

    for (workspace_name, dependencies) in project.workspace_dependencies() {
        let Ok(dependencies) = dependencies else {
            continue;
        };

        for descriptor in dependencies.values() {
            let Some(locator) = lockfile.recorded_resolution(descriptor) else {
                continue;
            };

            let Some(entry) = lockfile.recorded_entry(locator) else {
                continue;
            };

            let key = (
                package_name(locator).as_str().to_string(),
                entry.resolution.version.to_file_string(),
            );

            dependents.entry(key)
                .or_default()
                .insert(workspace_name.as_str().to_string());
        }
    }

    dependents
}

/// The workspaces that install each package, directly or through other
/// packages (including the ones of the workspaces they depend on), by
/// package name and version.
fn collect_impacted_workspaces(project: &Project, lockfile: &Lockfile) -> BTreeMap<(String, String), BTreeSet<String>> {
    let context
        = InstallContext::default()
            .with_project(Some(project));

    let workspace_dependencies
        = project.workspace_dependencies_with(&context);

    let workspace_dependencies_of = |name: &str| {
        workspace_dependencies.iter()
            .find(|(workspace_name, _)| workspace_name.as_str() == name)
            .and_then(|(_, dependencies)| dependencies.as_ref().ok())
    };

    let mut impacted: BTreeMap<(String, String), BTreeSet<String>>
        = BTreeMap::new();

    for workspace_name in workspace_dependencies.keys() {
        let mut seen_workspaces
            = BTreeSet::from([workspace_name.as_str().to_string()]);
        let mut seen_locators
            = BTreeSet::new();

        let mut queue
            = workspace_dependencies_of(workspace_name.as_str())
                .map(|dependencies| dependencies.values().cloned().collect::<Vec<_>>())
                .unwrap_or_default();

        while let Some(descriptor) = queue.pop() {
            // The workspaces aren't in the lockfile; what they depend on is
            // installed for their dependents too. The `workspace:` ranges
            // that point to a path rather than to a name aren't followed.
            if let Registry::Workspace(ident) = descriptor.range.registry(&descriptor.ident) {
                let name
                    = ident.as_str().to_string();

                if let Some(dependencies) = workspace_dependencies_of(&name) {
                    if seen_workspaces.insert(name) {
                        queue.extend(dependencies.values().cloned());
                    }
                }

                continue;
            }

            let Some(locator) = lockfile.recorded_resolution(&descriptor) else {
                continue;
            };

            if !seen_locators.insert(locator) {
                continue;
            }

            let Some(entry) = lockfile.recorded_entry(locator) else {
                continue;
            };

            let key = (
                package_name(locator).as_str().to_string(),
                entry.resolution.version.to_file_string(),
            );

            impacted.entry(key)
                .or_default()
                .insert(workspace_name.as_str().to_string());

            // The lockfile keeps the ranges as the packages declare them;
            // the install normalizes them before looking them up, so we do
            // the same (peer dependencies are left to the packages that
            // provide them, which the walk reaches anyway)
            if let Ok((dependencies, _, _)) = install::normalize_resolutions(&context, &entry.resolution) {
                queue.extend(dependencies.into_values());
            }
        }
    }

    impacted
}

/// The name and the version a package is published under on its registry;
/// none for the packages that don't come from one.
fn npm_coordinates(locator: &Locator) -> Option<(Ident, Version)> {
    match physical_reference(&locator.reference) {
        Reference::Shorthand(params) => Some((package_name(locator).clone(), params.version.clone())),
        Reference::Registry(params) => Some((params.ident.clone(), params.version.clone())),
        _ => None,
    }
}

fn is_on_public_registry(project: &Project, ident: &Ident) -> bool {
    http_npm::get_registry_for_ident(&project.config, Some(ident), false)
        .is_ok_and(metadata::is_public_npm_registry)
}

/// Same as `encodeURIComponent`, which is what the website builds its
/// links with.
fn encode_uri_component(value: &str) -> String {
    let mut encoded
        = String::with_capacity(value.len());

    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => {
                encoded.push(byte as char);
            },

            _ => {
                encoded.push_str(&format!("%{:02X}", byte));
            },
        }
    }

    encoded
}

fn github_repository_url(source: &GitSource) -> Option<String> {
    match source {
        GitSource::GitHub {owner, repository}
            => Some(format!("https://github.com/{}/{}", owner, repository)),

        GitSource::Url(_)
            => None,
    }
}

/// Where a reviewer can read about a locked package.
fn package_url(project: &Project, locator: &Locator, version: &str) -> Option<String> {
    match physical_reference(&locator.reference) {
        Reference::Shorthand(_) | Reference::Registry(_) => {
            let name
                = package_name(locator);

            // The website only knows about the packages of the public registry
            is_on_public_registry(project, name)
                .then(|| format!("{}/package/{}/{}", WEBSITE_URL, name.as_str(), encode_uri_component(version)))
        },

        Reference::PypiShorthand(_) | Reference::PypiRegistry(_) => {
            Some(format!("https://pypi.org/project/{}/{}/", package_name(locator).name(), encode_uri_component(version)))
        },

        Reference::Git(params) => {
            github_repository_url(&params.git.repo)
                .map(|url| format!("{}/tree/{}", url, params.git.commit))
        },

        _ => None,
    }
}

/// Where a reviewer can compare two locked versions of a package.
fn compare_url(project: &Project, from: &packages::LockedVersion, to: &packages::LockedVersion) -> Option<String> {
    match (physical_reference(&from.locator.reference), physical_reference(&to.locator.reference)) {
        (Reference::Shorthand(_) | Reference::Registry(_), Reference::Shorthand(_) | Reference::Registry(_)) => {
            let from_name
                = package_name(&from.locator);
            let to_name
                = package_name(&to.locator);

            if from.version == to.version || !is_on_public_registry(project, from_name) || !is_on_public_registry(project, to_name) {
                return None;
            }

            // The base of a comparison is another version of the package,
            // unless it names another package
            let base = match from_name == to_name {
                true => encode_uri_component(&from.version),
                false => format!("{}@{}", encode_uri_component(from_name.as_str()), encode_uri_component(&from.version)),
            };

            Some(format!("{}/package/{}/{}..{}/compare", WEBSITE_URL, to_name.as_str(), encode_uri_component(&to.version), base))
        },

        (Reference::Git(from_params), Reference::Git(to_params)) => {
            if from_params.git.repo != to_params.git.repo || from_params.git.commit == to_params.git.commit {
                return None;
            }

            github_repository_url(&to_params.git.repo)
                .map(|url| format!("{}/compare/{}...{}", url, from_params.git.commit, to_params.git.commit))
        },

        _ => None,
    }
}

/// Asks the registries about the packages that changed: who wrote them,
/// under which license, how popular they are, and what changed in them.
async fn fetch_details(project: &Project, changes: &mut PackageChanges) {
    let mut coordinates: Vec<(Ident, Version)>
        = Vec::new();

    for update in &changes.updated {
        coordinates.extend(npm_coordinates(&update.to.locator));
        coordinates.extend(npm_coordinates(&update.from.locator));
    }

    for addition in &changes.added {
        coordinates.extend(npm_coordinates(&addition.locked.locator));
    }

    let mut seen
        = BTreeSet::new();

    coordinates.retain(|coordinates| seen.insert(coordinates.clone()));
    coordinates.truncate(MAX_DETAILED_PACKAGES);

    // The http client is what limits how many requests run at once
    let info_requests = coordinates.iter().map(|(ident, version)| async move {
        metadata::fetch_version_info(project, ident, version).await.ok()
            .map(|info| ((ident.as_str().to_string(), version.to_file_string()), info))
    });

    let mut infos: BTreeMap<(String, String), PackageInfo>
        = futures::future::join_all(info_requests).await
            .into_iter()
            .flatten()
            .collect();

    // The names of the packages of private registries are nobody's business
    let mut seen_names
        = BTreeSet::new();

    let public_names
        = coordinates.iter()
            .filter(|(ident, _)| is_on_public_registry(project, ident))
            .filter(|(ident, version)| infos.contains_key(&(ident.as_str().to_string(), version.to_file_string())))
            .map(|(ident, _)| ident.as_str().to_string())
            .filter(|name| seen_names.insert(name.clone()))
            .collect::<Vec<_>>();

    let downloads
        = metadata::fetch_weekly_downloads(&project.http_client, &public_names).await;

    for ((name, _), info) in infos.iter_mut() {
        info.weekly_downloads = downloads.get(name).copied();
    }

    let info_of = |locator: &Locator| {
        let (ident, version)
            = npm_coordinates(locator)?;

        infos.get(&(ident.as_str().to_string(), version.to_file_string()))
    };

    for update in &mut changes.updated {
        let previous_info
            = info_of(&update.from.locator);

        update.info
            = info_of(&update.to.locator).cloned();

        let previous_license
            = previous_info.and_then(|info| info.license.as_ref());
        let license
            = update.info.as_ref().and_then(|info| info.license.as_ref());

        if update.info.is_some() && previous_info.is_some() && previous_license != license {
            update.previous_license = Some(previous_license.cloned().unwrap_or_else(|| "none".to_string()));
        }
    }

    for addition in &mut changes.added {
        addition.info
            = info_of(&addition.locked.locator).cloned();
    }

    // Comparing two versions requires downloading them both, so we only do
    // it for the packages that are small enough for their diff to be read.
    // The registries that don't tell the size of their packages get the
    // benefit of the doubt; the size is checked again once downloaded.
    let is_small_enough = |locator: &Locator| {
        info_of(locator)
            .and_then(|info| info.unpacked_size)
            .is_none_or(|size| size <= MAX_COMPARED_PACKAGE_SIZE)
    };

    let is_comparable = |update: &packages::PackageUpdate| {
        update.origin == Origin::Npm
            && update.kind != UpdateKind::Changed
            && is_small_enough(&update.from.locator)
            && is_small_enough(&update.to.locator)
    };

    let compared
        = changes.updated.iter()
            .enumerate()
            .filter(|(_, update)| is_comparable(update))
            .map(|(index, update)| (index, update.from.locator.clone(), update.to.locator.clone()))
            .take(MAX_COMPARED_PACKAGES)
            .collect::<Vec<_>>();

    let mut diffs: BTreeMap<usize, PackageDiff>
        = futures::stream::iter(compared)
            .map(|(index, from, to)| async move {
                diff::fetch_package_diff(project, &from, &to).await.ok()
                    .flatten()
                    .map(|package_diff| (index, package_diff))
            })
            .buffer_unordered(COMPARE_CONCURRENCY)
            .filter_map(|result| async move { result })
            .collect().await;

    // The updates are sorted by how much attention they deserve, so the
    // first ones are the ones whose diff we want the most
    let mut remaining_bytes
        = MAX_INLINE_DIFF_BYTES;

    for (index, update) in changes.updated.iter_mut().enumerate() {
        let Some(mut package_diff) = diffs.remove(&index) else {
            continue;
        };

        let inline_size
            = package_diff.inline_size();

        if inline_size > remaining_bytes {
            package_diff.drop_files();
        } else {
            remaining_bytes -= inline_size;
        }

        update.diff = Some(package_diff);
    }
}

pub async fn generate(project: &Project, options: &ReportOptions) -> Result<ChangeReport, Error> {
    let base
        = resolve_base(project, options).await?;

    let changed_files
        = git_utils::fetch_changed_files(project, Some(&base)).await?;

    let base_configuration
        = load_base_configuration(project, &base, &changed_files).await;

    let settings = match &base_configuration {
        Some((configuration, cwd)) => settings::diff_settings(
            &settings::LoadedConfiguration {configuration, cwd: cwd.clone()},
            &settings::LoadedConfiguration {configuration: &project.config, cwd: project.project_cwd.to_file_string()},
        ),

        None => Vec::new(),
    };

    let mut notes
        = Vec::new();

    let lockfile_path
        = project.lockfile_path();

    let lockfile_rel_path
        = lockfile_path.relative_to(&project.project_cwd)
            .map(|rel_path| rel_path.to_file_string())
            .unwrap_or_else(|_| LOCKFILE_NAME.to_string());

    let base_lockfile_content
        = git_show(project, &base, &lockfile_rel_path).await?;

    let head_lockfile_content
        = lockfile_path.fs_read_text_prealloc().ok();

    let base_lockfile
        = parse_lockfile(base_lockfile_content.as_deref());
    let head_lockfile
        = parse_lockfile(head_lockfile_content.as_deref());

    let mut packages
        = PackageChanges::default();
    let mut sources
        = SourceChanges::default();

    match (base_lockfile, head_lockfile) {
        (ParsedLockfile::Unreadable, _) => {
            notes.push("The lockfile of the base commit is in a format this version of Yarn doesn't read, so the packages it locked can't be compared with the current ones.".to_string());
        },

        (_, ParsedLockfile::Unreadable) => {
            notes.push("The lockfile of the project can't be read, so its packages can't be compared with the ones of the base commit. Running an install should fix it.".to_string());
        },

        (base_lockfile, head_lockfile) => {
            let base_lockfile = match base_lockfile {
                ParsedLockfile::Readable(lockfile) => lockfile,
                _ => Lockfile::new(),
            };

            let head_lockfile = match head_lockfile {
                ParsedLockfile::Readable(lockfile) => lockfile,
                _ => Lockfile::new(),
            };

            packages = packages::diff_packages(
                &LockedPackages::from_lockfile(&base_lockfile),
                &LockedPackages::from_lockfile(&head_lockfile),
            );

            let dependents
                = collect_dependents(project, &head_lockfile);

            let impacted_workspaces
                = collect_impacted_workspaces(project, &head_lockfile);

            let lookup = |map: &BTreeMap<(String, String), BTreeSet<String>>, name: &str, version: &str| {
                map.get(&(name.to_string(), version.to_string()))
                    .map(|workspaces| workspaces.iter().cloned().collect::<Vec<_>>())
                    .unwrap_or_default()
            };

            let dependents_of
                = |name: &str, version: &str| lookup(&dependents, name, version);
            let workspaces_of
                = |name: &str, version: &str| lookup(&impacted_workspaces, name, version);

            for update in &mut packages.updated {
                update.dependents = dependents_of(&update.name, &update.to.version);
                update.workspaces = workspaces_of(&update.name, &update.to.version);
                update.url = package_url(project, &update.to.locator, &update.to.version);
                update.compare_url = compare_url(project, &update.from, &update.to);
            }

            for addition in &mut packages.added {
                addition.dependents = dependents_of(&addition.name, &addition.locked.version);
                addition.workspaces = workspaces_of(&addition.name, &addition.locked.version);
                addition.url = package_url(project, &addition.locked.locator, &addition.locked.version);
            }

            // Within a kind of update, the packages the workspaces depend
            // on themselves come first
            packages.updated.sort_by(|a, b| {
                a.kind.cmp(&b.kind)
                    .then_with(|| a.dependents.is_empty().cmp(&b.dependents.is_empty()))
                    .then_with(|| a.name.cmp(&b.name))
                    .then_with(|| a.to.version.cmp(&b.to.version))
            });

            packages.added.sort_by(|a, b| {
                a.dependents.is_empty().cmp(&b.dependents.is_empty())
                    .then_with(|| a.name.cmp(&b.name))
                    .then_with(|| a.locked.version.cmp(&b.locked.version))
            });

            let base_sources = sources::collect_sources(
                base_configuration.as_ref().map(|(configuration, _)| configuration).unwrap_or(&project.config),
                locked_versions(&base_lockfile),
            );

            let head_sources = sources::collect_sources(
                &project.config,
                locked_versions(&head_lockfile),
            );

            sources = sources::diff_sources(&base_sources, &head_sources);
        },
    }

    if options.fetch_details && project.config.settings.enable_network.value {
        fetch_details(project, &mut packages).await;
    }

    let releases
        = releases::collect_releases(project, &base, &changed_files).await?;

    let pull_request
        = options.github.as_ref()
            .and_then(|context| context.pull_request.as_ref());

    let head = match pull_request.and_then(|pull_request| pull_request.head_sha.clone()) {
        Some(head) => Some(head),
        None => git_output(project, &["rev-parse", "--verify", "--quiet", "HEAD"]).await?,
    };

    // Workflows leave all sorts of files behind them; what a pull request
    // changes is what its commits change
    let uncommitted = match pull_request {
        Some(_) => false,
        None => git_output(project, &["status", "--porcelain"]).await?.is_some_and(|status| !status.is_empty()),
    };

    let report_project = ReportProject {
        name: project.root_workspace().name.as_str().to_string(),
        base,
        head,
        repository: options.github.as_ref().map(|context| context.repository.clone()),
        repository_url: options.github.as_ref().map(|context| context.repository_url()),
        pull_request: pull_request.map(|pull_request| pull_request.number),
        uncommitted,
        generated_at: chrono::Utc::now().format("%Y-%m-%d %H:%M UTC").to_string(),
    };

    Ok(ChangeReport {
        project: report_project,
        packages,
        settings,
        sources,
        releases,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_should_encode_versions_like_the_website_does() {
        assert_eq!(encode_uri_component("1.2.3"), "1.2.3");
        assert_eq!(encode_uri_component("1.2.3-rc.1+build"), "1.2.3-rc.1%2Bbuild");
        assert_eq!(encode_uri_component("@scope/name"), "%40scope%2Fname");
    }

    #[test]
    fn it_should_tell_missing_lockfiles_from_unreadable_ones() {
        assert!(matches!(parse_lockfile(None), ParsedLockfile::Missing));
        assert!(matches!(parse_lockfile(Some("")), ParsedLockfile::Missing));
        assert!(matches!(parse_lockfile(Some("{")), ParsedLockfile::Unreadable));
        assert!(matches!(parse_lockfile(Some("# yarn lockfile v1\n\n")), ParsedLockfile::Unreadable));
        assert!(matches!(parse_lockfile(Some("{\"__metadata\": {\"version\": 13}, \"entries\": {}}")), ParsedLockfile::Readable(_)));
    }
}
