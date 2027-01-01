use std::{future::Future, sync::Arc};

use zpm_primitives::{Descriptor, Ident, Locator, Range};
use crate::ecosystems::EcosystemExt;
use zpm_utils::{DataType, Path, ToHumanString};
use tokio::task::JoinError;

fn render_patterns(patterns: &[String], singular: &str, plural: &str) -> String {
    let list = patterns.iter()
        .map(|pattern| DataType::Code.colorize(pattern))
        .collect::<Vec<_>>()
        .join(", ");

    match patterns.len() {
        1 => format!("Pattern {list} {singular}"),
        _ => format!("Patterns {list} {plural}"),
    }
}

fn render_catalog_hint(catalogs: &[String]) -> String {
    let options = catalogs.iter()
        .map(|catalog| match catalog.as_str() {
            "default" => DataType::Code.colorize("--catalog"),
            _ => DataType::Code.colorize(&format!("--catalog={catalog}")),
        })
        .collect::<Vec<_>>()
        .join(" or ");

    match catalogs {
        [catalog] => format!("the {catalog} catalog; use {options} to upgrade its entries"),
        _ => format!("the {} catalogs; use {options} to upgrade their entries", catalogs.join(", ")),
    }
}

/// The options of `yarn add` and `yarn up` that bypass the gates rejecting a
/// version, as in "pass {}".
fn render_gate_options(age_gate: bool, trust_gate: bool) -> String {
    let options = [(age_gate, "--no-time-gate"), (trust_gate, "--no-trust-gate")].into_iter()
        .filter(|(rejects, _)| *rejects)
        .map(|(_, option)| DataType::Code.colorize(option))
        .collect::<Vec<_>>()
        .join(" and ");

    format!("{options} to {} or {}", DataType::Code.colorize("yarn add"), DataType::Code.colorize("yarn up"))
}

/// Tells that `npmTrustPolicy` rejects the version that the age gate
/// rejected, if it does.
fn render_trust_downgrade_hint(ident: &Ident, trust_downgrade: Option<&crate::npm::TrustDowngrade>) -> String {
    let Some(downgrade) = trust_downgrade else {
        return String::new();
    };

    format!(
        " {} rejects it as well: it was published {}, whereas {}@{} was published {} before it, which can be the sign of a compromised package.",
        DataType::Code.colorize("npmTrustPolicy"),
        downgrade.evidence.to_publication_string(),
        ident.to_print_string(),
        downgrade.earlier_version.to_print_string(),
        downgrade.earlier_evidence.to_publication_string(),
    )
}

fn render_backtrace(backtrace: &std::backtrace::Backtrace) -> String {
    if backtrace.status() == std::backtrace::BacktraceStatus::Captured {
        backtrace.to_string().trim_end().to_string()
    } else {
        "Run with RUST_BACKTRACE=1 to get a backtrace".to_string()
    }
}

pub async fn set_timeout<F: Future>(timeout: std::time::Duration, f: F) -> Result<F::Output, Error> {
    let res = tokio::time::timeout(timeout, f).await
        .map_err(|_| Error::TaskTimeout)?;

    Ok(res)
}

#[derive(thiserror::Error, Clone, Debug)]
pub enum Error {
    #[error("Home directory not found")]
    HomeDirectoryNotFound,

    #[error("Failed to read the requested setting: {0}")]
    ConfigurationError(#[from] zpm_config::GetError),

    #[error("Failed to hydrate the requested setting: {0}")]
    ConfigurationHydrateError(#[from] zpm_config::HydrateError),

    #[error("Invalid locator: {0}")]
    LocatorError(#[from] zpm_primitives::LocatorError),

    #[error("Internal error: the lockfile and the manifests don't describe the dependency tree this install resolved ({0}). Something that isn't stored in either of them affects the resolution; `--since` wouldn't notice when it changes.")]
    UnreconstructibleDependencyTree(String),

    #[error("Generic internal error: Please replace this error with a more specific one")]
    ReplaceMe,

    #[error("No workspace selected; use -A,--all, --from, --since, or --recursive")]
    MissingWorkspaceSelection,

    #[error("Unsupported code path")]
    Unsupported,

    #[error(transparent)]
    SwitchError(#[from] zpm_switch::Error),

    #[error("Network error: {inner}{}", extra.as_deref().map(|s| format!(" ({})", s)).unwrap_or_default())]
    HttpError { inner: Arc<reqwest::Error>, extra: Option<String> },

    #[error(transparent)]
    PathError(#[from] zpm_utils::PathError),

    #[error(transparent)]
    CrossVolumePath(#[from] zpm_utils::CrossVolumeError),

    #[error(transparent)]
    SyncError(#[from] zpm_utils::SyncError),

    #[error(transparent)]
    SyncError2(#[from] zpm_sync::SyncError),

    #[error("Private packages cannot be published")]
    CannotPublishPrivatePackage,

    #[error("Cannot publish packages with a missing name or version")]
    CannotPublishMissingNameOrVersion,

    #[error("Invalid publish access: {0}")]
    InvalidNpmPublishAccess(String),

    #[error("Invalid npm stage ID ({0}); expected a UUID in the form xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx")]
    InvalidNpmStageId(String),

    #[error("The 'latest' tag cannot be removed.")]
    CannotRemoveLatestNpmTag,

    #[error("{} is not a tag of package {}", DataType::Code.colorize(tag), ident.to_print_string())]
    NpmTagNotFound { tag: String, ident: Ident },

    #[error("No version of package {} matches {}", ident.to_print_string(), DataType::Range.colorize(range))]
    NpmNoVersionMatchesRange { ident: Ident, range: String },

    #[error("Version {} of package {} isn't published on the registry", version.to_print_string(), ident.to_print_string())]
    NpmVersionNotPublished { ident: Ident, version: zpm_semver::Version },

    #[error("Can only unpublish a single version, or a whole package; tags and ranges aren't supported ({0})")]
    InvalidNpmUnpublishSelector(String),

    #[error("Refusing to unpublish every version of package {}: the npm registry won't accept new versions of a package unpublished entirely for 24 hours. Run with {} to do this.", .0.to_print_string(), DataType::Code.colorize("--force"))]
    CannotUnpublishWholeNpmPackage(Ident),

    #[error("Refusing to unpublish version {} of package {}, its last remaining version: the package would be unpublished entirely, and the npm registry wouldn't accept new versions of it for 24 hours. Run with {} to do this.", version.to_print_string(), ident.to_print_string(), DataType::Code.colorize("--force"))]
    CannotUnpublishLastNpmVersion { ident: Ident, version: zpm_semver::Version },

    #[error("The registry didn't return the revision of package {}, which is required to modify it", .0.to_print_string())]
    MissingNpmPackumentRevision(Ident),

    #[error("Missing 'name' field in {}", .0.to_print_string())]
    MissingWorkspaceName(Path),

    #[error("Missing environment variable when creating the provenance payload: {0}")]
    MissingEnvironmentVariableForProvenancePayload(String),

    #[error("Provenance error: {0}")]
    ProvenanceError(String),

    #[error("Publishing a package with provenance requires authentication")]
    ProvenanceRequiresAuthentication,

    #[error("Serialization error: {0}")]
    SerializationError(String),

    #[error("Conflicting options: {0}")]
    ConflictingOptions(String),

    #[error("Can't link the project to itself")]
    CannotLinkToSelf,

    #[error("The linked package at {} doesn't have a name", .0.to_print_string())]
    LinkedPackageMissingName(Path),

    #[error("Checksum mismatch for {}", .0.to_print_string())]
    ChecksumMismatch(Locator),

    #[error("The lockfile would have been created by this install, which is explicitly forbidden.")]
    ImmutableLockfileCreation,

    #[error("The lockfile would have been modified by this install, which is explicitly forbidden.")]
    ImmutableLockfileModification,

    #[error("The lockfile lacks the checksums of packages restricted to some systems ({packages}), which this install would have added. Immutable installs require them: run {} without {} on a project whose {} setting lists every system it's installed on (this one is {system}), and commit the result.", DataType::Code.colorize("yarn install"), DataType::Code.colorize("--immutable"), DataType::Code.colorize("systemSet"))]
    ImmutableLockfileMissingChecksums {packages: String, system: String},

    #[error("Cannot autofix a lockfile when running an immutable install.")]
    ImmutableLockfileAutofix,

    #[error("Some dependencies aren't sorted alphabetically in {}. Installs sort them, which is explicitly forbidden here; run {} without {} and commit the result.", .0, DataType::Code.colorize("yarn install"), DataType::Code.colorize("--immutable"))]
    ImmutablePackageManifest(String),

    #[error("The members of the Cargo workspace in {} aren't the workspaces of the project. Installs update them, which is explicitly forbidden here; run {} without {} and commit the result.", .0.to_print_string(), DataType::Code.colorize("yarn install"), DataType::Code.colorize("--immutable"))]
    ImmutableCargoWorkspace(Path),

    #[error("{} isn't what the Yarn lockfile and the Cargo.toml files make it. Installs update it, which is explicitly forbidden here; run {} without {} and commit the result.", .0.to_print_string(), DataType::Code.colorize("yarn install"), DataType::Code.colorize("--immutable"))]
    ImmutableCargoLock(Path),

    #[error("{} doesn't include the crates installed by Yarn. Installs update it, which is explicitly forbidden here; run {} without {} and commit the result.", .0.to_print_string(), DataType::Code.colorize("yarn install"), DataType::Code.colorize("--immutable"))]
    ImmutableCargoConfig(Path),

    #[error("Git returned an error when attempting to autofix the lockfile: {0}")]
    LockfileAutofixGitError(String),

    #[error("The argument folder didn't get created by 'yarn patch'")]
    NotAPatchFolder(Path),

    #[error("Git returned an error when attempting to diff the folders: {0}")]
    DiffFailed(String),

    #[error("No changes found when attempting to diff the folders")]
    EmptyDiff,

    #[error("The lockfile was generated by Yarn Classic (1.x); migrating it requires an install without --immutable (run yarn install, then commit the updated lockfile)")]
    ClassicLockfileImmutableMigration,

    #[error("The dependencies are locked by {}, which isn't a Yarn lockfile; migrating it requires an install without --immutable (run yarn install, then commit the generated lockfile)", DataType::Path.colorize(.0))]
    ForeignLockfileImmutableMigration(String),

    #[error("Cache entry required but missing for {0:?}.")]
    ImmutableCache(Locator),

    #[error("{} appears to be unused and would be marked for deletion, but the cache is immutable", .0.to_print_string())]
    ImmutableCacheCleanup(Path),

    #[error("Cache path does not exist ({}).", .0.to_print_string())]
    MissingCacheFolder(Path),

    #[error("Request to '{0}' has been blocked because of your configuration settings.")]
    NetworkDisabledError(reqwest::Url),

    #[error("Request to '{0}' has been blocked because it doesn't match any of the patterns in 'approvedSources'. To approve it, add a matching pattern (for example '{0}') to 'approvedSources' in your .yarnrc.yml, or use '**' to approve all git repositories and tarball URLs.")]
    UnapprovedSourceError(String),

    #[error("Unsafe http requests must be explicitly whitelisted in your configuration ({}).", .0.host_str().expect("\"http:\" URL should have a host"))]
    UnsafeHttpError(reqwest::Url),

    #[error("Algolia registry error")]
    AlgoliaRegistryError(Arc<reqwest::Error>),

    #[error("Authentication error: {0}")]
    AuthenticationError(String),

    #[error("Failed to change the current working directory")]
    FailedToChangeCwd,

    #[error("Failed to retrieve the latest Yarn Classic version")]
    FailedToRetrieveLatestClassicVersion,

    #[error("Format error ({0})")]
    FormatError(#[from] zpm_formats::Error),

    #[error("File parsing error ({0})")]
    FileParsingError(#[from] zpm_parsers::Error),

    #[error("Semver error ({0})")]
    SemverError(#[from] zpm_semver::Error),

    #[error("URL error ({0})")]
    UrlError(#[from] url::ParseError),

    #[error("Invalid ident ({0})")]
    InvalidIdent(String),

    #[error("Workspace profile not found ({0})")]
    WorkspaceProfileNotFound(String),

    #[error("{} any dependency declared by the workspaces or the workspace profiles of this project", render_patterns(.0, "doesn't match", "don't match"))]
    UnmatchedDependencyPatterns(Vec<String>),

    #[error("{} the dependencies of workspaces of other ecosystems than the selected ones; use the -e,--ecosystem option ({}) to upgrade them", render_patterns(patterns, "only matches", "only match"), ecosystems.iter().map(|ecosystem| DataType::Code.colorize(ecosystem.option_name())).collect::<Vec<_>>().join(", "))]
    UnmatchedEcosystemPatterns {
        patterns: Vec<String>,
        ecosystems: Vec<zpm_primitives::EcosystemName>,
    },

    #[error("{} any entry of the {catalog} catalog", render_patterns(patterns, "doesn't match", "don't match"))]
    UnmatchedCatalogPatterns {
        catalog: String,
        patterns: Vec<String>,
    },

    #[error("{} dependencies whose range is set by {}", render_patterns(patterns, "only matches", "only match"), render_catalog_hint(catalogs))]
    CatalogDependencyPatterns {
        patterns: Vec<String>,
        catalogs: Vec<String>,
    },

    #[error("Catalog not found ({0})")]
    CatalogNotFound(String),

    #[error("Catalog entry not found ({catalog}:{})", ident.to_print_string())]
    CatalogEntryNotFound { catalog: String, ident: Ident },

    #[error("Catalog entry references itself ({catalog}:{})", ident.to_print_string())]
    CatalogCycle { catalog: String, ident: Ident },

    #[error("The {} peer dependency of {} references the {catalog} catalog, which doesn't exist", ident.to_print_string(), locator.to_print_string())]
    PeerCatalogNotFound { locator: Locator, ident: Ident, catalog: String },

    #[error("The {} peer dependency of {} references the {catalog} catalog, which doesn't have an entry for it", ident.to_print_string(), locator.to_print_string())]
    PeerCatalogEntryNotFound { locator: Locator, ident: Ident, catalog: String },

    #[error("The {} peer dependency of {} references the {catalog} catalog, whose entry ({range}) can't be used as a peer range", ident.to_print_string(), locator.to_print_string())]
    InvalidPeerCatalogEntry { locator: Locator, ident: Ident, catalog: String, range: String },

    #[error("Package manifest not found ({})", .0.to_print_string())]
    ManifestNotFound(Path),

    #[error("Package manifest failed to parse ({}): {}", .0.to_print_string(), .1)]
    ManifestParseError(Path, Arc<dyn std::error::Error + Send + Sync>),

    #[error("Invalid value for --{option}: expected to be at least {min} (got {value})")]
    InvalidOptionMin {
        option: String,
        min: i64,
        value: i64,
    },

    #[error("Some workspaces have been modified but their version hasn't been bumped:\n{0}")]
    VersionCheckFailed(String),

    #[error("The nearest package directory ({}) doesn't seem to be part of the project declared in {}.", nearest_path.to_print_string(), project_path.to_print_string())]
    PackageDirectoryNotInProject {
        nearest_path: Path,
        project_path: Path,
    },

    #[error("Invalid descriptor ({0})")]
    InvalidDescriptor(String),

    #[error("Invalid range ({0})")]
    InvalidRange(String),

    #[error("Invalid reference ({0})")]
    InvalidReference(String),

    #[error("Project not found ({p})", p = .0.to_print_string())]
    ProjectNotFound(Path),

    #[error("Invalid value; expected an ident or a locator ({0})")]
    InvalidIdentOrLocator(String),

    #[error("Tag not found ({0})")]
    TagNotFound(String),

    #[error("The `{tag}` tag of {ident} points to an invalid semver version ({version})", tag = .1, ident = .0.to_print_string(), version = .2)]
    InvalidDistTagVersion(Ident, String, String),

    #[error("The registry lists {version} as a version of {ident}, but it isn't a valid semver version", version = .1, ident = .0.to_print_string())]
    InvalidRegistryVersion(Ident, String),

    #[error("Package not found ({})", .0.to_print_string())]
    PackageNotFound(Ident),

    #[error("No matching variant found for {}", .0.to_print_string())]
    NoMatchingVariantFound(Locator),

    #[error("Encountered a stack overflow when resolving peer dependencies: the dependency tree is more than {max_depth} levels deep (… → {}). This is usually caused by a dependency cycle through peer dependencies, or by an extremely deep dependency chain.", stack_excerpt.iter().map(|locator| locator.to_print_string()).collect::<Vec<_>>().join(" → "))]
    StackOverflowResolution {
        max_depth: usize,
        stack_excerpt: Vec<Locator>,
    },

    #[error("No candidates found for {}", .0.to_print_string())]
    NoCandidatesFound(Range),

    #[error("Node.js {0} isn't available for {1}: the builds for musl-based systems are made separately from the releases they follow, and not for all of them")]
    MissingNodeBuild(String, String),

    #[error(
        "No candidates old enough for {}: {} requires versions to be at least {} old, and the newest one that matches, {}@{}, was published on {}.{} To install it anyway, add it to {}, or pass {}.",
        range.to_print_string(),
        DataType::Code.colorize("npmMinimalAgeGate"),
        minimal_age.to_print_string(),
        ident.to_print_string(),
        version.to_print_string(),
        released.format("%Y-%m-%d %H:%M UTC"),
        render_trust_downgrade_hint(ident, trust_downgrade.as_deref()),
        DataType::Code.colorize("npmPreapprovedPackages"),
        render_gate_options(true, trust_downgrade.is_some()),
    )]
    NoCandidatesOldEnough {
        range: Range,
        ident: Ident,
        version: zpm_semver::Version,
        released: chrono::DateTime<chrono::Utc>,
        minimal_age: std::time::Duration,
        /// Set when `npmTrustPolicy` rejects the version as well, in which
        /// case both have to be bypassed to install it.
        trust_downgrade: Option<Box<crate::npm::TrustDowngrade>>,
    },

    #[error(
        "No candidates trusted enough for {}: {} rejects the versions published with weaker trust evidence than an earlier version, and the newest one that matches, {}@{}, was published {}, whereas {}@{} was published {} before it. This can be the sign of a compromised package. To install it anyway, add it to {}, or pass {}.",
        range.to_print_string(),
        DataType::Code.colorize("npmTrustPolicy"),
        ident.to_print_string(),
        version.to_print_string(),
        evidence.to_publication_string(),
        ident.to_print_string(),
        earlier_version.to_print_string(),
        earlier_evidence.to_publication_string(),
        DataType::Code.colorize("npmPreapprovedPackages"),
        render_gate_options(false, true),
    )]
    NoCandidatesTrustedEnough {
        range: Range,
        ident: Ident,
        version: zpm_semver::Version,
        evidence: crate::npm::TrustEvidence,
        earlier_version: zpm_semver::Version,
        earlier_evidence: crate::npm::TrustEvidence,
    },

    #[error("I/O error ({inner})\n\n{}", render_backtrace(backtrace))]
    IoError {
        inner: Arc<std::io::Error>,
        backtrace: Arc<std::backtrace::Backtrace>,
    },

    #[error("Time error: {0}")]
    TimeError(#[from] std::time::SystemTimeError),

    #[error("Chrono error: {0}")]
    ChronoError(#[from] chrono::ParseError),

    #[error("Invalid glob pattern ({0})")]
    InvalidGlob(String),

    #[error("Glob error")]
    GlobError(#[from] globset::Error),

    #[error("Glob walk error")]
    GlobWalkError(#[from] Arc<wax::walk::WalkError>),

    #[error("UTF-8 error")]
    Utf8Error(#[from] Arc<std::str::Utf8Error>),

    #[error("UTF-8 error")]
    Utf8Error2(#[from] std::str::Utf8Error),

    #[error("Non-UTF-8 path")]
    NonUtf8Path,

    #[error("Error parsing an integer value")]
    ParseIntError(#[from] std::num::ParseIntError),

    #[error("Invalid SHA256 data")]
    InvalidSha256(String),

    #[error("Invalid YAML data")]
    InvalidYamlData(#[from] Arc<serde_yaml::Error>),

    #[error("DNS resolution error")]
    DnsResolutionError(Arc<dyn std::error::Error + Send + Sync>),

    #[error("Invalid workspace pattern ({0})")]
    InvalidWorkspacePattern(String),

    #[error("Invalid file pattern ({0})")]
    InvalidFilePattern(String),

    #[error("Remote error ({0:?})")]
    RemoteRegistryError(Arc<reqwest::Error>),

    #[error("An error occurred while reading the lockfile from disk")]
    LockfileReadError(Arc<std::io::Error>),

    #[error("An error occurred while parsing the lockfile: {0}")]
    LockfileParseError(zpm_parsers::Error),

    #[error("Can't perform this operation without a git root")]
    NoGitRoot,

    #[error("Can't perform this operation with zero base refs specified")]
    NoBaseRefs,

    #[error("No merge base could be found between any of HEAD and {args}", args = .0.join(", "))]
    NoMergeBaseFound(Vec<String>),

    #[error("Can't find the commit to compare the project with ({0}); the history of the repository may need to be fetched first")]
    ReportBaseNotFound(String),

    #[error("Can't find the commit the branch forked from; fetch the history of the repository (with actions/checkout, by setting {} to 0), or use {} to tell which ref to compare the project with", DataType::Code.colorize("fetch-depth"), DataType::Code.colorize("--since"))]
    ReportBaseUnknown,

    #[error("Publishing a report on a pull request requires a GitHub token; set the {} environment variable", DataType::Code.colorize("GITHUB_TOKEN"))]
    GithubTokenNotFound,

    #[error("Publishing a report requires running from a GitHub Actions workflow triggered by a pull request")]
    GithubPullRequestNotFound,

    #[error("GitHub refused the pull request artifact (HTTP {status}): {message}")]
    GithubArtifactError { status: u16, message: String },

    #[error("An error occurred while parsing the Yarn Berry lockfile: {0}")]
    LegacyLockfileParseError(Arc<serde_yaml::Error>),

    #[error("An error occurred while parsing your configuration: {0}")]
    ConfigurationParseError(Arc<dyn std::error::Error + Send + Sync>),

    #[error("Lockfile generation error: {0}")]
    LockfileGenerationError(zpm_parsers::Error),

    #[error("Package map generation error: {0}")]
    PackageMapGenerationError(String),

    #[error("Incompatible options: {}", .0.join(", "))]
    IncompatibleOptions(Vec<String>),

    #[error("--immutable and --immutable-cache cannot be used with --mode=update-lockfile")]
    ImmutableWithUpdateLockfile,

    #[error("Repository clone failed")]
    RepositoryCloneFailed(String),

    #[error("Repository checkout failed")]
    RepositoryCheckoutFailed(String, String),

    #[error("Invalid Git commit ({0})")]
    InvalidGitCommit(String),

    #[error("Invalid Git branch ({0})")]
    InvalidGitBranch(String),

    #[error("Invalid dedupe strategy ({0})")]
    InvalidDedupeStrategy(String),

    #[error("Invalid SBOM format ({0}); expected cyclonedx or spdx")]
    InvalidSbomFormat(String),

    #[error("Invalid report export format ({0}); expected html")]
    InvalidReportExportFormat(String),

    #[error("Invalid SOURCE_DATE_EPOCH ({0}); expected a number of seconds since the Unix epoch")]
    InvalidSourceDateEpoch(String),

    #[error("Invalid Git specifier")]
    InvalidGitSpecifier,

    #[error("Unknown error")]
    UnknownError(Arc<Box<dyn std::error::Error + Send + Sync>>),

    #[error("Invalid tar file path ({0})")]
    InvalidTarFilePath(String),

    #[error("The package contains paths that only differ by case ({} and {}); they would conflict on case-insensitive filesystems, which macOS and Windows use by default", .0.to_print_string(), .1.to_print_string())]
    CaseConflictingPaths(Path, Path),

    #[error("Missing package manifest")]
    MissingPackageManifest,

    #[error("Missing package name")]
    MissingPackageName,

    #[error("We don't know how to infer the package name with only the provided range ({})", .0.to_print_string())]
    UnsufficientLooseDescriptor(Range),

    #[error("Config key not found ({0})")]
    ConfigKeyNotFound(String),

    #[error("Invalid config value for {0} ({1})")]
    InvalidConfigValue(String, String),

    #[error("Package conversion error ({0})")]
    PackageConversionError(Arc<Box<dyn std::error::Error + Send + Sync>>),

    #[error("Workspace not found ({})", .0.to_print_string())]
    WorkspaceNotFound(Ident),

    #[error("Workspace path not found ({})", .0.to_print_string())]
    WorkspacePathNotFound(Path),

    #[error("Constraints configuration file not found")]
    ConstraintsConfigNotFound,

    #[error("Constraint check failed; run {} for more details", DataType::Code.colorize("yarn constraints"))]
    AutoConstraintsError,

    #[error("Install state file not found; please run an install operation first")]
    InstallStateNotFound,

    #[error("Invalid install state; please run an install operation to fix it")]
    InvalidInstallState,

    #[error("Commands can only be run from focused workspaces and their dependencies")]
    WorkspaceNotInstalled,

    #[error("Couldn't find a package matching the current working directory")]
    ActivePackageNotFound,

    #[error("The active package is not a workspace")]
    ActivePackageNotWorkspace,

    #[error("Usage Error: Couldn't find a script named \"{0}\"")]
    ScriptNotFound(String),

    #[error("Global script not found ({0})")]
    GlobalScriptNotFound(String),

    #[error("Multiple definitions of the same global script ({0})")]
    AmbiguousScriptName(String),

    #[error("Binary not found ({0})")]
    BinaryNotFound(String),

    #[error("Usage Error: Couldn't find a binary named \"{}\" for package \"{}\"", .0, .1.to_print_string())]
    BinaryNotFoundForPackage(String, Locator),

    #[error("Task file parse error: {0}")]
    TaskParseError(#[source] zpm_tasks::Error),

    #[error("Task resolution error: {0}")]
    TaskResolveError(#[source] zpm_tasks::Error),

    #[error("Task workspace not found: {}", .0.as_str())]
    TaskWorkspaceNotFound(Ident),

    #[error("Task '{}' not found in workspace '{}'", task_name, workspace.as_str())]
    TaskNotFound { workspace: Ident, task_name: String },

    #[error("No taskfile found in {}", .0.to_print_string())]
    TaskFileNotFound(Path),

    #[error("Task execution failed: {0}")]
    TaskJoinError(String),

    #[error("Invalid task name: {0}")]
    TaskNameParseError(String),

    #[error("IPC connection failed: {0}")]
    IpcConnectionFailed(String),

    #[error("IPC error: {0}")]
    IpcError(String),

    #[error("Task push failed: {0}")]
    TaskPushFailed(String),

    #[error("The task interface requires an interactive terminal")]
    TasksUiRequiresTerminal,

    #[error("The task interface failed: {0}")]
    TasksUiFailed(String),

    #[error("The upgrade interface requires an interactive terminal; use {} to upgrade dependencies without it", DataType::Code.colorize("yarn up"))]
    UpgradeInteractiveRequiresTerminal,

    #[error("The upgrade interface failed: {0}")]
    UpgradeInteractiveFailed(String),

    #[error("Task execution failed: {0}")]
    TaskExecutionFailed(String),

    #[error("Missing context_id: task operations require a context_id (either provided directly or inherited from parent task)")]
    MissingContextId,

    #[error("JSON serialization error: {0}")]
    JsonSerializeError(String),

    #[error("Binary failed to spawn: {error} ({}, in {})", DataType::Code.colorize(name), path.to_print_string())]
    SpawnFailed { name: String, path: Path, error: Arc<Box<dyn std::error::Error + Send + Sync>> },

    #[error("Running scripts on Windows requires bash; install Git for Windows (https://gitforwindows.org) or add a bash executable to your PATH")]
    ScriptShellNotFound,

    #[error("The project at {} must be trusted before Yarn can run install scripts; run {} to trust it.", .0.to_print_string(), DataType::Code.colorize(&format!("yarn switch trust --set true {}", .0.to_print_string())))]
    ProjectTrustRequired(Path),

    #[error("The project at {} isn't trusted, so Yarn won't run install scripts.", .0.to_print_string())]
    ProjectNotTrusted(Path),

    #[error("The project at {} must be trusted before Yarn can interpolate project configuration; run {} to trust it.", .0.to_print_string(), DataType::Code.colorize(&format!("yarn switch trust --set true {}", .0.to_print_string())))]
    ProjectTrustRequiredForConfigurationInterpolation(Path),

    #[error("The project at {} isn't trusted, so Yarn won't interpolate project configuration.", .0.to_print_string())]
    ProjectNotTrustedForConfigurationInterpolation(Path),

    #[error("No binaries available in the dlx context")]
    MissingBinariesDlxContent,

    #[error("Ambiguous dlx context; use the -p syntax to clarify package and binary names")]
    AmbiguousDlxContext,

    #[error("Circular build dependency detected")]
    CircularBuildDependency(Locator),

    #[error("Some build scripts failed to run")]
    BuildScriptsFailedToRun,

    #[error("{} lists {} as dependency, but only workspaces can depend on exec: packages.", .parent.to_print_string(), .descriptor.to_print_string())]
    ExecDependencyFromNonWorkspace {
        parent: Locator,
        descriptor: Descriptor,
    },

    #[error("{} can't be built with the exec: protocol because all scripts have been disabled.", .0.to_print_string())]
    ExecScriptsDisabled(Locator),

    #[error("Invalid pack pattern ({0})")]
    InvalidPackPattern(String),

    #[error("Invalid url ({0})")]
    InvalidUrl(String),

    #[error("Invalid git url ({0})")]
    InvalidGitUrl(String),

    #[error("Child process failed ({0})")]
    ChildProcessFailed(String),

    #[error("Child process failed ({}); check {} for details", .0, .1.to_print_string())]
    ChildProcessFailedWithLog(String, Path),

    #[error("Failed to interpret as an utf8 string")]
    FromUtf8Error(#[from] std::string::FromUtf8Error),

    #[error("Unrecognized pragma in patch file ({0})")]
    UnrecognizedPatchPragma(String),

    #[error("Unsufficient pragma context")]
    UnsufficientPragmaContext,

    #[error("Hunk lines encountered before the hunk header")]
    HunkLinesBeforeHeader,

    #[error("Invalid hunk header ({0})")]
    InvalidHunkHeader(String),

    #[error("Invalid diff line ({0})")]
    InvalidDiffLine(String),

    #[error("Invalid path in patch file ({0})")]
    InvalidPatchPath(String),

    #[error("Hunk integrity check failed")]
    HunkIntegrityCheckFailed,

    #[error("Invalid mode in patch file ({0})")]
    InvalidModeInPatchFile(u32),

    #[error("Unable to parse patch file: No changes found")]
    EmptyPatchFile,

    #[error("Missing rename target in patch file")]
    MissingRenameTarget,

    #[error("Missing source path")]
    MissingFromPath,

    #[error("Missing target path")]
    MissingToPath,

    #[error("The patch file for {} doesn't exist: {}{}", package.to_print_string(), path.to_print_string(), dependent.as_ref().map(|dependent| format!(" (referenced by {})", dependent.to_print_string())).unwrap_or_default())]
    PatchFileNotFound {
        path: Path,
        package: Locator,
        dependent: Option<Locator>,
    },

    #[error("Patched file not found ({})", .0.to_print_string())]
    PatchedFileNotFound(Path),

    #[error("Unmatched hunk")]
    UnmatchedHunk(usize),

    #[error("Invalid resolution: {0}")]
    InvalidResolution(String),

    #[error("The workspaces of the {island} island disagree on the version to use: {} and {} differ, and an island only has one", first.to_print_string(), second.to_print_string())]
    ConflictingIslandEngines {
        island: String,
        first: Path,
        second: Path,
    },

    #[error("{} sets {key} to {existing}, but {project} would set it to {value}; remove the {key} line from {} and run the import again", path.to_print_string(), path.to_print_string())]
    ConflictingImportedSetting {
        path: Path,
        key: String,
        existing: String,
        value: String,
        project: String,
    },

    #[error("{} is lazy, but isn't an archive that can be extracted", .0.to_print_string())]
    LazyPackageNotArchive(Locator),

    #[error("Couldn't extract {} to {}", .0.to_print_string(), .1)]
    LazyPackageExtraction(Locator, String),

    #[error("{} doesn't provide a binary named {}", .0.to_print_string(), .1)]
    LazyBinaryNotFound(Locator, String),

    #[error("{} is lazy, but the last install didn't reserve a location for it; run an install first", .0.to_print_string())]
    LazyPackageNotLinked(Locator),

    #[error("Bad resolution")]
    BadResolution(Descriptor, Locator),

    #[error("The lockfile pins {} to {}, but that locator no longer satisfies the descriptor", .0.to_print_string(), .1.to_print_string())]
    ResolutionMismatch(Descriptor, Locator),

    #[error("The checksum for {0} has been modified by this install")]
    ImmutablePatternViolation(String),

    #[error("Task timeout")]
    TaskTimeout,

    #[error("Invalid install mode ({0})")]
    InvalidInstallMode(String),

    #[error("Invalid benchmark name ({0}); expected one of: gatsby, monorepo, next")]
    InvalidBenchName(String),

    #[error("Invalid benchmark mode ({0}); expected one of: install-full-cold, install-cache-only, install-cache-and-lock, install-ready")]
    InvalidBenchMode(String),

    #[error("Internal error: Join failed ({0})")]
    JoinFailed(#[from] Arc<JoinError>),

    #[error("Your version of npm doesn't support workspaces")]
    UnsupportedNpmWorkspaces(zpm_semver::Version),

    #[error("Cache cleanup is disabled (the `enableCacheClean` setting is `false`)")]
    CacheCleanDisabled,

    #[error("Invalid strategy: \"{}\". Expected a valid semver or one of \"major\", \"minor\", \"patch\", \"premajor\", \"preminor\", \"prepatch\", \"prerelease\", \"decline\".{}", .0, .1.as_ref().map(|suggestion| format!(" Did you mean to use \"{}\"?", suggestion)).unwrap_or_default())]
    InvalidVersionStrategy(String, Option<String>),

    #[error("Can't bump the version if there wasn't a version to begin with - set an initial version then run the command again.")]
    NoVersionFoundForActiveWorkspace,

    #[error("No existing version found for workspace {}", .0.to_print_string())]
    NoVersionFoundForWorkspace(Ident),

    #[error("Recursive version apply is not implemented yet")]
    RecursiveVersionApplyNotImplemented,

    #[error("Cannot bump {} to a lower version ({}) than the current one ({}); use --force to bypass this check", .0.to_print_string(), .2.to_print_string(), .1.to_print_string())]
    VersionBumpLowerThanCurrent(Ident, zpm_semver::Version, zpm_semver::Version),

    #[error("Can't bump the version to one that would be lower than the current deferred one ({}); use --force to bypass this check", .0.to_print_string())]
    VersionBumpLowerThanDeferred(zpm_semver::Version),

    #[error("No versioning file found")]
    VersioningFileNotFound,

    #[error("Multiple versioning files found")]
    MultipleVersioningFilesFound,

    #[error("Failed to get detected root")]
    FailedToGetSwitchDetectedRoot,

    #[error("The following options of the run command cannot be used when running scripts: {}", .0.join(", "))]
    InvalidRunScriptOptions(Vec<String>),

    #[error("Rustup doesn't seem to be installed; first install it by running {}", DataType::Code.colorize("curl https://sh.rustup.rs | bash"))]
    MissingRustup,

    #[error("Samply doesn't seem to be installed; first install it by running {}", DataType::Code.colorize("curl https://github.com/mstange/samply/releases/download/samply-v0.13.1/samply-installer.sh | sh"))]
    MissingSamply,

    #[error("Missing fetch for locator: {0:?}")]
    MissingFetch(Locator),

    #[error("Missing resolution for descriptor: {0:?}")]
    MissingResolution(Descriptor),

    #[error("Invalid Cargo manifest {}: {}", .0.to_print_string(), .1)]
    InvalidCargoManifest(Path, String),

    #[error("There's no Cargo workspace to import: {} doesn't exist", .0.to_print_string())]
    MissingCargoWorkspace(Path),

    #[error("The root of the project has a crate, but it's a package (its package.json); move the crate to a folder of its own (listing it in the `members` of the root Cargo.toml), then import it again")]
    RootCrate,

    #[error("The {} island installs the crates, but isn't in the .yarnrc.yml of the project; add the imported crates to its workspaces", DataType::Code.colorize(.0))]
    ImportedIslandNotFound(String),

    #[error("The crates would be in the island {}, which the project already has for something else", DataType::Code.colorize(.0))]
    ConflictingImportedIsland(String),

    #[error("Yarn can't install what {} depends on: {}", .0.to_print_string(), .1)]
    UnsupportedCargoManifest(Path, String),

    #[error("The workspace in {} has both a package.json and a Cargo.toml; a workspace is either a package or a crate, so they must be in separate folders", .0.to_print_string())]
    MixedWorkspaceManifests(Path),

    #[error("The islands {} all use the cargo linker; the crates of a project are a single Cargo workspace, and must thus be in a single island", .0.join(", "))]
    MultipleCargoIslands(Vec<String>),

    #[error("Invalid Cargo configuration {}: {}", .0.to_print_string(), .1)]
    InvalidCargoConfig(Path, String),

    #[error("Yarn can't update the Cargo configuration {}: {}", .0.to_print_string(), .1)]
    UnsupportedCargoConfig(Path, String),

    #[error("Invalid Cargo lockfile {}: {}", .0.to_print_string(), .1)]
    InvalidCargoLock(Path, String),

    #[error("The archive of {name}@{version} isn't the one that {} locked. Releases never change, so one of them can't be trusted; if it's the lockfile, remove it.", .lock_path.to_print_string())]
    CargoLockChecksumMismatch {
        name: String,
        version: String,
        lock_path: Path,
    },

    #[error("Invalid ecosystem ({}); expected one of {}", .0, zpm_primitives::EcosystemName::ALL.iter().map(|ecosystem| ecosystem.option_name()).collect::<Vec<_>>().join(", "))]
    InvalidEcosystem(String),

    #[error("{} isn't a range of the {} packages: {}; name its protocol if it's a package of another registry", .0.to_print_string(), .1.registry_name(), .2)]
    InvalidBareRange(Descriptor, zpm_primitives::EcosystemName, String),

    #[error("{} is a dependency of a package of {}, which can't install it: {}", .0.to_print_string(), DataType::Code.colorize(.1.as_str()), .2)]
    UnsupportedLocation(Descriptor, zpm_primitives::EcosystemName, String),

    #[error("{} is used by workspaces of several ecosystems ({}), which would each read its range differently; name the protocol of the registry it's for", .0.to_print_string(), .1.iter().map(|ecosystem| ecosystem.registry_name()).collect::<Vec<_>>().join(", "))]
    AmbiguousBareRange(Descriptor, Vec<zpm_primitives::EcosystemName>),

    #[error("Can't upgrade the {} crate: {}", .0.to_print_string(), .1)]
    UnsupportedCrateUpgrade(Ident, String),

    #[error("{} is a crate, which this command doesn't support", .0.to_print_string())]
    UnsupportedCrateDescriptor(crate::descriptor_loose::LooseDescriptor),

    #[error("The {} workspace is a crate, which this command doesn't support", .0.to_print_string())]
    UnsupportedCrateWorkspace(Ident),

    #[error("{} is a crate, which only the crates can depend on", .0.to_print_string())]
    CrateDependencyOfPackage(Descriptor),

    #[error("{} depends on {}, which is a workspace with a {}; a workspace can only depend on the workspaces whose manifest is of the same format", .workspace.to_print_string(), .descriptor.to_print_string(), .kind.file_name())]
    CrossFormatDependency {workspace: Ident, descriptor: Descriptor, kind: crate::manifests::ManifestKind},

    #[error("Can't add {} to {}: {}", .0, .1.to_print_string(), .2)]
    UnsupportedManifestDependency(String, Path, String),

    #[error("The crate in {} has the same name as the workspace in {}: {}", .2.to_print_string(), .1.to_print_string(), DataType::Code.colorize(.0))]
    DuplicateCrateName(String, Path, Path),

    #[error("{} is a crate; Yarn doesn't change the versions of the crates, which are in their Cargo.toml", .0.to_print_string())]
    UnsupportedCrateRelease(Ident),

    #[error("Crate {} isn't in the index", DataType::Code.colorize(.0))]
    CrateNotFound(String),

    #[error("Crate {} isn't in the index; its name is {}", DataType::Code.colorize(.0), DataType::Code.colorize(.1))]
    MisspelledCrate(String, String),

    #[error("Version {} of crate {} isn't in the index", DataType::Code.colorize(.1), DataType::Code.colorize(.0))]
    CrateVersionNotFound(String, String),

    #[error("The repository {} doesn't have a crate named {}", .1, DataType::Code.colorize(.0))]
    CrateNotInRepository(String, String),

    #[error("There's no crate {} with the version {} in the repository", DataType::Code.colorize(.0), DataType::Code.colorize(.1))]
    CrateVersionNotInRepository(String, String),

    #[error("Crate {} uses the git submodule {}, which isn't supported yet", DataType::Code.colorize(.0), .1.to_print_string())]
    CrateWithSubmodules(String, Path),

    #[error("In the repository {0}: {1}")]
    InvalidCargoRepository(String, std::sync::Arc<Error>),

    #[error("Cargo considers {} and {} to be the same repository; its URL must be the same everywhere", .0, .1)]
    DuplicateCargoRepository(String, String),

    #[error("The Cargo index at {0} can't be read: {1}")]
    InvalidCargoIndex(String, String),

    // The install reports name the package already
    #[error("This version of Yarn doesn't support the protocol of this range")]
    UnsupportedDescriptor(Descriptor),

    #[error("This version of Yarn doesn't support the protocol of this package")]
    UnsupportedLocator(Locator),

    #[error("Island resolution failed for island '{}': {}", .island_id, .message)]
    IslandResolutionFailed {
        island_id: String,
        message: String,
    },

    #[error("Workspace '{}' belongs to multiple islands: {}", .ident.to_print_string(), .islands.join(", "))]
    WorkspaceInMultipleIslands {
        ident: Ident,
        islands: Vec<String>,
    },

    #[error("Island '{}' has no matching workspaces", .0)]
    EmptyIsland(String),

    #[error("The pattern {} of island '{}' only matches workspaces of other ecosystems than {}, which its linker installs{}", DataType::Code.colorize(pattern), island_id, DataType::Code.colorize(ecosystem.as_str()), hint)]
    IslandPatternWithoutWorkspaces {island_id: String, pattern: String, ecosystem: zpm_primitives::EcosystemName, hint: &'static str},

    #[error("Workspace '{}' is of the {} ecosystem; only an island can install it, the project installing the npm ones", .0.to_print_string(), DataType::Code.colorize(.1.as_str()))]
    WorkspaceOutsideIslands(Ident, zpm_primitives::EcosystemName),

    #[error("{}: a package.json can't be of the {} ecosystem (its workspace would have to be described by a {})", .0.to_print_string(), DataType::Code.colorize(.1.as_str()), .2)]
    UnsupportedManifestEcosystem(Path, zpm_primitives::EcosystemName, &'static str),

    #[error("This command can only be called within a Yarn Switch context. Please run this command through `yarn` instead of calling the binary directly.")]
    MissingYarnSwitchContext,

    // Silent error; no particular message, just exit with an exit code 1
    #[error("")]
    SilentError,
}

impl Error {
    pub fn ignore<T, F: FnOnce(&Error) -> bool>(self, f: F) -> Result<Option<T>, Error> {
        match f(&self) {
            true => Ok(None),
            false => Err(self),
        }
    }
}

impl From<JoinError> for Error {
    fn from(error: JoinError) -> Self {
        Arc::new(error).into()
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Error::IoError {
            inner: Arc::new(error),
            backtrace: Arc::new(zpm_utils::capture_backtrace()),
        }
    }
}

impl From<wax::walk::WalkError> for Error {
    fn from(error: wax::walk::WalkError) -> Self {
        Arc::new(error).into()
    }
}


impl From<std::convert::Infallible> for Error {
    fn from(_: std::convert::Infallible) -> Self {
        unreachable!()
    }
}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Error::HttpError { inner: Arc::new(error), extra: None }
    }
}
