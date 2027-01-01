use std::{borrow::Cow, collections::{BTreeMap, BTreeSet, HashSet, btree_map}, sync::{Arc, LazyLock, Mutex}};

use chrono::{DateTime, Utc};
use colored::Colorize;
use futures::future::{BoxFuture, FutureExt};
use futures::stream::{FuturesUnordered, StreamExt};
use rayon::iter::{IntoParallelIterator, IntoParallelRefIterator, ParallelIterator};
use zpm_config::PackageExtension;
use zpm_primitives::{CargoGitSelector, CatalogRange, Descriptor, EcosystemName, GitRange, Ident, Locator, PatchRange, PeerRange, Range, Reference, SemverDescriptor, SemverPeerRange, ShorthandReference, WorkspaceIdentRange, WorkspaceIdentReference};
use zpm_utils::{DataType, Hash64, IoResultExt, Path, ToHumanString, UrlEncoded};
use rkyv::Archive;
use serde::{Deserialize, Serialize};
use zpm_utils::{FromFileString, ToFileString};

use crate::{
    build, cache::CompositeCache, cargo::git::{CargoRepositories, is_full_commit}, constraints::check_constraints, content_flags::ContentFlags, ecosystems::{BareRange, EcosystemExt, EcosystemInputs, EcosystemRange, cargo::CargoInputs}, error::Error, fetchers::{PackageData, SyncFetchAttempt, fetch_locator, patch::has_builtin_patch, try_fetch_locator_sync}, graph::WaitMap, http_npm, linker, lockfile::{Lockfile, LockfileCatalogs, LockfileEntry, LockfileIsland, LockfileMetadata, LockfilePackageExtension, LockfileProject, LockfileWorkspaceProfiles, catalogs_from_config, workspace_profiles_from_config}, metadata_cache, overrides::{OverrideAction, OverrideMatcher, OverrideRule, OverrideSet}, primitives_exts::{InnerDependencyKind, RangeExt}, project::{InstallMode, Project, WorkspaceSet}, report::{self, ReportContext, async_section, current_report, with_context_result}, resolvers::{Resolution, SyncResolutionAttempt, pypi, catalog::{catalog_name, lookup_catalog_entry_in, lookup_catalog_peer_range_in}, resolve_descriptor, resolve_locator, try_resolve_descriptor_sync}, tree_resolver::{ResolutionTree, TreeResolver}
};

#[derive(Clone)]
pub struct InstallContext<'a> {
    pub package_cache: Option<&'a CompositeCache>,
    pub project: Option<&'a Project>,
    pub system_fetch: Option<&'a crate::system_fetch::SystemFetchPolicy>,
    pub check_checksums: bool,
    pub check_resolutions: bool,
    pub prune_dev_dependencies: bool,
    pub enforced_resolutions: BTreeMap<Descriptor, Option<Locator>>,
    /// The versions each island should pick when the lockfile doesn't
    /// have one already, as those of the lockfile a project is imported
    /// from (cf `yarn import uv`, `yarn import cargo`). Only this install sees them; the
    /// lockfile it writes is what keeps them afterwards.
    pub island_enforced_versions: BTreeMap<String, Vec<Locator>>,
    pub refresh_lockfile: bool,
    pub install_time: DateTime<Utc>,
    pub mode: Option<InstallMode>,
    pub inline_builds: bool,
    /// What the normalization made of each rule; the install reports on it,
    /// and `LockfileProject` stores the rules that turned out to matter
    pub rule_usage: Arc<Mutex<RuleUsage>>,
    /// The `catalogs`, `resolutions` and `packageExtensions` settings, as
    /// consumed by the normalization
    pub catalogs: Arc<LockfileCatalogs>,
    pub dependency_overrides: Arc<OverrideSet>,
    pub package_extensions: Arc<BTreeMap<SemverDescriptor, LockfilePackageExtension>>,
    /// The `workspaceProfiles` setting, as consumed by the workspace resolver
    pub workspace_profiles: Arc<LockfileWorkspaceProfiles>,
    /// Off-thread tracker for metadata cache writes. The owner must
    /// call `drain` before returning so pending writes aren't dropped
    /// when the runtime shuts down.
    pub background_writes: Option<Arc<metadata_cache::BackgroundWrites>>,
    /// What each ecosystem resolves its packages with; islands have
    /// their own.
    pub ecosystems: EcosystemInputs,
    /// What the Python islands resolve their packages with, for the
    /// commands looking for versions ahead of the install; use
    /// `resolvers::pypi::scope_inputs` to get them.
    pub pypi_scope_inputs: Arc<tokio::sync::OnceCell<pypi::ScopeInputs>>,
    /// Same for the Cargo islands (cf `resolvers::cargo::scope_rust_versions`).
    pub cargo_island_inputs: Arc<tokio::sync::OnceCell<BTreeMap<String, CargoInputs>>>,
    /// What was read from the git repositories that the crates come from.
    pub cargo_repositories: Arc<CargoRepositories>,
    /// Which packages are lazy (cf the `lazy` module); none without it.
    pub lazy_policy: Option<Arc<crate::lazy::LazyPolicy>>,
    /// The lazy packages to download anyway.
    pub fetch_lazy: crate::lazy::FetchLazy,
    /// The workspaces whose dependencies this resolution leaves to the tree
    /// they belong to: the Node.js linkers install the dependencies of a
    /// workspace next to it, from its own tree, so whoever depends on it
    /// gets the workspace alone. Those are the workspaces of the islands
    /// when resolving the project, and the workspaces outside of the island
    /// when resolving an island linked with Node.js (cf `island_context`).
    pub leaf_workspaces: BTreeSet<Ident>,
}

/// What one field of a `packageExtensions` rule did to the packages the
/// rule matched. A rule that matched nothing at all has no entry, which is
/// the third state the diagnostics care about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuleEffect {
    /// The package already had that field; the rule changed nothing
    Redundant,
    /// The rule actually added something
    Used,
}

/// Tracks the rules that got applied while normalizing dependencies, so
/// that the lockfile only has to remember the ones that matter, and so
/// that we can warn about the extensions that never matched or whose
/// fields were already present upstream.
#[derive(Debug, Default)]
pub struct RuleUsage {
    pub catalog_entries: BTreeMap<String, BTreeSet<Ident>>,
    pub dependency_overrides: BTreeSet<OverrideMatcher>,
    pub package_extensions: BTreeMap<SemverDescriptor, BTreeMap<ExtensionFieldKey, RuleEffect>>,
}

impl RuleUsage {
    /// A rule matching several packages can be redundant on one and useful
    /// on another; what matters is whether it ever did anything.
    fn record_extension(&mut self, descriptor: &SemverDescriptor, key: ExtensionFieldKey, effect: RuleEffect) {
        let entry = self.package_extensions
            .entry(descriptor.clone())
            .or_default()
            .entry(key)
            .or_insert(effect);

        *entry = (*entry).max(effect);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExtensionFieldKey {
    Dependency(Ident),
    PeerDependency(Ident),
    PeerDependencyMetaOptional(Ident),
}

impl ExtensionFieldKey {
    pub fn render(&self) -> String {
        match self {
            ExtensionFieldKey::Dependency(ident)
                => format!("{} ➤ {}", DataType::Code.colorize("dependencies"), ident.to_print_string()),
            ExtensionFieldKey::PeerDependency(ident)
                => format!("{} ➤ {}", DataType::Code.colorize("peerDependencies"), ident.to_print_string()),
            ExtensionFieldKey::PeerDependencyMetaOptional(ident)
                => format!(
                    "{} ➤ {} ➤ {}",
                    DataType::Code.colorize("peerDependenciesMeta"),
                    ident.to_print_string(),
                    DataType::Code.colorize("optional"),
                ),
        }
    }
}

impl<'a> Default for InstallContext<'a> {
    fn default() -> Self {
        Self {
            package_cache: None,
            project: None,
            system_fetch: None,
            check_checksums: false,
            check_resolutions: false,
            prune_dev_dependencies: false,
            enforced_resolutions: BTreeMap::new(),
            island_enforced_versions: BTreeMap::new(),
            refresh_lockfile: false,
            install_time: Utc::now(),
            mode: None,
            inline_builds: false,
            rule_usage: Arc::new(Mutex::new(RuleUsage::default())),
            catalogs: Arc::new(BTreeMap::new()),
            dependency_overrides: Arc::default(),
            package_extensions: Arc::new(BTreeMap::new()),
            workspace_profiles: Arc::new(BTreeMap::new()),
            background_writes: None,
            ecosystems: EcosystemInputs::default(),
            pypi_scope_inputs: Arc::default(),
            cargo_island_inputs: Arc::default(),
            cargo_repositories: Arc::default(),
            lazy_policy: None,
            fetch_lazy: crate::lazy::FetchLazy::None,
            leaf_workspaces: BTreeSet::new(),
        }
    }
}

impl<'a> InstallContext<'a> {
    pub fn with_package_cache(mut self, package_cache: Option<&'a CompositeCache>) -> Self {
        self.package_cache = package_cache;
        self
    }

    pub fn with_project(mut self, project: Option<&'a Project>) -> Self {
        let catalogs = project
            .map(|project| catalogs_from_config(&project.config.settings.catalogs))
            .unwrap_or_default();

        let package_extensions = project.into_iter()
            .flat_map(|project| project.config.settings.package_extensions.iter())
            .map(|(descriptor, extension)| (descriptor.clone(), LockfilePackageExtension::from_config(extension)))
            .collect();

        let dependency_overrides = project
            .map(|project| project.root_manifest().resolutions.to_rules().collect::<OverrideSet>())
            .unwrap_or_default();

        let workspace_profiles = project
            .map(|project| workspace_profiles_from_config(&project.config.settings.workspace_profiles))
            .unwrap_or_default();

        self.project = project;
        self.catalogs = Arc::new(catalogs);
        self.dependency_overrides = Arc::new(dependency_overrides);
        self.package_extensions = Arc::new(package_extensions);
        self.workspace_profiles = Arc::new(workspace_profiles);
        self
    }

    pub fn set_check_checksums(mut self, check_checksums: bool) -> Self {
        self.check_checksums = check_checksums;
        self
    }

    pub fn set_check_resolutions(mut self, check_resolutions: bool) -> Self {
        self.check_resolutions = check_resolutions;
        self
    }

    pub fn set_enforced_resolutions(mut self, enforced_resolutions: BTreeMap<Descriptor, Option<Locator>>) -> Self {
        self.enforced_resolutions = enforced_resolutions;
        self
    }

    pub fn set_island_enforced_versions(mut self, island_enforced_versions: BTreeMap<String, Vec<Locator>>) -> Self {
        self.island_enforced_versions = island_enforced_versions;
        self
    }

    pub fn set_prune_dev_dependencies(mut self, prune_dev_dependencies: bool) -> Self {
        self.prune_dev_dependencies = prune_dev_dependencies;
        self
    }

    pub fn set_refresh_lockfile(mut self, refresh_lockfile: bool) -> Self {
        self.refresh_lockfile = refresh_lockfile;
        self
    }

    pub fn set_mode(mut self, mode: Option<InstallMode>) -> Self {
        self.mode = mode;
        self
    }

    pub fn set_inline_builds(mut self, inline_builds: bool) -> Self {
        self.inline_builds = inline_builds;
        self
    }

    pub fn with_system_fetch(mut self, system_fetch: Option<&'a crate::system_fetch::SystemFetchPolicy>) -> Self {
        self.system_fetch = system_fetch;
        self
    }

    pub fn with_lazy_policy(mut self, lazy_policy: Option<Arc<crate::lazy::LazyPolicy>>) -> Self {
        self.lazy_policy = lazy_policy;
        self
    }

    pub fn set_fetch_lazy(mut self, fetch_lazy: crate::lazy::FetchLazy) -> Self {
        self.fetch_lazy = fetch_lazy;
        self
    }

    pub fn with_background_writes(mut self, background_writes: Option<Arc<metadata_cache::BackgroundWrites>>) -> Self {
        self.background_writes = background_writes;
        self
    }
}

#[derive(Clone, Debug)]
pub struct ResolutionResult {
    pub resolution: Resolution,
    pub original_resolution: Resolution,
    pub package_data: Option<PackageData>,
}

pub trait IntoResolutionResult {
    fn into_resolution_result(self, context: &InstallContext<'_>) -> Result<ResolutionResult, Error>;
}

#[derive(Clone, Debug)]
pub struct FetchResult {
    pub resolution: Option<Resolution>,
    pub package_data: PackageData,
}

impl FetchResult {
    pub fn new(package_data: PackageData) -> Self {
        Self {
            resolution: None,
            package_data,
        }
    }

    pub fn new_mock(archive_path: Path, package_directory: Path) -> Self {
        Self::new(PackageData::MissingZip {
            archive_path,
            context_directory: package_directory.clone(),
            package_directory,
        })
    }
}

impl IntoResolutionResult for FetchResult {
    fn into_resolution_result(self, context: &InstallContext<'_>) -> Result<ResolutionResult, Error> {
        let mut resolution = self.resolution
            .expect("Expected this fetch result to contain a resolution record to be convertible into a resolution result");

        let original_resolution = resolution.clone();

        let (dependencies, peer_dependencies, optional_peer_dependencies)
            = normalize_resolutions(context, &resolution)?;

        resolution.dependencies = dependencies;
        resolution.peer_dependencies = peer_dependencies;
        resolution.optional_peer_dependencies = optional_peer_dependencies;

        Ok(ResolutionResult {
            resolution,
            original_resolution,
            package_data: Some(self.package_data),
        })
    }
}

/// Shared context for the WaitMap-based resolution/fetch pipeline.
struct InstallMaps {
    resolution_map: Arc<WaitMap<Descriptor, ResolutionResult>>,
    fetch_map: Arc<WaitMap<Locator, FetchResult>>,
    resolution_tx: tokio::sync::mpsc::UnboundedSender<ResolutionEvent>,
    /// The lazy packages the install didn't download
    lazy_locators: Mutex<BTreeSet<Locator>>,
}

/// The work unlocked by resolving a descriptor. Child resolutions and the
/// package fetch can be scheduled independently.
struct ResolutionEvent {
    has_variants: bool,
    children: Vec<Descriptor>,
    locator: Locator,
    is_mock_request: bool,
    /// The descriptor that was resolved
    descriptor: Descriptor,
    /// Whether the lazy policy matches the package itself
    is_lazy: bool,
    /// Whether the resolution lists binaries, which lazy packages need to
    /// be usable before being downloaded
    has_binaries: bool,
    variants: Vec<Descriptor>,
}

/// Resolve a single descriptor. The initializer emits a [`ResolutionEvent`]
/// so its children and fetch can be scheduled independently.
async fn resolve_one<'a>(
    descriptor: Descriptor,
    ctx: &'a InstallContext<'a>,
    lockfile: &'a Lockfile,
    maps: &'a InstallMaps,
) {
    let cell
        = maps.resolution_map.entry(descriptor.clone());

    let result = cell.get_or_init(|| {
        resolve_descriptor_impl(descriptor.clone(), ctx, lockfile, maps)
    }).await;

    // Errors are collected from the WaitMap after both worklists drain.
    let _ = result;
}

/// Iteratively resolve all descriptors starting from the given roots.
/// Resolution and fetch use separate worklists so downloading and packing a
/// parent archive never delays discovery of its child dependencies.
async fn resolve_all<'a>(
    roots: impl IntoIterator<Item = Descriptor>,
    ctx: &'a InstallContext<'a>,
    lockfile: &'a Lockfile,
    maps: &'a InstallMaps,
    mut resolution_rx: tokio::sync::mpsc::UnboundedReceiver<ResolutionEvent>,
) {
    let mut resolving
        = FuturesUnordered::new();
    let mut fetching
        = FuturesUnordered::new();
    let mut scheduled
        = HashSet::new();

    // The variants of lazy packages are lazy as well
    let mut lazy_variants
        = HashSet::new();

    for descriptor in roots {
        if scheduled.insert(descriptor.clone()) {
            resolving.push(resolve_one(descriptor, ctx, lockfile, maps));
        }
    }

    enum Completed {
        Resolution,
        Fetch,
        ResolutionEvent(ResolutionEvent),
    }

    while !resolving.is_empty() || !fetching.is_empty() || !resolution_rx.is_empty() {
        let completed = tokio::select! {
            result = resolving.next(), if !resolving.is_empty() => {
                result.expect("resolution worklist cannot be empty");
                Completed::Resolution
            },
            result = fetching.next(), if !fetching.is_empty() => {
                result.expect("fetch worklist cannot be empty");
                Completed::Fetch
            },
            event = resolution_rx.recv() => {
                Completed::ResolutionEvent(event.expect("resolution sender cannot close during resolution"))
            },
        };

        if let Completed::ResolutionEvent(mut event) = completed {
            let is_lazy
                = event.is_lazy || lazy_variants.contains(&event.descriptor);

            if is_lazy && event.has_variants {
                lazy_variants.extend(event.variants.iter().cloned());
            }

            if is_lazy && !event.has_variants && !event.is_mock_request && should_skip_lazy_fetch(&event, ctx, lockfile) {
                event.is_mock_request = true;
                maps.lazy_locators.lock().unwrap().insert(event.locator.clone());
            }

            // Packages with per-platform variants (PyPI releases shipping
            // platform wheels) have no artifact of their own; the variants
            // are fetched instead, as in island resolutions
            if event.has_variants {
                let _ = maps.fetch_map.entry(event.locator.clone())
                    .set(Ok(FetchResult::new(PackageData::Abstract)));
            } else {
                fetching.push(ensure_fetched(
                    event.locator,
                    event.is_mock_request,
                    ctx,
                    maps,
                ));
            }

            for child in event.children {
                // Deduplicate at queue insertion time. Checking the OnceCell
                // isn't sufficient because queued futures may not be polled yet.
                if scheduled.insert(child.clone()) {
                    resolving.push(resolve_one(child, ctx, lockfile, maps));
                }
            }
        }
    }
}

/// Whether the install can skip downloading a lazy package. It can't
/// when the lockfile doesn't record its checksum yet (typically because the
/// package was just added to the project), when its binaries aren't known
/// (it couldn't be used at all), or when it's already in the cache (it's
/// then installed like any other package).
fn should_skip_lazy_fetch(event: &ResolutionEvent, ctx: &InstallContext<'_>, lockfile: &Lockfile) -> bool {
    if ctx.fetch_lazy == crate::lazy::FetchLazy::All {
        return false;
    }

    if !event.has_binaries {
        return false;
    }

    let has_lockfile_checksum = lockfile.entries.get(&event.locator)
        .is_some_and(|entry| entry.checksum.is_some());

    if !has_lockfile_checksum {
        return false;
    }

    let is_cached = ctx.package_cache
        .is_some_and(|cache| matches!(cache.check_cache_entry(event.locator.clone(), ".zip"), Ok(Some(_))));

    !is_cached
}

/// The actual resolution logic for a single descriptor.
/// Returns the resolution result and emits its children to the iterative
/// `resolve_all` worklist instead of recursing into them.
///
/// Returns a `BoxFuture` to support recursive calls for inner descriptors
/// (e.g. alias->inner, patch->inner) without causing infinite future sizes.
fn resolve_descriptor_impl<'a>(
    descriptor: Descriptor,
    ctx: &'a InstallContext<'a>,
    lockfile: &'a Lockfile,
    maps: &'a InstallMaps,
) -> BoxFuture<'a, Result<ResolutionResult, Arc<Error>>> {
    async move {
        let timeout
            = std::time::Duration::from_secs(600);

        // Phase 1: Check lockfile cache
        let cached
            = check_resolution_cache(ctx, lockfile, &descriptor)
                .map_err(Arc::new)?;

        if let Some(cached) = cached {
            match cached {
                CacheHit::Full(result) => {
                    if ctx.check_resolutions {
                        with_context_result(ReportContext::Descriptor(descriptor.clone()), async {
                            verify_resolution_consistency(&descriptor, &result.resolution.locator)
                        }).await.map_err(Arc::new)?;
                    }
                    enqueue_resolution(&result, &descriptor, ctx, lockfile, maps);
                    return Ok(result);
                },

                CacheHit::Pinned(locator) => {
                    if ctx.check_resolutions {
                        with_context_result(ReportContext::Descriptor(descriptor.clone()), async {
                            verify_resolution_consistency(&descriptor, &locator)
                        }).await.map_err(Arc::new)?;
                    }

                    // Inline Refresh: wait for locator prerequisites, then resolve_locator
                    let refresh_deps
                        = build_locator_fetch_deps(&locator, maps, ctx).await?;

                    crate::report::if_active_async(|report| {
                        report.counters.resolution_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }).await;

                    let result = with_context_result(ReportContext::Locator(locator.clone()), async {
                        tokio::time::timeout(
                            timeout,
                            resolve_locator(ctx.clone(), locator.clone(), refresh_deps)
                        ).await.map_err(|_| Error::TaskTimeout)?
                    }).await.map_err(Arc::new)?;

                    enqueue_resolution(&result, &descriptor, ctx, lockfile, maps);
                    return Ok(result);
                },
            }
        }

        // Phase 2: Await prerequisites and build the dependencies vector
        let mut dependencies
            = vec![];

        // Parent fetch
        if let Some(parent) = &descriptor.parent {
            let parent_fetch
                = await_fetch(parent, maps, ctx).await?;

            dependencies.push(InstallOpResult::Fetched(parent_fetch));
        }

        // Inner descriptor resolution + maybe inner fetch
        if let Some(mut inner_descriptor) = descriptor.range.inner_descriptor() {
            if inner_descriptor.range.details().require_binding {
                inner_descriptor.parent = descriptor.parent.clone();
            }

            // Resolve the inner descriptor (this is NOT a regular child dep, it's
            // a structural prerequisite like alias->inner or patch->inner).
            // Uses get_or_init directly; inner descriptor's children will be
            // discovered by the resolve_all worklist via resolve_one.
            let inner_cell
                = maps.resolution_map.entry(inner_descriptor.clone());

            inner_cell.get_or_init(|| {
                resolve_descriptor_impl(inner_descriptor.clone(), ctx, lockfile, maps)
            }).await;

            let inner_result
                = get_resolution_result(&inner_descriptor, maps).await?;
            let inner_locator
                = inner_result.resolution.locator.clone();

            let inner_dep_kind
                = descriptor.range.inner_dependency();

            match inner_dep_kind {
                Some(InnerDependencyKind::Resolution) => {
                    dependencies.push(InstallOpResult::Resolved(inner_result));
                },

                Some(InnerDependencyKind::Fetch) => {
                    let mut fetch_result
                        = await_fetch(&inner_locator, maps, ctx).await?;

                    // The shared fetch_map may contain a mock fetch (MissingZip)
                    // if the package doesn't match the current system requirements.
                    // The outer package (e.g. a patch) needs the real contents to
                    // apply the patch, so we re-fetch directly with is_mock_request
                    // =false, bypassing the shared map. The disk-level package cache
                    // still deduplicates the actual download.
                    if matches!(fetch_result.package_data, PackageData::MissingZip {..}) {
                        fetch_result = fetch_locator_impl(inner_locator, false, ctx, maps).await?;
                    }

                    dependencies.push(InstallOpResult::Resolved(inner_result));
                    dependencies.push(InstallOpResult::Fetched(fetch_result));
                },

                None => {},
            }
        }

        // Phase 3: Resolve
        if !descriptor.range.details().transient_resolution {
            crate::report::if_active_async(|report| {
                report.counters.resolution_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }).await;
        }

        let result = with_context_result(ReportContext::Descriptor(descriptor.clone()), async {
            let dependencies = match try_resolve_descriptor_sync(ctx.clone(), descriptor.clone(), dependencies) {
                Ok(SyncResolutionAttempt::Success(result)) => return Ok(result),
                Ok(SyncResolutionAttempt::Failure(dependencies)) => dependencies,
                Err(e) => return Err(e),
            };

            tokio::time::timeout(
                timeout,
                resolve_descriptor(ctx.clone(), descriptor.clone(), dependencies)
            ).await.map_err(|_| Error::TaskTimeout)?
        }).await.map_err(Arc::new)?;

        enqueue_resolution(&result, &descriptor, ctx, lockfile, maps);

        Ok(result)
    }.boxed()
}

/// Emit the child resolutions and fetch unlocked by a successful resolution.
/// The scheduler runs them independently so both pipelines can overlap.
fn enqueue_resolution(
    result: &ResolutionResult,
    descriptor: &Descriptor,
    ctx: &InstallContext<'_>,
    lockfile: &Lockfile,
    maps: &InstallMaps,
) {
    let system_fetch
        = ctx.system_fetch.unwrap();
    let locator
        = result.resolution.locator.clone();
    let has_lockfile_checksum = lockfile.entries.get(&locator)
        .is_some_and(|entry| entry.checksum.is_some());
    let mut is_mock_request
        = !system_fetch.should_fetch(&result.resolution.requirements, has_lockfile_checksum);

    // Under --check-cache, refetch + verify stale-arch zips that still
    // sit on disk; leave never-cached archs alone.
    if is_mock_request && ctx.check_checksums {
        if let Some(cache) = ctx.package_cache {
            if let Ok(Some(_)) = cache.check_cache_entry(locator.clone(), ".zip") {
                is_mock_request = false;
            }
        }
    }

    let children
        = result.resolution.dependencies
            .values()
            .chain(result.resolution.variants.iter())
            .cloned()
            .collect();

    let has_variants
        = !result.resolution.variants.is_empty();

    let is_lazy
        = ctx.lazy_policy.as_ref()
            .is_some_and(|policy| policy.is_lazy(&locator, &result.resolution.version));

    let has_binaries
        = !result.resolution.bin.is_empty();

    let variants
        = result.resolution.variants.clone();

    maps.resolution_tx
        .send(ResolutionEvent {children, locator, is_mock_request, has_variants, descriptor: descriptor.clone(), is_lazy, has_binaries, variants})
        .expect("resolution receiver cannot close during resolution");
}

/// Ensure a locator is fetched. Uses the fetch WaitMap for deduplication.
fn ensure_fetched<'a>(
    locator: Locator,
    is_mock_request: bool,
    ctx: &'a InstallContext<'a>,
    maps: &'a InstallMaps,
) -> BoxFuture<'a, ()> {
    async move {
        let cell
            = maps.fetch_map.entry(locator.clone());

        cell.get_or_init(|| async {
            fetch_locator_impl(locator, is_mock_request, ctx, maps).await
        }).await;
    }.boxed()
}

/// The actual fetch logic for a single locator.
async fn fetch_locator_impl<'a>(
    locator: Locator,
    is_mock_request: bool,
    ctx: &'a InstallContext<'a>,
    maps: &'a InstallMaps,
) -> Result<FetchResult, Arc<Error>> {
    let timeout
        = std::time::Duration::from_secs(600);

    // Build fetch dependencies (same order as old graph_dependencies for InstallOp::Fetch)
    let mut dependencies: Vec<InstallOpResult>
        = vec![];

    if let Some(parent) = &locator.parent {
        let parent_fetch
            = await_fetch(parent.as_ref(), maps, ctx).await?;

        dependencies.push(InstallOpResult::Fetched(parent_fetch));
    }

    if let Some(inner_locator) = locator.reference.inner_locator().cloned() {
        let inner_fetch
            = await_fetch(&inner_locator, maps, ctx).await?;

        dependencies.push(InstallOpResult::Fetched(inner_fetch));
    }

    with_context_result(ReportContext::Locator(locator.clone()), async {
        let dependencies = match try_fetch_locator_sync(ctx.clone(), &locator, is_mock_request, dependencies) {
            Ok(SyncFetchAttempt::Success(result)) => return Ok(result),
            Ok(SyncFetchAttempt::Failure(dependencies)) => dependencies,
            Err(e) => return Err(e),
        };

        let future = tokio::time::timeout(
            timeout,
            fetch_locator(ctx.clone(), &locator, is_mock_request, dependencies)
        ).await.map_err(|_| Error::TaskTimeout)?;

        if is_mock_request {
            if let Ok(result) = future.as_ref() {
                if let FetchResult {package_data: PackageData::Zip {..}, ..} = result {
                    crate::report::if_active_async(|report| {
                        report.warn(format!("Mock request for {} returned a zip package; this should not happen.", locator.to_print_string()));
                    }).await;
                }
            }
        }

        future
    }).await.map_err(Arc::new)
}

/// Ensure a locator is fetched and return its result by awaiting the fetch map.
/// If the fetch hasn't been initiated yet, this will initiate it (non-mock).
/// Uses BoxFuture because fetch_locator_impl can recursively call await_fetch.
fn await_fetch<'a>(locator: &Locator, maps: &'a InstallMaps, ctx: &'a InstallContext<'a>) -> BoxFuture<'a, Result<FetchResult, Arc<Error>>> {
    let cell
        = maps.fetch_map
            .entry(locator.clone());

    let locator_clone
        = locator.clone();

    async move {
        let result = cell.get_or_init(|| async {
            fetch_locator_impl(locator_clone, false, ctx, maps).await
        }).await;

        match result {
            Ok(v) => Ok(v.clone()),
            Err(e) => Err(e.clone()),
        }
    }.boxed()
}

/// Get a resolution result from the resolution map. The entry must already be initialized.
async fn get_resolution_result(descriptor: &Descriptor, maps: &InstallMaps) -> Result<ResolutionResult, Arc<Error>> {
    let cell
        = maps.resolution_map
            .entry(descriptor.clone());

    let result = cell.get_or_init(|| async {
        Err(Arc::new(Error::MissingResolution(descriptor.clone())))
    }).await;

    match result {
        Ok(v) => Ok(v.clone()),
        Err(e) => Err(e.clone()),
    }
}

/// Build the fetch dependencies vector for a locator (for resolve_locator / Refresh).
async fn build_locator_fetch_deps<'a>(locator: &Locator, maps: &'a InstallMaps, ctx: &'a InstallContext<'a>) -> Result<Vec<InstallOpResult>, Arc<Error>> {
    let mut dependencies
        = vec![];

    if let Some(parent) = &locator.parent {
        let parent_fetch
            = await_fetch(parent.as_ref(), maps, ctx).await?;

        dependencies.push(InstallOpResult::Fetched(parent_fetch));
    }

    if let Some(inner_locator) = locator.reference.inner_locator().cloned() {
        let inner_fetch
            = await_fetch(&inner_locator, maps, ctx).await?;

        dependencies.push(InstallOpResult::Fetched(inner_fetch));
    }

    Ok(dependencies)
}

enum CacheHit {
    Full(ResolutionResult),
    Pinned(Locator),
}

/// Renders a single peer warning matching berry's
/// `MISSING_PEER_DEPENDENCY` / `INCOMPATIBLE_PEER_DEPENDENCY` copy.
/// The "named" requester is the first non-satisfying request; any
/// others roll up into the trailing "and other dependencies" clause.
fn render_peer_warning(
    node: &crate::peer_requirements::PeerRequirementNode,
    warning: &crate::peer_requirements::PeerWarning,
) -> String {
    use crate::peer_requirements::{PeerWarningKind, iter_requests_with_root, render_requester_label};

    let all_requests = iter_requests_with_root(&node.requests);
    let total_requests = all_requests.len();

    let chosen_label = match (&warning.kind, node.provided_version.as_ref()) {
        (PeerWarningKind::NodeNotCompatible { .. }, Some(version)) => {
            all_requests.iter()
                .find(|(req, _)| !req.range.check(version))
                .map(|(req, root)| render_requester_label(req, root))
        },
        _ => {
            all_requests.first().map(|(req, root)| render_requester_label(req, root))
        },
    };

    let chosen_label = chosen_label.unwrap_or_else(|| node.ident.to_print_string());

    match &warning.kind {
        PeerWarningKind::NodeNotProvided => {
            let suffix = if total_requests > 1 { " and other dependencies" } else { "" };
            format!(
                "{} doesn't provide {} ({}), requested by {}{}.",
                node.subject.to_print_string(),
                node.ident.to_print_string(),
                DataType::Code.colorize(&node.hash),
                chosen_label,
                suffix,
            )
        },
        PeerWarningKind::NodeNotCompatible { range } => {
            let other_packages = if total_requests > 1 { "and other dependencies request" } else { "requests" };
            let range_desc = match range {
                Some(r) => DataType::Range.colorize(r),
                None => "but they have non-overlapping ranges!".bright_red().to_string(),
            };
            let version_str = node.provided_version.as_ref()
                .map(|v| v.to_print_string())
                .unwrap_or_else(|| DataType::Reference.colorize("0.0.0"));
            format!(
                "{} is listed by your project with version {} ({}), which doesn't satisfy what {} {} ({}).",
                node.ident.to_print_string(),
                version_str,
                DataType::Code.colorize(&node.hash),
                chosen_label,
                other_packages,
                range_desc,
            )
        },
    }
}

/// Structural check for `--check-resolutions`: confirm the lockfile's
/// locator is still in-range for the descriptor without redoing
/// resolution. We allow a lower compatible pin (lockfile lag is fine)
/// and only fail when the pin is *out of range* — the supply-chain
/// case the flag is designed to catch.
pub fn verify_resolution_consistency(descriptor: &Descriptor, locator: &Locator) -> Result<(), Error> {
    let mismatch = || Error::ResolutionMismatch(descriptor.clone(), locator.clone());

    // A package qualified with an ecosystem is where its inner range says
    if let Range::Qualified(range_params) = &descriptor.range {
        let Reference::Qualified(reference_params) = locator.reference.physical_reference() else {
            return Err(mismatch());
        };

        if reference_params.ecosystem != range_params.ecosystem {
            return Err(mismatch());
        }

        let inner_descriptor
            = Descriptor::new_bound(descriptor.ident.clone(), (*range_params.inner).clone(), descriptor.parent.clone());
        let inner_locator
            = Locator::new_bound(locator.ident.clone(), (*reference_params.inner).clone(), locator.parent.clone());

        return verify_resolution_consistency(&inner_descriptor, &inner_locator)
            .map_err(|_| mismatch());
    }

    match &descriptor.range {
        Range::RegistrySemver(range_params) => {
            let physical_reference = locator.reference.physical_reference();

            let (resolved_ident, resolved_version) = match physical_reference {
                Reference::Registry(ref_params) => (&ref_params.ident, &ref_params.version),
                // Shorthand drops the `ident@` prefix — read it off the locator.
                Reference::Shorthand(ref_params) => (&locator.ident, &ref_params.version),
                _ => return Err(mismatch()),
            };

            let expected_ident = range_params.ident.as_ref().unwrap_or(&descriptor.ident);
            if expected_ident != resolved_ident {
                return Err(mismatch());
            }

            // The npm resolver lets a `*` range fall back on prereleases when
            // the package doesn't have any stable version, so we must accept
            // them here as well (otherwise the very resolutions we produce
            // would be reported as inconsistent).
            let in_range = range_params.range.check(resolved_version)
                || (range_params.range.is_wildcard() && range_params.range.check_ignore_rc(resolved_version));

            if !in_range {
                return Err(mismatch());
            }
        },

        Range::Cargo(range_params) => {
            let (resolved_ident, resolved_version) = match &locator.reference {
                Reference::CargoRegistry(ref_params) => (&ref_params.ident, &ref_params.version),
                Reference::CargoShorthand(ref_params) => (&locator.ident, &ref_params.version),
                _ => return Err(mismatch()),
            };

            let expected_ident
                = range_params.ident.as_ref().unwrap_or(&descriptor.ident);

            if expected_ident != resolved_ident || !resolved_version.satisfies(&range_params.requirement) {
                return Err(mismatch());
            }
        },

        Range::CargoGit(range_params) => {
            let Reference::CargoGit(ref_params) = &locator.reference else {
                return Err(mismatch());
            };

            let expected_ident
                = range_params.ident.as_ref().unwrap_or(&descriptor.ident);

            let is_accepted = range_params.requirement.as_ref()
                .is_none_or(|requirement| ref_params.version.satisfies(requirement));

            if *expected_ident != locator.ident || ref_params.source != range_params.source || !is_accepted {
                return Err(mismatch());
            }

            // The other selectors need the repository to be checked
            if let CargoGitSelector::Rev(rev) = range_params.source.selector() {
                if is_full_commit(rev) && !ref_params.commit.eq_ignore_ascii_case(rev) {
                    return Err(mismatch());
                }
            }
        },

        Range::Git(range_params) => {
            let physical_reference = locator.reference.physical_reference();
            let Reference::Git(ref_params) = physical_reference else {
                return Err(mismatch());
            };

            if ref_params.git.repo != range_params.git.repo {
                return Err(mismatch());
            }

            // We can only cheaply verify exact-commit pins; other
            // treeishes (tags, semver, HEAD) fall through to the
            // normal fetch path, which fails if the tree is wrong.
            if let zpm_git::GitTreeish::Commit(expected_commit) = &range_params.git.treeish {
                if ref_params.git.commit != *expected_commit {
                    return Err(mismatch());
                }
            }
        },

        _ => {},
    }

    Ok(())
}

/// Check if a descriptor can be resolved from the lockfile cache.
fn check_resolution_cache(ctx: &InstallContext<'_>, lockfile: &Lockfile, descriptor: &Descriptor) -> Result<Option<CacheHit>, Error> {
    let range_details
        = descriptor.range.details();

    if range_details.transient_resolution {
        return Ok(None);
    }

    // --check-resolutions still uses the cached locator; the
    // descriptor→locator binding is verified in resolve_descriptor_impl
    // before we accept the hit.

    // enforced_resolutions semantics:
    // - None (not in map): use lockfile resolution if available
    // - Some(None): skip lockfile, force re-resolution
    // - Some(Some(locator)): force resolution to specific locator
    let enforced_resolution
        = ctx.enforced_resolutions.get(descriptor);

    // If Some(None), skip lockfile lookup entirely and force re-resolution
    if enforced_resolution == Some(&None) {
        return Ok(None);
    }

    // Get the enforced locator if any
    let enforced_locator
        = enforced_resolution.and_then(|opt| opt.as_ref());

    if let Some(locator) = lockfile.resolutions.get(descriptor) {
        if enforced_locator.map_or(true, |enforced| locator == enforced) {
            if lockfile.metadata.version != LockfileMetadata::new().version || ctx.refresh_lockfile {
                return Ok(Some(CacheHit::Pinned(locator.clone())));
            }

            let entry
                = lockfile.entries.get(locator)
                    .unwrap_or_else(|| panic!("Expected a matching resolution to be found in the lockfile for any resolved locator; not found for {}.", locator.to_print_string()));

            return Ok(Some(CacheHit::Full(entry.resolution.clone().into_resolution_result(ctx)?)));
        }
    }

    if let Some(locator) = enforced_locator {
        return Ok(Some(CacheHit::Pinned(locator.clone())));
    }

    if enforced_resolution.is_none() {
        if let Some(locator) = preferred_resolution(ctx, lockfile, descriptor) {
            return Ok(Some(CacheHit::Pinned(locator)));
        }
    }

    Ok(None)
}

/// Lockfiles imported from other package managers don't always record the
/// ranges each version was locked for; the npm descriptors they don't pin
/// resolve to the highest version they list that satisfies them, if any.
fn preferred_resolution(ctx: &InstallContext<'_>, lockfile: &Lockfile, descriptor: &Descriptor) -> Option<Locator> {
    // Aliases are resolved through their inner descriptor
    let Range::RegistrySemver(params) = &descriptor.range else {
        return None;
    };

    if params.ident.is_some() {
        return None;
    }

    let versions
        = lockfile.preferred_versions.get(&descriptor.ident)?;

    // Workspaces are resolved from the project, whatever the range
    if ctx.project.is_some_and(|project| project.try_package_workspace_by_ident(&descriptor.ident).is_some()) {
        return None;
    }

    let version = versions.iter().rev()
        .find(|version| params.range.check(version))?;

    Some(Locator::new(descriptor.ident.clone(), ShorthandReference {version: version.clone()}.into()))
}

// Legacy types kept for compatibility with resolver/fetcher function signatures.
// These will be removed once the resolver/fetcher modules are refactored.
#[derive(Clone, Debug)]
pub enum InstallOpResult {
    Resolved(ResolutionResult),
    Fetched(FetchResult),
}

impl InstallOpResult {
    pub fn as_fetched(&self) -> &FetchResult {
        match self {
            InstallOpResult::Fetched(fetch) => fetch,
            _ => panic!("Expected a fetched result; got {:?}", self),
        }
    }

    pub fn as_resolved_locator(&self) -> &Locator {
        match self {
            InstallOpResult::Resolved(params) => &params.resolution.locator,
            _ => panic!("Expected a resolved locator; got {:?}", self),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(serialize_bounds(__S: rkyv::ser::Writer + rkyv::ser::Allocator + rkyv::ser::Sharing, <__S as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source))]
#[rkyv(deserialize_bounds(__D: rkyv::de::Pooling, <__D as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source))]
#[rkyv(bytecheck(bounds(__C: rkyv::validation::ArchiveContext + rkyv::validation::SharedContext, <__C as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
pub struct InstallState {
    pub last_installed_at: u128,
    pub installed_workspaces: Option<BTreeSet<Ident>>,

    /// Whether the installed workspaces were installed without their
    /// devDependencies (`yarn workspaces focus --production`); their
    /// coverage then only includes production dependencies.
    pub production: bool,

    pub install_config_hash: Option<Hash64>,

    /// The `ContentFlags::VERSION` the content flags were computed with;
    /// flags from another version are recomputed rather than reused.
    pub content_flags_version: u32,
    pub content_flags: BTreeMap<Locator, ContentFlags>,

    /// The dependency tree of the workspaces that aren't part of an island
    pub resolution_tree: ResolutionTree,

    /// The dependency tree of each island, whose roots are the workspaces
    /// of the island. The trees are kept apart: a package can be in several
    /// of them, and have other dependencies in each (cf `resolution_trees`).
    pub island_resolution_trees: BTreeMap<String, ResolutionTree>,

    /// The islands linked as Python environments. An environment holds a
    /// single set of packages, so such an island installs everything its
    /// workspaces reach, including what the workspaces of other trees
    /// depend on (cf `is_foreign_workspace`).
    pub venv_islands: BTreeSet<String>,

    /// The islands installing crates, which only depend on other crates.
    pub cargo_islands: BTreeSet<String>,

    /// Files outside the workspaces that the install read, relative to the
    /// project root, with the time they were last modified then: the
    /// manifests of the crates reached through `path =`. The install is
    /// outdated once one of them changes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub watched_manifests: BTreeMap<Path, u128>,


    pub descriptor_to_locator: BTreeMap<Descriptor, Locator>,
    pub normalized_resolutions: BTreeMap<Locator, Resolution>,
    pub packages_by_location: BTreeMap<Path, Locator>,
    pub locations_by_package: BTreeMap<Locator, Path>,
    pub optional_packages: BTreeSet<Locator>,
    pub disabled_locators: BTreeSet<Locator>,
    pub conditional_locators: BTreeSet<Locator>,
    /// The lazy packages the install didn't download (cf the `lazy` module)
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub lazy_locators: BTreeSet<Locator>,
    pub island_descriptor_to_locator: BTreeMap<String, BTreeMap<Descriptor, Locator>>,
    pub island_normalized_resolutions: BTreeMap<String, BTreeMap<Locator, Resolution>>,

    /// Per-locator zip checksums for `--check-cache`. The lockfile
    /// strips them from conditional locators (to stay arch-stable), so
    /// we shadow them here where cross-arch determinism doesn't matter.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cache_checksums: BTreeMap<Locator, Hash64>,

    /// The `nmMode` of the last install, lower-case kebab. The nm
    /// linker checks for a transition and breaks existing hardlinks
    /// when switching back to classic. Optional so pre-tracking
    /// install states deserialize.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nm_mode: Option<String>,

    /// Modification time of the lockfile as of when this install state
    /// was written; `None` when the project had no lockfile (focused
    /// installs don't create it). The manifest mtime guard can't see
    /// out-of-band lockfile edits (a `git pull` touching only
    /// `yarn.lock`), so `Project::check_install` compares against this
    /// instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lockfile_changed_at: Option<u128>,

    /// Whether the install went through everything a full install does
    /// after linking: the builds, and the constraints when they're
    /// enabled. It's only set once those steps actually ran and passed,
    /// so it stays off when they were skipped (`--mode=skip-build`, lazy
    /// installs don't check constraints), interrupted, or when they
    /// failed. The packages are in place either way.
    #[serde(default)]
    pub complete: bool,
}

/// When a file was last modified, if it exists.
pub fn modified_at(path: &Path) -> Option<u128> {
    path.fs_metadata().ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
}

impl Default for InstallState {
    fn default() -> Self {
        Self {
            last_installed_at: 0,
            installed_workspaces: Some(BTreeSet::new()),
            production: false,
            install_config_hash: None,
            content_flags_version: ContentFlags::VERSION,
            content_flags: BTreeMap::new(),
            resolution_tree: ResolutionTree::default(),
            island_resolution_trees: BTreeMap::new(),
            venv_islands: BTreeSet::new(),
            cargo_islands: BTreeSet::new(),
            watched_manifests: BTreeMap::new(),
            descriptor_to_locator: BTreeMap::new(),
            normalized_resolutions: BTreeMap::new(),
            packages_by_location: BTreeMap::new(),
            locations_by_package: BTreeMap::new(),
            optional_packages: BTreeSet::new(),
            disabled_locators: BTreeSet::new(),
            conditional_locators: BTreeSet::new(),
            lazy_locators: BTreeSet::new(),
            island_descriptor_to_locator: BTreeMap::new(),
            island_normalized_resolutions: BTreeMap::new(),
            cache_checksums: BTreeMap::new(),
            nm_mode: None,
            lockfile_changed_at: None,
            complete: false,
        }
    }
}

static EMPTY_RESOLUTION_TREE: ResolutionTree
    = ResolutionTree::new();

impl InstallState {
    /// The dependency trees of the project: the one of the workspaces that
    /// aren't part of an island, then the one of each island.
    ///
    /// Each island resolves its dependencies on its own, so the same package
    /// can be in several trees with other dependencies in each (and the same
    /// range can resolve to another version). A package must thus be read
    /// from the tree of whoever depends on it.
    pub fn resolution_trees(&self) -> impl Iterator<Item = &ResolutionTree> {
        std::iter::once(&self.resolution_tree)
            .chain(self.island_resolution_trees.values())
    }

    /// The dependency tree of an island; it's empty for the islands the
    /// install didn't resolve anything for.
    pub fn island_resolution_tree(&self, island_id: &str) -> &ResolutionTree {
        self.island_resolution_trees.get(island_id)
            .unwrap_or(&EMPTY_RESOLUTION_TREE)
    }

    /// The tree a workspace gets its dependencies from: the one of its
    /// island if it's part of one, the one of the project otherwise.
    ///
    /// A workspace may also be in other trees (the workspaces of another
    /// island can depend on it), but only this one has everything it
    /// depends on.
    pub fn workspace_resolution_tree(&self, workspace: &Ident) -> &ResolutionTree {
        self.resolution_trees()
            .nth(self.workspace_resolution_tree_index(workspace))
            .unwrap()
    }

    /// Same as `workspace_resolution_tree`, but returns the index the tree
    /// has in `resolution_trees`.
    pub fn workspace_resolution_tree_index(&self, workspace: &Ident) -> usize {
        self.island_resolution_trees.iter()
            .position(|(_, tree)| tree.roots.iter().any(|root| &root.ident == workspace))
            .map_or(0, |island_idx| island_idx + 1)
    }

    /// The index in `resolution_trees` of the tree a workspace gets its
    /// dependencies from, given one of its locators (which may be virtual,
    /// or name the workspace through an alias); `None` for the packages
    /// that aren't workspaces.
    pub fn locator_resolution_tree_index(&self, locator: &Locator) -> Option<usize> {
        match locator.reference.physical_reference() {
            Reference::WorkspaceIdent(params) => Some(self.workspace_resolution_tree_index(&params.ident)),
            _ => None,
        }
    }

    /// The island a tree (an index in `resolution_trees`) belongs to;
    /// `None` for the tree of the workspaces outside of the islands.
    pub fn resolution_tree_island_id(&self, tree_idx: usize) -> Option<&str> {
        tree_idx.checked_sub(1)
            .and_then(|island_idx| self.island_resolution_trees.keys().nth(island_idx))
            .map(|island_id| island_id.as_str())
    }

    /// Whether a tree (an index in `resolution_trees`) has everything its
    /// workspaces reach, ie. is the one of an island linked as Python
    /// environments (cf `venv_islands`) or made of crates, which only
    /// depend on other crates.
    fn is_self_contained_tree(&self, tree_idx: usize) -> bool {
        self.resolution_tree_island_id(tree_idx)
            .is_some_and(|island_id| self.venv_islands.contains(island_id) || self.cargo_islands.contains(island_id))
    }

    /// Whether a package found in the given tree (an index in
    /// `resolution_trees`) is a workspace that this tree leaves to another
    /// one.
    ///
    /// The Node.js linkers install the dependencies of a workspace next to
    /// it, from the tree the workspace gets its dependencies from: what
    /// another tree resolved for the workspace and under it isn't what
    /// the workspace runs with. The Python environments are the exception:
    /// each of them holds everything its workspace reaches, whichever tree
    /// the workspaces it depends on belong to. So do the trees of the crates.
    pub fn is_foreign_workspace(&self, tree_idx: usize, locator: &Locator) -> bool {
        !self.is_self_contained_tree(tree_idx) && self.locator_resolution_tree_index(locator)
            .is_some_and(|workspace_tree_idx| workspace_tree_idx != tree_idx)
    }

    /// The package to read when following a dependency of the given tree
    /// (an index in `resolution_trees`): the package itself in that tree,
    /// unless it's a workspace the tree leaves to another one (cf
    /// `is_foreign_workspace`), which is then read from its own tree.
    /// Whatever the dependency called it (a virtual instance, an alias), a
    /// workspace is in its own tree under the locator of
    /// `Workspace::locator`.
    pub fn followed_instance(&self, tree_idx: usize, locator: &Locator) -> (usize, Locator) {
        if self.is_foreign_workspace(tree_idx, locator) {
            if let Reference::WorkspaceIdent(params) = locator.reference.physical_reference() {
                let workspace_locator
                    = Locator::new(params.ident.clone(), WorkspaceIdentReference {ident: params.ident.clone()}.into());

                return (self.workspace_resolution_tree_index(&params.ident), workspace_locator);
            }
        }

        (tree_idx, locator.clone())
    }

    /// The packages of a tree (an index in `resolution_trees`) that its own
    /// workspaces reach, stopping at the workspaces the tree leaves to
    /// another one (cf `is_foreign_workspace`): those are part of the
    /// result, but not what the tree resolved under them.
    pub fn reachable_locators(&self, tree_idx: usize) -> BTreeSet<&Locator> {
        let mut reachable
            = BTreeSet::new();

        let Some(tree) = self.resolution_trees().nth(tree_idx) else {
            return reachable;
        };

        let workspaces = tree.locator_resolutions.keys()
            .filter(|locator| locator.reference.is_workspace_reference());

        let roots = tree.roots.iter()
            .filter_map(|descriptor| tree.descriptor_to_locator.get(descriptor));

        let mut queue = workspaces.chain(roots)
            .filter(|locator| !self.is_foreign_workspace(tree_idx, locator))
            .collect::<Vec<_>>();

        while let Some(locator) = queue.pop() {
            if !reachable.insert(locator) || self.is_foreign_workspace(tree_idx, locator) {
                continue;
            }

            if let Some(resolution) = tree.locator_resolutions.get(locator) {
                queue.extend(resolution.dependencies.values()
                    .filter_map(|descriptor| tree.descriptor_to_locator.get(descriptor)));
            }
        }

        reachable
    }

    /// The packages each tree is responsible for, with the tree they are
    /// in and its index in `resolution_trees`: what `reachable_locators`
    /// returns, minus the workspaces left to another tree. A package can
    /// be listed by several trees, with other dependencies in each.
    pub fn owned_resolutions(&self) -> Vec<(usize, &ResolutionTree, &Resolution)> {
        let mut owned
            = vec![];

        for (tree_idx, tree) in self.resolution_trees().enumerate() {
            for locator in self.reachable_locators(tree_idx) {
                if self.is_foreign_workspace(tree_idx, locator) {
                    continue;
                }

                if let Some(resolution) = tree.locator_resolutions.get(locator) {
                    owned.push((tree_idx, tree, resolution));
                }
            }
        }

        owned
    }
}

#[derive(Clone, Default)]
pub struct Install {
    pub lockfile: Lockfile,
    pub lockfile_changed: bool,
    pub package_data: BTreeMap<Locator, PackageData>,
    pub install_state: InstallState,
    pub roots: BTreeSet<Descriptor>,
    pub installed_workspaces: Option<BTreeSet<Ident>>,
    pub production: bool,
    pub resolved_islands: Vec<crate::island::ResolvedIsland>,
    /// The Python version of the `.python-version` file, which islands
    /// without their own `pythonVersion` use instead of the global setting.
    pub engine_python_version: Option<String>,
    pub skip_build: bool,
    pub skip_link_step: bool,
    pub skip_lockfile_update: bool,
    pub constraints_check: bool,
    pub inline_builds: bool,
    pub force: bool,
    pub refused_manifest_changes: Option<String>,
    pub rule_usage: Arc<Mutex<RuleUsage>>,
}

#[derive(Debug)]
pub struct InstallResult {
    pub package_data: BTreeMap<Locator, PackageData>,
}

impl Install {
    /// Emits peer warnings plus the closing CTA pointing at
    /// `yarn explain peer-requirements`. Mirrors berry's
    /// `emitPeerDependencyWarnings`.
    fn report_peer_diagnostics(&self, project: &Project) {
        report::if_active(|report| {
            let data
                = crate::peer_requirements::compute(project, &self.install_state);

            if data.warnings.is_empty() {
                return;
            }

            let mut project_lines: Vec<String> = Vec::new();
            let mut has_transitive = false;

            for warning in &data.warnings {
                let Some(node) = data.nodes.get(&warning.hash) else {
                    continue;
                };

                // Project-level (workspace subject) warnings list inline;
                // transitive ones roll up under one CTA so a deep dep with
                // mismatched peers can't drown the install output.
                if !node.is_root {
                    has_transitive = true;
                    continue;
                }

                project_lines.push(render_peer_warning(node, warning));
            }

            project_lines.sort();

            if !project_lines.is_empty() {
                report.push_section("Validating peer dependencies".to_string());

                let mut has_visible_project_warning = false;

                for line in project_lines.iter() {
                    has_visible_project_warning |= report.warn(line.clone());
                }

                if has_visible_project_warning {
                    report.warn(format!(
                        "Some peer dependencies are incorrectly met by your project; \
                        run {} for details, where {} is the six-letter p-prefixed code.",
                        DataType::Code.colorize("yarn explain peer-requirements <hash>"),
                        DataType::Code.colorize("<hash>"),
                    ));

                    if has_transitive {
                        report.warn(format!(
                            "Some peer dependencies are incorrectly met by dependencies; \
                            run {} for details.",
                            DataType::Code.colorize("yarn explain peer-requirements"),
                        ));
                    }
                }

                report.pop_section();
            }
        });
    }

    async fn report_package_extension_diagnostics(&self, project: &Project) {
        let report_guard
            = current_report().await;

        let Some(report) = report_guard.as_ref() else {
            return;
        };

        let usage
            = self.rule_usage.lock().unwrap();

        let mut warnings
            = vec![];

        for (descriptor, extension) in project.config.settings.package_extensions.iter() {
            let effects
                = usage.package_extensions.get(descriptor);
            let parent
                = descriptor.ident.to_print_string();

            let entries = extension.dependencies.keys()
                .map(|ident| ExtensionFieldKey::Dependency(ident.clone()))
                .chain(extension.peer_dependencies.keys()
                    .map(|ident| ExtensionFieldKey::PeerDependency(ident.clone())))
                .chain(extension.peer_dependencies_meta.iter()
                    .filter(|(_, m)| m.optional.value == Some(true))
                    .map(|(ident, _)| ExtensionFieldKey::PeerDependencyMetaOptional(ident.clone())));

            for key in entries {
                let Some(effects) = effects else {
                    warnings.push(format!(
                        "{} ➤ {}: No matching package in the dependency tree; you may not need this rule anymore.",
                        parent,
                        key.render(),
                    ));

                    continue;
                };

                if effects.get(&key) == Some(&RuleEffect::Redundant) {
                    warnings.push(format!(
                        "{} ➤ {}: This rule seems redundant when applied on the original package; the extension may have been applied upstream.",
                        parent,
                        key.render(),
                    ));
                }
            }
        }

        if !warnings.is_empty() {
            report.push_section("Package extension diagnostics".to_string());

            for warning in warnings {
                report.warn(warning);
            }

            report.pop_section();
        }
    }

    pub async fn link_and_build(mut self, project: &mut Project) -> Result<InstallResult, Error> {
        self.report_package_extension_diagnostics(project).await;

        // The steps that follow the link step; the install is only recorded
        // as complete once they all went through.
        let mut builds_done
            = false;
        let mut constraints_done
            = !project.config.settings.enable_constraints_checks.value;

        if !self.skip_lockfile_update {
            let resolutions
                = self.lockfile.entries.values()
                    .map(|entry| &entry.resolution);

            self.lockfile.project
                = LockfileProject::from_project(project, resolutions)?;

            // Every install the tests run doubles as a check that nothing
            // but the lockfile and the manifests shapes the dependency tree
            if std::env::var_os("YARN_IS_TEST_ENV").is_some() {
                crate::lockfile_tree::check_reconstructible(project, &self.lockfile, &self.install_state, self.production)?;
            }
        }

        // The lockfile won't change anymore, so this is where we find out
        // whether the install is allowed to write it: an install that isn't
        // (see `--immutable`) must fail before it changes the project
        let lockfile_update = if self.skip_lockfile_update {
            None
        } else {
            Some(project.prepare_lockfile(&self.lockfile)?)
        };

        // Same for the manifests, which the lockfile error takes precedence
        // over: fixing the lockfile sorts them too
        if let Some(refused_manifest_changes) = self.refused_manifest_changes.take() {
            return Err(Error::ImmutablePackageManifest(refused_manifest_changes));
        }

        let project_file_updates
            = linker::prepare_project_files(project, &self)?;

        if let Some(update) = project_file_updates.first() {
            if project.config.settings.enable_immutable_installs.value {
                return Err(update.immutable_error());
            }
        }

        if self.skip_link_step {
            if let Some(lockfile_update) = lockfile_update {
                project.write_lockfile(lockfile_update)?;
            }

            // They're committed along with the lockfile; what the tools need
            // besides them is only there once the project gets linked
            for update in &project_file_updates {
                update.write(project)?;
            }
        } else {
            self.install_state.nm_mode
                = Some(match project.config.settings.nm_mode.value {
                    zpm_config::NmMode::Classic => "classic".to_string(),
                    zpm_config::NmMode::HardlinksLocal => "hardlinks-local".to_string(),
                    zpm_config::NmMode::HardlinksGlobal => "hardlinks-global".to_string(),
                });

            let link_future
                = linker::link_project(project, &self);

            let link_result
                = async_section("Linking the project", link_future).await?;

            linker::finish_project_files(project, &self, &project_file_updates).await?;

            self.install_state.last_installed_at
                = project.last_modified_at.as_nanos();

            for (location, locator) in &link_result.packages_by_location {
                self.install_state.locations_by_package.insert(locator.clone(), location.clone());
            }

            self.install_state.packages_by_location
                = link_result.packages_by_location;

            self.install_state.installed_workspaces
                = self.installed_workspaces.clone();

            self.install_state.production
                = self.production;

            self.install_state.install_config_hash
                = Some(project.install_config_hash());

            // The lockfile must hit the disk before we record its mtime
            // in the install state, so the state is only persisted once
            // everything it vouches for actually exists.
            if let Some(lockfile_update) = lockfile_update {
                project.write_lockfile(lockfile_update)?;
            }

            self.install_state.lockfile_changed_at
                = project.lockfile_changed_at()?;

            let has_pending_builds
                = !link_result.build_requests.entries.is_empty();

            builds_done
                = !has_pending_builds;

            // Saying that the install is complete before its last steps
            // went through would let an interrupted (or `--mode=skip-build`)
            // install pass for one that has nothing left to do.
            self.install_state.complete
                = builds_done && constraints_done;

            project.attach_install_state(self.install_state)?;

            if !self.skip_build && has_pending_builds {
                let build_future
                    = build::BuildManager::new(link_result.build_requests).run(project);

                let build_result
                    = async_section("Building packages", build_future).await;

                match build_result {
                    Err(e) => return Err(e),
                    Ok(build) if !build.build_errors.is_empty() => return Err(Error::SilentError),
                    Ok(_) => {},
                }

                builds_done = true;
            } else if !self.skip_build {
                // The packages this install doesn't build anymore (say, the
                // dev dependencies of a production install) must be built
                // again once they come back, since their folders and the
                // files their builds wrote may be gone by then
                build::BuildState::prune(project, &link_result.build_requests).await?;
            }
        }

        if self.constraints_check {
            async_section("Checking constraints", async {
                let output
                    = check_constraints(project, false).await?;

                if !output.is_empty() {
                    return Err(Error::AutoConstraintsError);
                }

                Ok(())
            }).await?;

            constraints_done = true;
        }

        // Without a link step the state is still the one of the previous
        // install, which this one has nothing to say about.
        if !self.skip_link_step && builds_done && constraints_done {
            if let Some(mut install_state) = project.install_state.take_if(|install_state| !install_state.complete) {
                install_state.complete = true;
                project.attach_install_state(install_state)?;
            }
        }

        project.ignore_path()
            .with_join_str(".gitignore")
            .fs_change("*", false)
            .ok_missing()?;

        Ok(InstallResult {
            package_data: self.package_data,
        })
    }
}

pub struct InstallManager<'a> {
    initial_lockfile: Lockfile,
    context: InstallContext<'a>,
    previous_state: Option<&'a InstallState>,
    result: Install,
}

impl Default for InstallManager<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> InstallManager<'a> {
    pub fn new() -> Self {
        InstallManager {
            initial_lockfile: Lockfile::new(),
            context: InstallContext::default(),
            previous_state: None,
            result: Install::default(),
        }
    }

    pub fn with_context(mut self, context: InstallContext<'a>) -> Self {
        self.result.production = context.prune_dev_dependencies;
        self.context = context;
        self
    }

    pub fn with_previous_state(mut self, previous_state: Option<&'a InstallState>) -> Self {
        self.previous_state = previous_state;
        self
    }

    pub fn with_lockfile(mut self, lockfile: Lockfile) -> Self {
        self.initial_lockfile = lockfile;
        self
    }

    pub fn with_roots(mut self, roots: BTreeSet<Descriptor>) -> Self {
        self.result.roots = roots;
        self
    }

    pub fn with_installed_workspaces(mut self, installed_workspaces: Option<BTreeSet<Ident>>) -> Self {
        self.result.installed_workspaces = installed_workspaces;
        self
    }

    pub fn with_constraints_check(mut self, constraints_check: bool) -> Self {
        self.result.constraints_check = constraints_check;
        self
    }

    pub fn with_refused_manifest_changes(mut self, refused_manifest_changes: Option<String>) -> Self {
        self.result.refused_manifest_changes = refused_manifest_changes;
        self
    }

    pub fn with_skip_link_step(mut self, skip_link_step: bool) -> Self {
        self.result.skip_link_step = skip_link_step;
        self
    }

    pub fn with_skip_lockfile_update(mut self, skip_lockfile_update: bool) -> Self {
        self.result.skip_lockfile_update = skip_lockfile_update;
        self
    }

    pub fn with_force(mut self, force: bool) -> Self {
        self.result.force = force;
        self
    }

    pub async fn resolve_and_fetch(mut self) -> Result<Install, Error> {
        let (resolution_tx, resolution_rx)
            = tokio::sync::mpsc::unbounded_channel();

        let maps = InstallMaps {
            resolution_map: Arc::new(WaitMap::new()),
            fetch_map: Arc::new(WaitMap::new()),
            resolution_tx,
            lazy_locators: Mutex::new(BTreeSet::new()),
        };

        let lockfile
            = self.initial_lockfile.clone();

        if let Some(project) = self.context.project {
            http_npm::ensure_metadata_cache_dir(&project.config.settings.global_folder.value);

            for (workspace, manifest) in project.workspaces.iter().filter_map(|workspace| Some((workspace, workspace.package_json()?))) {
                for legacy_key in &manifest.resolutions.legacy_glob_keys {
                    crate::report::if_active_async(|report| {
                        report.warn(format!("Legacy glob syntax found in resolutions ({legacy_key}); the leading **/ prefix is no longer needed."));
                    }).await;
                }

                let has_string_bin = matches!(manifest.remote.bin, Some(crate::manifest::bin::BinField::String(_)));
                if has_string_bin && manifest.name.is_none() {
                    crate::report::if_active_async(|report| {
                        report.warn(format!(
                            "{}: String bin field, but no attached package name",
                            workspace.pretty_name(),
                        ));
                    }).await;
                }

                for nohoist_pattern in &manifest.workspaces.nohoist {
                    crate::report::if_active_async(|report| {
                        report.warn(format!(
                            "{}: 'nohoist' is deprecated, please use 'installConfig.hoistingLimits' instead (pattern: {})",
                            workspace.pretty_name(),
                            nohoist_pattern,
                        ));
                    }).await;
                }
            }
        }

        if let Some(project) = self.context.project {
            for ignored in &project.ignored_version_files {
                crate::report::if_active_async(|report| {
                    report.warn(format!(
                        "{}: {} isn't a version Yarn can install; the file is ignored",
                        ignored.path.to_file_string(),
                        DataType::Code.colorize(&ignored.content),
                    ));
                }).await;
            }
        }

        // The Python engine of the project replaces the global pythonVersion
        // setting, for islands and PyPI packages alike
        if self.context.ecosystems.pypi.python_version.is_none() {
            self.result.engine_python_version
                = crate::builtins::python::resolve_engine_python_version(&self.context, &lockfile).await?;

            self.context.ecosystems.pypi.python_version
                = self.result.engine_python_version.clone();
        }

        // --- Island resolution ---
        // Resolve islands from project config and partition roots between
        // island resolution (pubgrub) and greedy resolution.
        let project = self.context.project;

        if let Some(project) = project {
            crate::island::check_island_workspaces(project)?;
        }

        let mut resolved_islands = match project {
            Some(project) if !project.config.settings.unstable_islands.is_empty()
                => Some(crate::island::resolve_islands(project, &project.config.settings.unstable_islands)?),
            _ => None,
        };

        if let Some(islands) = resolved_islands.as_mut() {
            crate::island::resolve_island_engines(&self.context, &lockfile, islands).await?;
        }

        // The workspaces of the islands are fully handled by pubgrub — they
        // don't go through greedy resolution or the PnP linker. Remove them
        // from roots (the crates are always in an island).
        let island_workspace_idents: BTreeSet<Ident> = resolved_islands.as_ref()
            .map(|islands| islands.iter()
                .flat_map(|island| island.workspace_idents.iter().cloned())
                .collect())
            .unwrap_or_default();

        self.result.roots.retain(|d| !island_workspace_idents.contains(&d.ident));
        let roots = self.result.roots.clone();

        // The islands install the dependencies of their workspaces
        // themselves; the workspaces outside of them that depend on one get
        // it without what it depends on
        self.context.leaf_workspaces
            = island_workspace_idents.clone();

        async_section("Installing packages", async {
            let greedy_future = resolve_all(roots, &self.context, &lockfile, &maps, resolution_rx);

            if let Some(ref islands) = resolved_islands {
                // Store resolved islands for use during linking
                self.result.resolved_islands = islands.clone();

                let island_futures = islands.iter().map(|island| {
                    crate::island::resolve_island(island, &self.context, &lockfile)
                });

                let (_, island_results) = futures::future::try_join(
                    async { greedy_future.await; Ok::<(), Error>(()) },
                    futures::future::try_join_all(island_futures),
                ).await?;

                // Merge island results into install state and fetch packages
                let mut island_locators = Vec::new();

                // The packages whose dependencies aren't the same in all the
                // islands using them. PyPI locators don't encode the Python
                // version, but their dependencies are evaluated against the
                // island's targets: another island (say, on an older Python)
                // may have different ones.
                let mut diverging_locators
                    = BTreeSet::new();

                // What the first island to have a package made of it
                let mut first_views: BTreeMap<&Locator, &Resolution>
                    = BTreeMap::new();

                // Lockfile entries are shared (for checksum tracking etc.)
                for island_result in &island_results {
                    for (locator, resolution) in &island_result.normalized_resolutions {
                        island_locators.push(locator.clone());

                        let first_view
                            = *first_views.entry(locator).or_insert(resolution);

                        if first_view != resolution {
                            diverging_locators.insert(locator.clone());
                        }

                        let entry = self.result.lockfile.entries
                            .entry(locator.clone())
                            .or_insert_with(|| LockfileEntry {
                                checksum: None,
                                resolution: resolution.clone(),
                            });

                        // The entries hold what the packages declare: it's
                        // from there that `LockfileProject` gets the rules
                        // their dependencies go through
                        if let Some(dependencies) = island_result.declared_dependencies.get(locator) {
                            entry.resolution.dependencies = dependencies.clone();
                        }

                        // Islands targeting different Python versions list
                        // different variants for the same release; the
                        // entry keeps all of them, for the fetch below to
                        // know the package has some, and each island only
                        // resolves (and selects) its own.
                        for variant in &resolution.variants {
                            if !entry.resolution.variants.contains(variant) {
                                entry.resolution.variants.push(variant.clone());
                            }
                        }

                        entry.resolution.variants.sort();
                    }
                }

                for island_result in island_results {
                    let island_id = island_result.island_id.clone();

                    // Store per-island mappings (kept separate from global maps
                    // to preserve island isolation)
                    self.result.install_state.island_descriptor_to_locator
                        .insert(island_id.clone(), island_result.descriptor_to_locator.clone());
                    self.result.install_state.island_normalized_resolutions
                        .insert(island_id.clone(), island_result.normalized_resolutions.clone());

                    if let Some(input_hash) = &island_result.input_hash {
                        let shares_diverging_packages = island_result.normalized_resolutions.keys()
                            .any(|locator| diverging_locators.contains(locator));

                        self.result.lockfile.island_hashes
                            .insert(island_id.clone(), crate::island::locked_island_hash(input_hash, shares_diverging_packages));
                    }

                    // Each island stores what it resolved, along with the
                    // dependencies its packages have in it
                    self.result.lockfile.islands.insert(island_id, LockfileIsland {
                        resolutions: island_result.descriptor_to_locator,
                        packages: island_result.normalized_resolutions,
                    });
                }

                // Fetch all island-resolved packages so package_data is
                // available for checksum computation and linking. Packages
                // with per-platform variants have no artifact of their own,
                // and variants for other platforms may only be mocked.
                let system_fetch
                    = self.context.system_fetch.unwrap();

                let mut fetch_futures
                    = vec![];

                for locator in island_locators {
                    let resolution
                        = &self.result.lockfile.entries[&locator].resolution;

                    if !resolution.variants.is_empty() {
                        let _ = maps.fetch_map.entry(locator.clone())
                            .set(Ok(FetchResult::new(PackageData::Abstract)));

                        continue;
                    }

                    let has_lockfile_checksum = self.initial_lockfile.entries.get(&locator)
                        .is_some_and(|entry| entry.checksum.is_some());

                    let is_mock_request
                        = !system_fetch.should_fetch(&resolution.requirements, has_lockfile_checksum);

                    if resolution.requirements.is_conditional() {
                        self.result.install_state.conditional_locators.insert(locator.clone());

                        if is_mock_request {
                            self.result.install_state.disabled_locators.insert(locator.clone());
                        }
                    }

                    fetch_futures.push(ensure_fetched(locator, is_mock_request, &self.context, &maps));
                }

                futures::future::join_all(fetch_futures).await;
            } else {
                greedy_future.await;
            }

            // Collect errors from both maps
            let mut errors
                = maps.resolution_map.collect_errors();

            errors.extend(maps.fetch_map.collect_errors());

            if !errors.is_empty() {
                return Err(Error::SilentError);
            }

            self.result.install_state.lazy_locators
                = std::mem::take(&mut *maps.lazy_locators.lock().unwrap());

            let resolution_map
                = Arc::try_unwrap(maps.resolution_map)
                    .unwrap_or_else(|_| panic!("resolution_map should have no other references"));

            let fetch_map
                = Arc::try_unwrap(maps.fetch_map)
                    .unwrap_or_else(|_| panic!("fetch_map should have no other references"));

            for (descriptor, result) in resolution_map.into_results() {
                let Ok(ResolutionResult { resolution, original_resolution, package_data }) = result else {
                    unreachable!("Already handled above")
                };

                self.record_descriptor(descriptor, resolution.locator.clone());
                self.record_resolution(resolution, original_resolution, package_data)?;
            }

            let fetches = fetch_map.into_results()
                .into_iter()
                .map(|(locator, result)| {
                    let Ok(FetchResult {package_data, ..}) = result else {
                        unreachable!("Already handled above");
                    };

                    (locator, package_data)
                })
                .collect();

            self.record_fetches(fetches)?;

            Ok::<(), Error>(())
        }).await?;

        let check_checksums = self.context.check_checksums;

        // The previous install shadowed the checksums of the archives it saw
        // in its state, including those the lockfile doesn't record (the
        // packages of other systems only get theirs once downloaded, cf the
        // systemFetch setting). Cache archives are deterministic for a given
        // install configuration, so when it didn't change we can trust that
        // shadow like we trust the lockfile checksums, rather than re-hashing
        // archives that often weigh 100MB+ on every install.
        let current_install_config_hash = self.context.project
            .map(|project| project.install_config_hash());

        let reusable_cache_checksums = self.previous_state
            .filter(|_| !check_checksums)
            .filter(|state| state.install_config_hash.is_some() && state.install_config_hash == current_install_config_hash)
            .map(|state| &state.cache_checksums);

        let missing_checksums = self.result.lockfile.entries.values()
            .filter(|entry| {
                // --check-cache forces a fresh hash even when the
                // lockfile already had one, so on-disk tampering shows.
                if check_checksums {
                    return true;
                }

                let locator
                    = &entry.resolution.locator;

                // Freshly fetched archives were hashed as they were written
                // to the cache; that checksum takes precedence below anyway.
                let has_fresh_checksum = self.result.package_data.get(locator)
                    .is_some_and(|package_data| package_data.checksum().is_some());

                if has_fresh_checksum {
                    return false;
                }

                let has_lockfile_checksum = self.initial_lockfile.entries.get(locator)
                    .is_some_and(|previous_entry| previous_entry.checksum.is_some());

                let has_cache_checksum = reusable_cache_checksums
                    .is_some_and(|cache_checksums| cache_checksums.contains_key(locator));

                !has_lockfile_checksum && !has_cache_checksum
            })
            .flat_map(|entry| {
                let package_data = self.result.package_data.get(&entry.resolution.locator)
                    .unwrap_or_else(|| panic!("Expected a matching package data to be found for any fetched locator; not found for {}.", entry.resolution.locator.to_file_string()));

                let PackageData::Zip {archive_path, ..} = package_data else {
                    return None;
                };

                if !archive_path.fs_exists() {
                    return None;
                }

                Some((entry.resolution.locator.clone(), archive_path))
            })
            .collect::<Vec<_>>();

        let late_checksums = missing_checksums.into_par_iter()
            .map(|(locator, archive_path)| -> Result<_, Error> {
                let archive_data = archive_path
                    .fs_read_prealloc()?;

                let checksum
                    = Hash64::from_data(&archive_data);

                Ok((locator, checksum))
            })
            .collect::<Result<BTreeMap<_, _>, Error>>()?;

        for entry in self.result.lockfile.entries.values_mut() {
            let package_data = self.result.package_data
                .get(&entry.resolution.locator)
                .unwrap_or_else(|| panic!("Expected a matching package data to be found for any fetched locator; not found for {}.", entry.resolution.locator.to_file_string()));

            let previous_entry
                = self.initial_lockfile.entries.get(&entry.resolution.locator);

            let previous_checksum = previous_entry
                .and_then(|s| s.checksum.as_ref());

            let previous_cache_checksum = self.previous_state
                .and_then(|state| state.cache_checksums.get(&entry.resolution.locator));

            // Under --check-cache, prefer freshly-hashed late_checksums
            // over the lockfile's record so tampered files surface.
            let checksum = package_data.checksum()
                .or_else(|| if self.context.check_checksums {
                    late_checksums.get(&entry.resolution.locator).cloned()
                } else {
                    None
                })
                .or_else(|| previous_checksum.cloned())
                .or_else(|| late_checksums.get(&entry.resolution.locator).cloned())
                .or_else(|| reusable_cache_checksums.and_then(|cache_checksums| cache_checksums.get(&entry.resolution.locator)).cloned());

            let is_conditional_locator
                = self.result.install_state.conditional_locators
                    .contains(&entry.resolution.locator);

            // Shadow the checksum in install state; it's what --check-cache
            // compares against when the lockfile doesn't record one.
            if let Some(cs) = &checksum {
                self.result.install_state.cache_checksums
                    .insert(entry.resolution.locator.clone(), cs.clone());
            }

            // The packages of other systems get their checksum recorded in
            // the lockfile once an install downloads them; until then, the
            // only thing we can compare a fresh hash to is that shadow.
            if self.context.check_checksums && is_conditional_locator && previous_checksum.is_none() {
                let recomputed = late_checksums.get(&entry.resolution.locator);
                if let (Some(recomputed), Some(previous_cache_checksum)) = (recomputed, previous_cache_checksum) {
                    if recomputed != previous_cache_checksum {
                        if let PackageData::Zip {archive_path, ..} = package_data {
                            if let Some(project) = &self.context.project {
                                let quarantine_path = project.ignore_path()
                                    .with_join_str("quarantine")
                                    .with_join_str(entry.resolution.locator.slug())
                                    .with_ext("zip");

                                let data = archive_path
                                    .fs_read_prealloc()?;

                                quarantine_path
                                    .fs_create_parent()?
                                    .fs_write(&data)?;
                            }

                            return Err(Error::ChecksumMismatch(entry.resolution.locator.clone()));
                        }
                    }
                }
            }

            if self.context.check_checksums {
                if let Some(previous_checksum) = previous_checksum {
                    if checksum.as_ref() != Some(previous_checksum) {
                        if let PackageData::Zip {archive_path, ..} = package_data {
                            if let Some(project) = &self.context.project {
                                let quarantine_path = project.ignore_path()
                                    .with_join_str("quarantine")
                                    .with_join_str(entry.resolution.locator.slug())
                                    .with_ext("zip");

                                let data = archive_path
                                    .fs_read_prealloc()?;

                                quarantine_path
                                    .fs_create_parent()?
                                    .fs_write(&data)?;
                            }

                            return Err(Error::ChecksumMismatch(entry.resolution.locator.clone()));
                        }
                    }
                }
            }

            entry.checksum = checksum;
        }

        self.unlink_other_systems();

        // The workspaces that aren't part of an island make one tree, and
        // each island makes its own. They must not be merged: a descriptor
        // can resolve to another locator from an island to the next, and a
        // locator can have other dependencies (the islands apply the
        // `resolutions` of their workspaces, Python packages depend on other
        // things from one interpreter to the next, ...).
        self.result.install_state.resolution_tree = TreeResolver::default()
            .with_resolutions(&self.result.install_state.descriptor_to_locator, &self.result.install_state.normalized_resolutions)?
            .with_roots(self.result.roots.clone())
            .run()?;

        for island in resolved_islands.iter().flatten() {
            let Some(island_descriptor_to_locator) = self.result.install_state.island_descriptor_to_locator.get(&island.id) else {
                continue;
            };

            let Some(island_resolutions) = self.result.install_state.island_normalized_resolutions.get(&island.id) else {
                continue;
            };

            // The tree resolver expects its roots to be resolved
            let island_roots = island.root_descriptors.iter()
                .filter(|descriptor| island_descriptor_to_locator.contains_key(*descriptor))
                .cloned()
                .collect();

            let island_tree = TreeResolver::default()
                .with_resolutions(island_descriptor_to_locator, island_resolutions)?
                .with_roots(island_roots)
                .run()?;

            self.result.install_state.island_resolution_trees
                .insert(island.id.clone(), island_tree);

            if island.ecosystem == EcosystemName::Cargo {
                self.result.install_state.cargo_islands
                    .insert(island.id.clone());
            }

            if let (Some(project), Some(crates)) = (project, island.manifests.crates()) {
                for rel_path in crates.path_crates.values().flat_map(|path_crate| &path_crate.manifest_paths) {
                    if let Some(modified_at) = modified_at(&project.project_cwd.with_join(rel_path)) {
                        self.result.install_state.watched_manifests.insert(rel_path.clone(), modified_at);
                    }
                }
            }

            if island.linker == zpm_config::IslandLinker::Venv {
                self.result.install_state.venv_islands
                    .insert(island.id.clone());
            }
        }

        self.result.lockfile.resolutions = self.result.install_state.descriptor_to_locator.clone();

        self.result.skip_build = self.context.mode == Some(InstallMode::SkipBuild);

        self.result.rule_usage = self.context.rule_usage.clone();
        self.result.inline_builds = self.context.inline_builds;

        self.result.report_peer_diagnostics(self.context.project.unwrap());

        if let Some(cache) = &self.context.package_cache {
            cache.clean().await?;
        }

        Ok(self.result)
    }

    fn record_resolution(&mut self, resolution: Resolution, original_resolution: Resolution, package_data: Option<PackageData>) -> Result<(), Error> {
        let locator
            = resolution.locator.clone();
        let is_new_package
            = !self.result.install_state.normalized_resolutions.contains_key(&locator);

        self.result.install_state.normalized_resolutions.insert(locator.clone(), resolution.clone());

        if is_new_package {
            tracing::event!(
                target: "yarn::resolver",
                tracing::Level::INFO,
                locator = %locator.to_file_string(),
                ident = %locator.ident.to_file_string(),
                reference = %locator.reference.to_file_string(),
                "yarn.resolver.package_add",
            );
        }

        self.result.lockfile.entries.insert(locator.clone(), LockfileEntry {
            checksum: None,
            resolution: original_resolution,
        });

        if resolution.requirements.is_conditional() {
            let system_fetch
                = self.context.system_fetch.unwrap();

            let has_lockfile_checksum = self.initial_lockfile.entries.get(&locator)
                .is_some_and(|entry| entry.checksum.is_some());

            self.result.install_state.conditional_locators.insert(locator.clone());

            if !system_fetch.should_fetch(&resolution.requirements, has_lockfile_checksum) {
                self.result.install_state.disabled_locators.insert(locator.clone());
            }
        }

        if let Some(package_data) = package_data {
            self.record_fetch(locator, package_data)?;
        }

        Ok(())
    }

    /// The packages of the other systems of `systemSet` get downloaded for
    /// the lockfile to record their checksums, but they're only installed on
    /// the systems they're meant for; the linkers skip the packages they
    /// don't have the archive of.
    fn unlink_other_systems(&mut self) {
        let Some(system_fetch) = self.context.system_fetch else {
            return;
        };

        for locator in &self.result.install_state.conditional_locators {
            let is_for_current_system = self.result.install_state.normalized_resolutions.get(locator)
                .is_none_or(|resolution| system_fetch.is_for_current_system(&resolution.requirements));

            if is_for_current_system {
                continue;
            }

            // They're then treated just like the packages that weren't
            // downloaded: their content flags would otherwise lead the
            // linkers to extract them (because of their build scripts, for
            // instance), and the next install mustn't trust them, in case
            // it runs on the system they're meant for
            if let Some(package_data) = self.result.package_data.get_mut(locator) {
                if let PackageData::Zip {archive_path, context_directory, package_directory, ..} = package_data {
                    *package_data = PackageData::MissingZip {
                        archive_path: archive_path.clone(),
                        context_directory: context_directory.clone(),
                        package_directory: package_directory.clone(),
                    };

                    self.result.install_state.content_flags.insert(locator.clone(), ContentFlags::default());
                    self.result.install_state.disabled_locators.insert(locator.clone());
                }
            }

            // The lazy packages are extracted once needed, which these
            // never are; we didn't download them either, so the flags
            // recorded for them don't describe their content
            if self.result.install_state.lazy_locators.remove(locator) {
                self.result.install_state.disabled_locators.insert(locator.clone());
            }
        }
    }

    fn record_descriptor(&mut self, descriptor: Descriptor, locator: Locator) {
        self.result.install_state.descriptor_to_locator.insert(descriptor, locator);
    }

    fn record_fetch(&mut self, locator: Locator, package_data: PackageData) -> Result<(), Error> {
        self.record_fetches(vec![(locator, package_data)])
    }

    /// Records fetched packages along with their content flags. Packages
    /// the previous install didn't know about need their archives to be
    /// inspected, which is IO we parallelize across all of them.
    fn record_fetches(&mut self, fetches: Vec<(Locator, PackageData)>) -> Result<(), Error> {
        let previous_state
            = self.previous_state
                .filter(|previous_state| previous_state.content_flags_version == ContentFlags::VERSION);

        let content_flags = fetches.par_iter()
            .map(|(locator, package_data)| {
                previous_state
                    // Packages that weren't meant for the systems of the
                    // previous install weren't fetched, so the flags it
                    // recorded for them don't describe their content.
                    .filter(|previous_state| !previous_state.disabled_locators.contains(locator))
                    // Same for the lazy packages it didn't download
                    .filter(|previous_state| !previous_state.lazy_locators.contains(locator))
                    .and_then(|previous_state| previous_state.content_flags.get(locator))
                    .cloned()
                    .map_or_else(|| ContentFlags::extract(locator, package_data), Ok)
            })
            .collect::<Result<Vec<_>, Error>>()?;

        for ((locator, package_data), content_flags) in fetches.into_iter().zip(content_flags) {
            self.result.package_data.insert(locator.clone(), package_data);
            self.result.install_state.content_flags.insert(locator, content_flags);
        }

        Ok(())
    }

}

/**
 * Rules turning the dependencies declared by a package into the descriptors
 * that actually get resolved. They can either come from the project (when
 * running an install), or from a lockfile (when reconstructing the dependency
 * tree it describes).
 */
pub struct DependencyNormalizer<'a> {
    pub catalogs: &'a LockfileCatalogs,
    pub dependency_overrides: Cow<'a, OverrideSet>,
    pub package_extensions: &'a BTreeMap<SemverDescriptor, LockfilePackageExtension>,
    pub root_workspace: Locator,

    /// The workspaces of the project, whose dependencies are about their
    /// ecosystem
    pub workspaces: WorkspaceSet<'a>,

    pub rule_usage: Option<&'a Mutex<RuleUsage>>,
}

impl<'a> DependencyNormalizer<'a> {
    /// The ecosystem of the dependencies that a package or a workspace has
    /// without naming a protocol.
    ///
    /// It goes by who has the dependency rather than by which file its range
    /// comes from: a catalog entry or an override without a protocol is thus
    /// about the packages of whoever it applies to.
    fn ecosystem_of(&self, dependent: &Locator) -> EcosystemName {
        if !dependent.reference.is_workspace_reference() {
            return EcosystemName::of_dependent(dependent);
        }

        let ident = match &dependent.reference {
            Reference::WorkspaceIdent(params) => &params.ident,
            _ => &dependent.ident,
        };

        self.workspaces.try_by_ident(ident)
            .map_or(EcosystemName::DEFAULT, |workspace| workspace.ecosystem)
    }

    /// The ecosystem of a dependency: the one its range names, or else the
    /// one of its dependent.
    fn dependency_ecosystem(&self, dependent: &Locator, range: &Range) -> EcosystemName {
        let named_ecosystem = match BareRange::of(range) {
            Some(_) => None,
            None => EcosystemRange::of(range).map(|range| range.ecosystem()),
        };

        named_ecosystem.unwrap_or_else(|| self.ecosystem_of(dependent))
    }

    pub fn from_context(context: &'a InstallContext<'_>) -> Self {
        let project
            = context.project.expect("The project is required to normalize resolutions");

        Self {
            catalogs: &context.catalogs,
            dependency_overrides: Cow::Borrowed(&context.dependency_overrides),
            package_extensions: &context.package_extensions,
            root_workspace: project.root_workspace().locator(),
            workspaces: project.workspace_set(),
            rule_usage: Some(&context.rule_usage),
        }
    }

    pub fn from_lockfile(lockfile: &'a Lockfile, workspaces: WorkspaceSet<'a>) -> Self {
        Self {
            catalogs: &lockfile.project.catalogs,
            dependency_overrides: Cow::Owned(lockfile.project.dependency_overrides.to_rules().collect()),
            package_extensions: &lockfile.project.package_extensions,
            root_workspace: workspaces.root().locator(),
            workspaces,
            rule_usage: None,
        }
    }
}

/**
 * Replaces a reference to a catalog by the range the catalog stores for the
 * dependency, recording that the entry is in use (the lockfile only keeps
 * those). The range we get back can itself reference a catalog.
 */
fn expand_catalog_entry(normalizer: &DependencyNormalizer<'_>, ident: &Ident, params: &CatalogRange, expanded_catalog_entries: &mut BTreeSet<(String, Ident)>) -> Result<Range, Error> {
    let catalog_name
        = catalog_name(params);

    if !expanded_catalog_entries.insert((catalog_name.to_string(), ident.clone())) {
        return Err(Error::CatalogCycle {
            catalog: catalog_name.to_string(),
            ident: ident.clone(),
        });
    }

    let catalog_range
        = lookup_catalog_entry_in(normalizer.catalogs, params, ident)?;

    if let Some(rule_usage) = normalizer.rule_usage {
        let mut rule_usage = rule_usage.lock().unwrap();

        let catalog_usage = match rule_usage.catalog_entries.get_mut(catalog_name) {
            Some(catalog_usage) => catalog_usage,
            None => rule_usage.catalog_entries.entry(catalog_name.to_string()).or_default(),
        };

        if !catalog_usage.contains(ident) {
            catalog_usage.insert(ident.clone());
        }
    }

    Ok(catalog_range)
}

/**
 * The rule of the project matching a dependency, if any. Rules are matched
 * against the range the dependency is declared with and, when none matches
 * and that range references a catalog, against the ranges the catalogs
 * expand it into: `foo@^1.0.0` (the kind of key `yarn patch-commit -s`
 * writes) must apply to `foo: catalog:` when the catalog says `^1.0.0`.
 */
fn find_dependency_override<'n>(normalizer: &'n DependencyNormalizer<'_>, resolution: &Resolution, descriptor: &Descriptor) -> Result<Option<&'n OverrideRule>, Error> {
    let find = |descriptor: &Descriptor| {
        normalizer.dependency_overrides.find(&resolution.locator.ident, &resolution.version, descriptor)
    };

    let mut matching
        = find(descriptor);

    if matching.is_none() && normalizer.dependency_overrides.has_rules_for(&descriptor.ident) {
        // This expansion doesn't replace the one happening when the
        // dependency gets normalized, so it tracks its own cycles
        let mut expanded_catalog_entries
            = BTreeSet::new();

        let mut expanded
            = descriptor.clone();

        while matching.is_none() {
            let Range::Catalog(params) = &expanded.range else {
                break;
            };

            expanded.range
                = expand_catalog_entry(normalizer, &expanded.ident, params, &mut expanded_catalog_entries)?;

            matching
                = find(&expanded);
        }
    }

    Ok(matching)
}

/**
 * Records that a rule got applied, as the lockfile only keeps those.
 */
fn record_override_usage(normalizer: &DependencyNormalizer<'_>, rule: &OverrideRule) {
    if let Some(rule_usage) = normalizer.rule_usage {
        let mut rule_usage = rule_usage.lock().unwrap();

        if !rule_usage.dependency_overrides.contains(&rule.matcher) {
            rule_usage.dependency_overrides.insert(rule.matcher.clone());
        }
    }
}

fn normalize_resolution(normalizer: &DependencyNormalizer<'_>, descriptor: &mut Descriptor, resolution: &Resolution, apply_overrides: bool) -> Result<(), Error> {
    let mut expanded_catalog_entries
        = BTreeSet::new();

    normalize_resolution_rec(normalizer, descriptor, resolution, apply_overrides, &mut expanded_catalog_entries)
}

/**
 * Catalog entries are allowed to expand into ranges that themselves go
 * through a catalog (directly, or as the inner descriptor of a patch), so
 * we keep track of the entries we already expanded: without that, an entry
 * that ends up referencing itself recurses until the stack overflows, and
 * those entries can come straight from a lockfile.
 */
fn normalize_resolution_rec(normalizer: &DependencyNormalizer<'_>, descriptor: &mut Descriptor, resolution: &Resolution, apply_overrides: bool, expanded_catalog_entries: &mut BTreeSet<(String, Ident)>) -> Result<(), Error> {
    if apply_overrides {
        let resolution_override = find_dependency_override(normalizer, resolution, descriptor)?
            .and_then(|rule| match &rule.action {
                OverrideAction::Replace(range) => Some((rule, range.clone())),
                OverrideAction::Remove => None,
            });

        if let Some((rule, replacement_range)) = resolution_override {
            record_override_usage(normalizer, rule);

            descriptor.range = replacement_range;

            if descriptor.range.details().require_binding {
                descriptor.parent = Some(normalizer.root_workspace.clone());
            } else {
                descriptor.parent = None;
            }
        } else if descriptor.range.details().require_binding {
            descriptor.parent = Some(resolution.locator.clone());
        }

        // The packages we patch are those of npm; other registries have
        // unrelated ones under the same names
        if has_builtin_patch(&descriptor.ident) && normalizer.dependency_ecosystem(&resolution.locator, &descriptor.range) == EcosystemName::Npm {
            descriptor.range = PatchRange {
                inner: Box::new(UrlEncoded::new(descriptor.clone())),
                path: "<builtin>".to_string(),
            }.into();
        }
    }

    match &mut descriptor.range {
        Range::Catalog(params) => {
            descriptor.range
                = expand_catalog_entry(normalizer, &descriptor.ident, params, expanded_catalog_entries)?;

            if descriptor.range.details().require_binding {
                descriptor.parent = Some(normalizer.root_workspace.clone());
            } else {
                descriptor.parent = None;
            }

            normalize_resolution_rec(normalizer, descriptor, resolution, false, expanded_catalog_entries)?;
        },

        Range::Patch(params) => {
            normalize_resolution_rec(normalizer, &mut params.inner.as_mut().0, resolution, false, expanded_catalog_entries)?;
        },

        Range::AnonymousSemver(_) | Range::AnonymousTag(_) => {
            descriptor.range
                = normalizer.ecosystem_of(&resolution.locator).qualify_range(&descriptor.ident, &descriptor.range)?;
        },

        range if range.is_location() => {
            descriptor.range
                = normalizer.ecosystem_of(&resolution.locator).qualify_location(&descriptor.ident, &descriptor.range)?;
        },

        _ => {},
    };

    Ok(())
}

const BUILTIN_EXTENSIONS_JSON: &str = include_str!("../data/builtin-extensions.json");

static BUILTIN_EXTENSIONS: LazyLock<BTreeMap<SemverDescriptor, PackageExtension>> = LazyLock::new(|| {
    let extensions: Vec<(SemverDescriptor, PackageExtension)>
        = serde_json::from_str(BUILTIN_EXTENSIONS_JSON)
            .expect("Failed to parse builtin extensions JSON");

    let extension_map = extensions
        .into_iter()
        .collect::<BTreeMap<_, _>>();

    extension_map
});

/// The dependencies of a package once the project's rules are applied to
/// them, along with its peer dependencies and those of them that are
/// optional.
pub type NormalizedDependencies = (BTreeMap<Ident, Descriptor>, BTreeMap<Ident, PeerRange>, BTreeSet<Ident>);

pub fn normalize_resolutions(context: &InstallContext<'_>, resolution: &Resolution) -> Result<NormalizedDependencies, Error> {
    normalize_resolutions_with(&DependencyNormalizer::from_context(context), resolution)
}

fn is_removed_dependency(normalizer: &DependencyNormalizer<'_>, resolution: &Resolution, descriptor: &Descriptor) -> Result<bool, Error> {
    let matching
        = find_dependency_override(normalizer, resolution, descriptor)?;

    let Some(rule) = matching.filter(|rule| rule.action == OverrideAction::Remove) else {
        return Ok(false);
    };

    record_override_usage(normalizer, rule);

    Ok(true)
}

/**
 * Drops the entries of the map that a rule of the project removes.
 */
fn remove_dependencies<T>(normalizer: &DependencyNormalizer<'_>, resolution: &Resolution, dependencies: &mut BTreeMap<Ident, T>, to_descriptor: impl Fn(&Ident, &T) -> Descriptor) -> Result<(), Error> {
    let mut removed
        = Vec::new();

    for (ident, value) in dependencies.iter() {
        if is_removed_dependency(normalizer, resolution, &to_descriptor(ident, value))? {
            removed.push(ident.clone());
        }
    }

    for ident in removed {
        dependencies.remove(&ident);
    }

    Ok(())
}

pub fn normalize_resolutions_with(normalizer: &DependencyNormalizer<'_>, resolution: &Resolution) -> Result<NormalizedDependencies, Error> {
    let mut dependencies
        = resolution.dependencies.clone();

    let mut peer_dependencies
        = resolution.peer_dependencies.clone();

    // Peers get added below, and some are made optional; whoever asks
    // whether a peer is required must get the answer from here rather than
    // from what the package declared.
    let mut optional_peer_dependencies
        = resolution.optional_peer_dependencies.clone();

    if let Reference::Git(params) = resolution.locator.reference.unqualified_reference() {
        for descriptor in resolution.dependencies.values() {
            let updated_range = match &descriptor.range {
                Range::WorkspaceIdent(WorkspaceIdentRange {ident, ..}) => {
                    let mut workspace_git_range
                        = params.git.to_git_range();

                    workspace_git_range.prepare_params.workspace = Some(ident.to_file_string());

                    Some(Range::Git(GitRange {
                        git: workspace_git_range,
                    }))
                }

                Range::WorkspaceMagic(_) |
                Range::WorkspaceSemver(_) => {
                    let mut workspace_git_range
                        = params.git.to_git_range();

                    workspace_git_range.prepare_params.workspace = Some(descriptor.ident.to_file_string());

                    Some(Range::Git(GitRange {
                        git: workspace_git_range,
                    }))
                },

                _ => {
                    None
                },
            };

            if let Some(updated_range) = updated_range {
                dependencies.insert(
                    descriptor.ident.clone(),
                    Descriptor::new(descriptor.ident.clone(), updated_range),
                );
            }
        }
    }

    for (descriptor, extension) in normalizer.package_extensions.iter() {
        if descriptor.ident == resolution.locator.ident && descriptor.range.check(&resolution.version) {
            // Nobody's interested in any of this when there's no tracker
            let mut untracked = RuleUsage::default();
            let mut usage = normalizer.rule_usage.map(|usage| usage.lock().unwrap());
            let usage = usage.as_deref_mut().unwrap_or(&mut untracked);

            // Matching at all is what makes a rule worth storing, even when
            // none of its fields end up doing anything
            usage.package_extensions.entry(descriptor.clone()).or_default();

            for (dependency, range) in extension.dependencies.iter() {
                let key = ExtensionFieldKey::Dependency(dependency.clone());
                if dependencies.contains_key(dependency) {
                    usage.record_extension(descriptor, key, RuleEffect::Redundant);
                } else {
                    dependencies.insert(dependency.clone(), Descriptor::new_bound(dependency.clone(), range.clone(), None));
                    usage.record_extension(descriptor, key, RuleEffect::Used);
                }
            }

            for (peer_dependency, range) in extension.peer_dependencies.iter() {
                let key = ExtensionFieldKey::PeerDependency(peer_dependency.clone());
                if peer_dependencies.contains_key(peer_dependency) {
                    usage.record_extension(descriptor, key, RuleEffect::Redundant);
                } else {
                    peer_dependencies.insert(peer_dependency.clone(), range.clone());
                    usage.record_extension(descriptor, key, RuleEffect::Used);
                }
            }

            for (peer_dependency, meta) in extension.peer_dependencies_meta.iter() {
                if meta.optional == Some(true) {
                    let key = ExtensionFieldKey::PeerDependencyMetaOptional(peer_dependency.clone());
                    if resolution.optional_peer_dependencies.contains(peer_dependency) {
                        usage.record_extension(descriptor, key, RuleEffect::Redundant);
                    } else {
                        optional_peer_dependencies.insert(peer_dependency.clone());
                        usage.record_extension(descriptor, key, RuleEffect::Used);
                    }
                }
            }
        }
    }

    for (descriptor, extension) in BUILTIN_EXTENSIONS.iter() {
        if descriptor.ident == resolution.locator.ident && descriptor.range.check(&resolution.version) {
            for (dependency, range) in extension.dependencies.iter() {
                if !dependencies.contains_key(dependency) {
                    dependencies.insert(dependency.clone(), Descriptor::new_bound(dependency.clone(), range.value.clone(), None));
                }
            }

            for (peer_dependency, range) in extension.peer_dependencies.iter() {
                if !peer_dependencies.contains_key(peer_dependency) {
                    peer_dependencies.insert(peer_dependency.clone(), range.value.clone());
                }
            }

            for (peer_dependency, meta) in extension.peer_dependencies_meta.iter() {
                if meta.optional.value == Some(true) {
                    optional_peer_dependencies.insert(peer_dependency.clone());
                }
            }
        }
    }

    // Workspaces can reference catalogs in their peer dependencies; they
    // never reach the published packages (`yarn pack` replaces them), so a
    // stray one coming from elsewhere degrades the same way as the other
    // peer ranges we can't use.
    for (ident, peer_range) in peer_dependencies.iter_mut() {
        let PeerRange::Catalog(params) = peer_range else {
            continue;
        };

        if !resolution.locator.reference.is_workspace_reference() {
            *peer_range = SemverPeerRange {range: zpm_semver::Range::any()}.into();
            continue;
        }

        *peer_range = lookup_catalog_peer_range_in(normalizer.catalogs, params, &resolution.locator, ident, |catalog_name| {
            if let Some(rule_usage) = normalizer.rule_usage {
                rule_usage.lock().unwrap().catalog_entries
                    .entry(catalog_name.to_string())
                    .or_default()
                    .insert(ident.clone());
            }
        })?;
    }

    remove_dependencies(normalizer, resolution, &mut dependencies, |_, descriptor| descriptor.clone())?;

    // Some protocols need to know about the package that declares the
    // dependency (for example the `portal:` protocol, which always points
    // to a location relative to the parent package. We mutate the
    // descriptors for these protocols to "bind" them to a particular
    // parent descriptor. In effect, it means we're creating a unique
    // version of the package, which will be resolved / fetched
    // independently from any other.
    //
    for descriptor in dependencies.values_mut() {
        normalize_resolution(normalizer, descriptor, resolution, true)?;
    }

    let peer_descriptor = |ident: &Ident, range: &PeerRange| {
        Descriptor::new(ident.clone(), range.to_range())
    };

    remove_dependencies(normalizer, resolution, &mut peer_dependencies, peer_descriptor)?;

    for name in peer_dependencies.keys().filter(|ident| ident.scope() != Some("@types")).cloned().collect::<Vec<_>>() {
        let types_ident
            = name.type_ident();

        if dependencies.contains_key(&types_ident) {
            continue;
        }

        // The types of a peer dependency are there for the packages that
        // need them to type-check; nothing requires them, unless the
        // package asks for them itself.
        if let btree_map::Entry::Vacant(entry) = peer_dependencies.entry(types_ident.clone()) {
            entry.insert(SemverPeerRange {range: zpm_semver::Range::from_file_string("*").unwrap()}.into());
            optional_peer_dependencies.insert(types_ident);
        }
    }

    remove_dependencies(normalizer, resolution, &mut peer_dependencies, peer_descriptor)?;

    optional_peer_dependencies
        .retain(|ident| peer_dependencies.contains_key(ident));

    Ok((dependencies, peer_dependencies, optional_peer_dependencies))
}

#[cfg(test)]
mod tests {
    use zpm_utils::FromFileString;

    use super::*;

    fn locator(source: &str) -> Locator {
        Locator::from_file_string(source).unwrap()
    }

    fn descriptor(source: &str) -> Descriptor {
        Descriptor::from_file_string(source).unwrap()
    }

    /// Builds a tree out of `(package, [(dependency range, dependency)])`
    /// entries, whose roots are the given workspaces.
    fn tree(roots: &[&str], packages: &[(&str, &[(&str, &str)])]) -> ResolutionTree {
        let mut tree
            = ResolutionTree::default();

        for root in roots {
            let root_descriptor
                = descriptor(&format!("{root}@workspace:^"));

            tree.descriptor_to_locator.insert(root_descriptor.clone(), locator(&format!("{root}@workspace:{root}")));
            tree.roots.insert(root_descriptor);
        }

        for (package, dependencies) in packages {
            let mut resolution
                = Resolution::new_empty(locator(package), zpm_semver::Version::default());

            for (dependency_descriptor, dependency_locator) in *dependencies {
                let dependency_descriptor
                    = descriptor(dependency_descriptor);

                tree.descriptor_to_locator.insert(dependency_descriptor.clone(), locator(dependency_locator));
                resolution.dependencies.insert(dependency_descriptor.ident.clone(), dependency_descriptor);
            }

            tree.locator_resolutions.insert(resolution.locator.clone(), resolution);
        }

        tree
    }

    /// A project whose root depends on a workspace of a node-modules
    /// island, twice (once through an alias); a workspace of a Python
    /// island depends on that same workspace. Each tree resolved the
    /// dependency of the shared workspace on its own.
    fn install_state() -> InstallState {
        let mut install_state
            = InstallState::default();

        install_state.resolution_tree = tree(&["root"], &[
            ("root@workspace:root", &[("lib@workspace:lib", "lib@workspace:lib"), ("aliased@workspace:lib", "aliased@workspace:lib"), ("shared@npm:1.0.0", "shared@npm:1.0.0")]),
            ("lib@workspace:lib", &[("dep@npm:^1.0.0", "dep@npm:1.0.0")]),
            ("aliased@workspace:lib", &[("dep@npm:^1.0.0", "dep@npm:1.0.0")]),
            ("dep@npm:1.0.0", &[]),
            ("shared@npm:1.0.0", &[]),
        ]);

        install_state.island_resolution_trees.insert("node".to_string(), tree(&["lib"], &[
            ("lib@workspace:lib", &[("dep@npm:^1.0.0", "dep@npm:2.0.0")]),
            ("dep@npm:2.0.0", &[("shared@npm:1.0.0", "shared@npm:1.0.0")]),
            ("shared@npm:1.0.0", &[]),
        ]));

        install_state.island_resolution_trees.insert("python".to_string(), tree(&["app"], &[
            ("app@workspace:app", &[("lib@workspace:lib", "lib@workspace:lib")]),
            ("lib@workspace:lib", &[("dep@npm:^1.0.0", "dep@npm:1.5.0")]),
            ("dep@npm:1.5.0", &[]),
        ]));

        install_state.venv_islands.insert("python".to_string());

        install_state
    }

    fn owned(install_state: &InstallState, tree_idx: usize) -> Vec<String> {
        let mut owned = install_state.owned_resolutions().into_iter()
            .filter(|(owner_idx, _, _)| *owner_idx == tree_idx)
            .map(|(_, _, resolution)| resolution.locator.to_file_string())
            .collect::<Vec<_>>();

        owned.sort();
        owned
    }

    #[test]
    fn workspaces_are_read_from_the_tree_they_get_their_dependencies_from() {
        let install_state
            = install_state();

        assert_eq!(install_state.workspace_resolution_tree_index(&Ident::new("root")), 0);
        assert_eq!(install_state.workspace_resolution_tree_index(&Ident::new("lib")), 1);
        assert_eq!(install_state.workspace_resolution_tree_index(&Ident::new("app")), 2);

        let lib
            = locator("lib@workspace:lib");

        // However the project names the workspace of the island, it's
        // followed in the tree of the island, under its own locator
        assert_eq!(install_state.followed_instance(0, &lib), (1, lib.clone()));
        assert_eq!(install_state.followed_instance(0, &locator("aliased@workspace:lib")), (1, lib.clone()));
        assert_eq!(install_state.followed_instance(0, &lib.virtualized_for(&locator("root@workspace:root"))), (1, lib.clone()));

        // The other packages, and the workspaces of the tree itself, stay
        assert_eq!(install_state.followed_instance(0, &locator("shared@npm:1.0.0")), (0, locator("shared@npm:1.0.0")));
        assert_eq!(install_state.followed_instance(1, &lib), (1, lib.clone()));
    }

    #[test]
    fn python_environments_keep_the_workspaces_of_other_trees() {
        let install_state
            = install_state();

        let lib
            = locator("lib@workspace:lib");

        // The environment of `app` holds what the island resolved for `lib`
        assert!(!install_state.is_foreign_workspace(2, &lib));
        assert_eq!(install_state.followed_instance(2, &lib), (2, lib.clone()));

        assert_eq!(owned(&install_state, 2), vec!["app@workspace:app", "dep@npm:1.5.0", "lib@workspace:lib"]);
    }

    #[test]
    fn trees_are_not_responsible_for_what_they_resolved_under_foreign_workspaces() {
        let install_state
            = install_state();

        let reachable = install_state.reachable_locators(0).into_iter()
            .map(|locator| locator.to_file_string())
            .collect::<Vec<_>>();

        // The workspace of the island is reached, but not followed
        assert_eq!(reachable, vec!["aliased@workspace:lib", "lib@workspace:lib", "root@workspace:root", "shared@npm:1.0.0"]);

        assert_eq!(owned(&install_state, 0), vec!["root@workspace:root", "shared@npm:1.0.0"]);
        assert_eq!(owned(&install_state, 1), vec!["dep@npm:2.0.0", "lib@workspace:lib", "shared@npm:1.0.0"]);
    }
}
