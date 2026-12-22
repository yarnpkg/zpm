use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use pubgrub::{DependencyProvider, Dependencies, PackageResolutionStatistics, VersionSet};
use zpm_primitives::{Descriptor, Ident, Locator};
use zpm_utils::ToFileString;

use crate::error::Error;
use crate::install::InstallContext;
use crate::ecosystems::{EcosystemId, EcosystemRange, EcosystemReference};
use crate::island_types::{ExactSet, IslandPackage, IslandPackageKey, IslandVersion, IslandVersionSet};
use crate::resolvers::Resolution;

/// Error type for island resolution, compatible with pubgrub's error trait.
#[derive(Clone, Debug)]
pub struct IslandResolutionError {
    pub message: String,
}

impl fmt::Display for IslandResolutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for IslandResolutionError {}

impl From<Error> for IslandResolutionError {
    fn from(err: Error) -> Self {
        IslandResolutionError {
            message: format!("{}", err),
        }
    }
}

type IslandDependencies = Dependencies<IslandPackage, IslandVersionSet, String>;

/// Priority tiers for pubgrub package selection.
///
/// Derived `Ord` gives higher priority to later variants. Within each
/// tier, `Reverse<usize>` orders by discovery time (earlier = higher).
///
/// Modelled after uv's `PubGrubPriority`:
///   <https://github.com/astral-sh/uv/blob/main/crates/uv-resolver/src/pubgrub/priority.rs>
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum IslandPriority {
    /// Default for range constraints (e.g. `^1.0.0`).
    Unspecified(Reverse<usize>),
    /// Packages involved in many conflicts — resolve earlier to prune
    /// the search space.
    Conflict(Reverse<usize>),
    /// Packages pinned to a single version (exact semver or non-semver
    /// singleton). Only one possible choice, so free to resolve first.
    Singleton(Reverse<usize>),
    /// Packages whose version is locked in the previous lockfile.
    Locked(Reverse<usize>),
}

/// The pubgrub DependencyProvider for island resolution.
pub struct IslandDependencyProvider<'a> {
    pub island_id: String,
    pub locked_versions: BTreeMap<IslandPackageKey, Locator>,
    pub enforced_resolutions: BTreeMap<Descriptor, Option<Locator>>,
    pub handle: tokio::runtime::Handle,
    /// The root dependencies: one entry per workspace as an exact singleton.
    pub root_deps: BTreeMap<IslandPackage, IslandVersionSet>,
    /// Install context for resolving versions and dependencies from the registry.
    pub ctx: &'a InstallContext<'a>,
    /// Each workspace's manifest dependencies (regular + optionally dev).
    pub workspace_deps: BTreeMap<Ident, BTreeMap<Ident, Descriptor>>,
    /// Cache of full resolutions fetched during dependency resolution.
    /// Keyed by locator so convert_solution can retrieve them.
    pub resolution_cache: RefCell<BTreeMap<Locator, Resolution>>,
    /// Cache of extra-specific dependency resolutions. These are solver
    /// proxies only: their dependencies are merged back into the base package
    /// resolution after PubGrub completes.
    pub extra_resolution_cache: RefCell<BTreeMap<(Locator, String), Resolution>>,
    /// Monotonic counter for discovery order (breadth-first priority).
    discovery_counter: Cell<usize>,
    /// Maps package → discovery index (first time seen in prioritize).
    discovery_order: RefCell<BTreeMap<IslandPackageKey, usize>>,
    /// Packages required through the ranges of a dedicated ecosystem
    /// (`pypi:`); their candidates come from its registry rather than from
    /// the one of the default ecosystem.
    package_ecosystems: RefCell<BTreeMap<IslandPackageKey, EcosystemId>>,
    /// Memoized candidates, by ecosystem and package (preferred first).
    candidates: RefCell<BTreeMap<(EcosystemId, Ident), Rc<Vec<IslandVersion>>>>,
    /// Memoized `local_workspaces()`
    local_workspaces: RefCell<Option<std::collections::BTreeSet<Ident>>>,
}

impl<'a> IslandDependencyProvider<'a> {
    pub fn new(
        island_id: String,
        locked_versions: BTreeMap<IslandPackageKey, Locator>,
        enforced_resolutions: BTreeMap<Descriptor, Option<Locator>>,
        handle: tokio::runtime::Handle,
        root_deps: BTreeMap<IslandPackage, IslandVersionSet>,
        ctx: &'a InstallContext<'a>,
        workspace_deps: BTreeMap<Ident, BTreeMap<Ident, Descriptor>>,
    ) -> Self {
        Self {
            island_id,
            locked_versions,
            enforced_resolutions,
            handle,
            root_deps,
            ctx,
            workspace_deps,
            resolution_cache: RefCell::new(BTreeMap::new()),
            extra_resolution_cache: RefCell::new(BTreeMap::new()),
            discovery_counter: Cell::new(0),
            discovery_order: RefCell::new(BTreeMap::new()),
            package_ecosystems: RefCell::new(BTreeMap::new()),
            candidates: RefCell::new(BTreeMap::new()),
            local_workspaces: RefCell::new(None),
        }
    }

    /// The ecosystem the candidates of a package come from.
    fn package_ecosystem(&self, key: &IslandPackageKey, range: &IslandVersionSet) -> EcosystemId {
        EcosystemId::of_version_set(range)
            .or_else(|| self.package_ecosystems.borrow().get(key).copied())
            .unwrap_or(EcosystemId::DEFAULT)
    }

    /// Whether the version satisfies the constraints the island puts on
    /// the package (they only exist for the packages of a registry).
    fn satisfies_constraints(&self, version: &IslandVersion) -> bool {
        EcosystemReference::of(&version.0)
            .map_or(true, |reference| reference.accepts(self.ctx))
    }

    /// The versions the registry of an ecosystem has for a package, the
    /// preferred ones first.
    fn fetch_candidates(&self, ecosystem: EcosystemId, package: &Ident) -> Result<Rc<Vec<IslandVersion>>, IslandResolutionError> {
        let cache_key
            = (ecosystem, package.clone());

        if let Some(candidates) = self.candidates.borrow().get(&cache_key) {
            return Ok(candidates.clone());
        }

        let candidates = self.handle.block_on(
            ecosystem.candidates(self.ctx, package)
        ).map_err(IslandResolutionError::from)?;

        let candidates
            = Rc::new(candidates);

        self.candidates.borrow_mut()
            .insert(cache_key, candidates.clone());

        Ok(candidates)
    }

    /// The versions a dependency accepts, if the solver can pick one amongst
    /// several (cf `Ecosystem::version_set`).
    ///
    /// The versions of an alias are those of the package it stands for. They
    /// are listed one by one, so that they can't be mistaken for versions of
    /// the package that has the name of the alias.
    fn version_set(&self, descriptor: &Descriptor) -> Result<Option<IslandVersionSet>, IslandResolutionError> {
        let Some(target) = descriptor.range.alias_target() else {
            return Ok(EcosystemRange::of(&descriptor.range).and_then(|range| range.version_set()));
        };

        let Some(range) = EcosystemRange::of(&target.range) else {
            return Ok(None);
        };

        let Some(version_set) = range.version_set() else {
            return Ok(None);
        };

        // `foo@npm:foo@^1.0.0` is a longer way to write `foo@npm:^1.0.0`
        if target.ident == descriptor.ident {
            return Ok(Some(version_set));
        }

        let candidates
            = self.fetch_candidates(range.ecosystem(), &target.ident)?;

        let versions = candidates.iter()
            .filter(|candidate| version_set.contains(candidate))
            .filter_map(|candidate| candidate.aliased_as(&descriptor.ident));

        Ok(Some(IslandVersionSet::exact(versions)))
    }

    /// The workspace locator for `ident` when the island already uses that
    /// workspace through a local (`workspace:`) edge somewhere in its graph.
    fn local_workspace_locator(&self, ident: &Ident) -> Option<Locator> {
        if !self.local_workspaces().contains(ident) {
            return None;
        }

        Some(Locator::new(ident.clone(), zpm_primitives::WorkspaceIdentReference {ident: ident.clone()}.into()))
    }

    /// The workspaces reachable from the island's own workspaces through
    /// `workspace:` dependencies (path sources in uv terms)
    fn local_workspaces(&self) -> std::cell::Ref<'_, std::collections::BTreeSet<Ident>> {
        if self.local_workspaces.borrow().is_none() {
            let mut seen
                = std::collections::BTreeSet::new();

            let mut queue
                = self.workspace_deps.keys().cloned().collect::<Vec<_>>();

            while let Some(ident) = queue.pop() {
                if !seen.insert(ident.clone()) {
                    continue;
                }

                // The island doesn't follow the workspaces it leaves to
                // their own tree (cf `InstallContext::leaf_workspaces`)
                let dependencies = match self.workspace_deps.get(&ident) {
                    Some(dependencies) => dependencies.clone(),
                    None if self.ctx.leaf_workspaces.contains(&ident) => BTreeMap::new(),
                    None => self.ctx.project
                        .and_then(|project| project.workspace_by_ident(&ident).ok())
                        .map(|workspace| workspace.manifest.remote.dependencies.clone())
                        .unwrap_or_default(),
                };

                for (dependency_ident, descriptor) in dependencies {
                    if descriptor.range.is_workspace() {
                        queue.push(dependency_ident);
                    }
                }
            }

            *self.local_workspaces.borrow_mut() = Some(seen);
        }

        std::cell::Ref::map(self.local_workspaces.borrow(), |set| set.as_ref().unwrap())
    }

    /// Registry packages get the island's overrides applied when they're
    /// resolved; workspaces are read straight from their manifests, so the
    /// overrides are applied here. Like uv's override-dependencies, they
    /// replace the requirements of local projects too (for example the range
    /// a path dependency declares).
    fn apply_overrides(&self, locator: &Locator, descriptors: &BTreeMap<Ident, Descriptor>) -> BTreeMap<Ident, Descriptor> {
        let mut resolution
            = crate::resolvers::Resolution::new_empty(locator.clone(), zpm_semver::Version::new());

        resolution.dependencies = descriptors.clone();

        match crate::install::normalize_resolutions(&self.ctx, &resolution) {
            Ok((dependencies, _, _)) => dependencies,
            Err(_) => descriptors.clone(),
        }
    }

    /// Convert a map of dependency descriptors into IslandVersionSets for pubgrub.
    ///
    /// The ranges the solver can pick a candidate for are converted into the
    /// versions they accept (cf `version_set`). The other ones are resolved
    /// on the spot via `resolve_descriptor_or_alias` and injected as exact
    /// singletons.
    fn descriptors_to_deps(&self, descriptors: &BTreeMap<Ident, Descriptor>) -> Result<IslandDependencies, IslandResolutionError> {
        let mut deps = BTreeMap::new();
        let mut non_semver: Vec<(Ident, Descriptor, Vec<String>)> = Vec::new();

        for (ident, descriptor) in descriptors {
            let range
                = EcosystemRange::of(&descriptor.range);

            let extras = range.as_ref()
                .map(|range| range.features())
                .unwrap_or_default();

            if let Some(range) = &range {
                if range.prefers_workspaces() {
                    if let Some(workspace_locator) = self.local_workspace_locator(ident) {
                        insert_dependency_packages(&mut deps, ident, extras, IslandVersionSet::exact_singleton(IslandVersion(workspace_locator)));
                        continue;
                    }
                }

                if let Some(vs) = self.version_set(descriptor)? {
                    // The solver would otherwise report the empty set, which
                    // doesn't tell what the alias asked for
                    if vs == IslandVersionSet::empty() && descriptor.range.is_alias() {
                        return Ok(Dependencies::Unavailable(format!("(no version matches {})", descriptor.to_file_string())));
                    }

                    // The packages of the default ecosystem don't need to
                    // be remembered: that's where the other ones go
                    if range.ecosystem() != EcosystemId::DEFAULT {
                        self.package_ecosystems.borrow_mut().insert(IslandPackageKey::new(ident.clone()), range.ecosystem());
                    }

                    insert_dependency_packages(&mut deps, ident, extras, vs);
                    continue;
                }
            }

            let descriptor = match &range {
                Some(range) => range.without_features(descriptor),
                None => descriptor.clone(),
            };

            non_semver.push((ident.clone(), descriptor, extras));
        }

        if !non_semver.is_empty() {
            // Resolve all non-semver deps in parallel.
            let futures = non_semver.iter().map(|(_, descriptor, _)| {
                crate::resolvers::resolve_descriptor_or_alias(self.ctx.clone(), descriptor.clone())
            });

            let results = self.handle.block_on(
                futures::future::try_join_all(futures)
            ).map_err(IslandResolutionError::from)?;

            for ((ident, _, extras), result) in non_semver.into_iter().zip(results) {
                let locator = result.resolution.locator.clone();

                self.resolution_cache.borrow_mut()
                    .insert(locator.clone(), result.resolution);

                insert_dependency_packages(
                    &mut deps,
                    &ident,
                    extras,
                    IslandVersionSet::exact_singleton(IslandVersion(locator)),
                );
            }
        }

        Ok(Dependencies::Available(deps.into_iter().collect()))
    }

    /// Convert a Resolution's dependencies into IslandVersionSets for pubgrub.
    fn resolution_to_deps(&self, resolution: &Resolution) -> Result<IslandDependencies, IslandResolutionError> {
        self.descriptors_to_deps(&resolution.dependencies)
    }

    /// Fetch the dependencies of a specific package version from the registry.
    /// Also caches the full Resolution for later use in convert_solution.
    fn fetch_dependencies(&self, version: &IslandVersion) -> Result<IslandDependencies, IslandResolutionError> {
        let locator = &version.0;

        // Check resolution cache first — covers non-semver packages resolved
        // lazily in choose_version or resolution_to_deps.
        let cached_resolution = {
            let cache = self.resolution_cache.borrow();
            cache.get(locator).cloned()
        };

        if let Some(resolution) = cached_resolution {
            return self.resolution_to_deps(&resolution);
        }

        let Some(reference) = EcosystemReference::of(locator) else {
            return Ok(Dependencies::Available(Default::default()));
        };

        let resolution = self.handle.block_on(
            reference.resolve_locator(self.ctx, locator)
        ).map_err(IslandResolutionError::from)?.resolution;

        // Cache the full resolution for convert_solution
        self.resolution_cache.borrow_mut()
            .insert(locator.clone(), resolution.clone());

        self.resolution_to_deps(&resolution)
    }

    fn fetch_extra_dependencies(&self, version: &IslandVersion, extra: &str) -> Result<IslandDependencies, IslandResolutionError> {
        let locator = &version.0;
        let cache_key = (locator.clone(), extra.to_string());

        let cached_resolution = {
            let cache = self.extra_resolution_cache.borrow();
            cache.get(&cache_key).cloned()
        };

        if let Some(resolution) = cached_resolution {
            return self.resolution_to_deps(&resolution);
        }

        let Some(reference) = EcosystemReference::of(locator) else {
            return Ok(Dependencies::Available(Default::default()));
        };

        let result = self.handle.block_on(
            reference.resolve_feature(self.ctx, locator, extra)
        ).map_err(IslandResolutionError::from)?;

        let Some(resolution) = result.map(|result| result.resolution) else {
            return Ok(Dependencies::Available(Default::default()));
        };

        self.extra_resolution_cache.borrow_mut()
            .insert(cache_key, resolution.clone());

        self.resolution_to_deps(&resolution)
    }
}

fn insert_dependency_packages(
    deps: &mut BTreeMap<IslandPackage, IslandVersionSet>,
    ident: &Ident,
    extras: Vec<String>,
    version_set: IslandVersionSet,
) {
    let key
        = IslandPackageKey::new(ident.clone());

    if extras.is_empty() {
        deps.insert(IslandPackage::Named(key), version_set);
    } else {
        for extra in extras {
            deps.insert(
                IslandPackage::ExtraProxy {
                    key: key.clone(),
                    extra,
                },
                version_set.clone(),
            );
        }
    }
}

impl DependencyProvider for IslandDependencyProvider<'_> {
    type P = IslandPackage;
    type V = IslandVersion;
    type VS = IslandVersionSet;
    type Priority = IslandPriority;
    type M = String;
    type Err = IslandResolutionError;

    fn prioritize(
        &self,
        package: &IslandPackage,
        range: &IslandVersionSet,
        stats: &PackageResolutionStatistics,
    ) -> IslandPriority {
        let Some(key) = package.key() else {
            return IslandPriority::Locked(Reverse(0));
        };

        // Assign a stable discovery index (first time we see this package).
        let discovery_idx = {
            let mut order = self.discovery_order.borrow_mut();
            let len = order.len();
            *order.entry(key.clone()).or_insert_with(|| {
                let idx = self.discovery_counter.get();
                self.discovery_counter.set(idx + 1);
                let _ = len; // suppress unused
                idx
            })
        };

        if self.locked_versions.contains_key(key) {
            return IslandPriority::Locked(Reverse(discovery_idx));
        }

        // Detect singleton constraints: exact non-semver (OneOf with one
        // element) or a semver range that matches exactly one version.
        let is_singleton = match range {
            IslandVersionSet::Exact(ExactSet::OneOf(vs)) => vs.len() == 1,
            IslandVersionSet::Semver(r) => r.as_singleton().is_some(),
            IslandVersionSet::Pypi(r) => r.as_singleton().is_some(),
            _ => false,
        };

        if is_singleton {
            return IslandPriority::Singleton(Reverse(discovery_idx));
        }

        // Promote packages involved in conflicts so they are resolved
        // earlier on subsequent passes, pruning the search space faster.
        if stats.conflict_count() > 0 {
            return IslandPriority::Conflict(Reverse(discovery_idx));
        }

        IslandPriority::Unspecified(Reverse(discovery_idx))
    }

    fn choose_version(
        &self,
        package: &IslandPackage,
        range: &IslandVersionSet,
    ) -> Result<Option<IslandVersion>, IslandResolutionError> {
        let key = match package {
            IslandPackage::Root => {
                let root_locator = Locator::new(
                    Ident::default(),
                    zpm_primitives::ShorthandReference {
                        version: zpm_semver::Version::default(),
                    }.into(),
                );
                let root_version = IslandVersion(root_locator);
                if range.contains(&root_version) {
                    return Ok(Some(root_version));
                }
                return Ok(None);
            }
            IslandPackage::Named(key)
            | IslandPackage::ExtraProxy { key, .. }
            | IslandPackage::ExtraFeature { key, .. } => key,
        };

        let ident
            = &key.ident;

        // Exact singletons (workspace packages, non-semver deps from
        // descriptors_to_deps) have exactly one possible version — return it directly.
        if let IslandVersionSet::Exact(crate::island_types::ExactSet::OneOf(vs)) = range {
            if vs.len() == 1 {
                return Ok(Some(vs[0].clone()));
            }
        }

        // Check locked version first; constraints added since it got locked
        // (uv's constraint-dependencies) may exclude it
        if let Some(locked_locator) = self.locked_versions.get(key) {
            let iv = IslandVersion(locked_locator.clone());
            if range.contains(&iv) && self.satisfies_constraints(&iv) {
                return Ok(Some(iv));
            }
        }

        let ecosystem
            = self.package_ecosystem(key, range);

        // The aliases already come with their candidates, which the registry
        // doesn't have under their name (cf `version_set`)
        if let IslandVersionSet::Exact(ExactSet::OneOf(candidates)) = range {
            return Ok(ecosystem.pick(candidates, range).cloned());
        }

        // Fetch the candidates of the registry and pick the preferred one
        // amongst those satisfying the range.
        let candidates
            = self.fetch_candidates(ecosystem, ident)?;

        Ok(ecosystem.pick(&candidates, range).cloned())
    }

    fn get_dependencies(
        &self,
        package: &IslandPackage,
        version: &IslandVersion,
    ) -> Result<IslandDependencies, IslandResolutionError> {
        let ident = match package {
            IslandPackage::Root => {
                let deps: pubgrub::DependencyConstraints<IslandPackage, IslandVersionSet> = self.root_deps.clone()
                    .into_iter()
                    .collect();
                return Ok(Dependencies::Available(deps));
            }
            IslandPackage::Named(key) => &key.ident,

            IslandPackage::ExtraProxy { key, extra } => {
                let deps = BTreeMap::from([
                    (
                        IslandPackage::Named(key.clone()),
                        <IslandVersionSet as VersionSet>::singleton(version.clone()),
                    ),
                    (
                        IslandPackage::ExtraFeature {
                            key: key.clone(),
                            extra: extra.clone(),
                        },
                        <IslandVersionSet as VersionSet>::singleton(version.clone()),
                    ),
                ]);

                return Ok(Dependencies::Available(deps.into_iter().collect()));
            }

            IslandPackage::ExtraFeature { extra, .. } => {
                return self.fetch_extra_dependencies(version, extra);
            }
        };

        // Workspace packages: return their manifest dependencies
        if let Some(ws_deps) = self.workspace_deps.get(ident) {
            return self.descriptors_to_deps(&self.apply_overrides(&version.0, ws_deps));
        }

        // Workspaces from other trees (path dependencies between Python
        // projects) only contribute their regular dependencies, never their
        // devDependencies - same as uv's editable path dependencies. The
        // islands linked with Node.js leave them to their own tree (cf
        // `InstallContext::leaf_workspaces`).
        if version.0.reference.is_workspace_reference() {
            if self.ctx.leaf_workspaces.contains(ident) {
                return Ok(Dependencies::Available(Default::default()));
            }

            if let Some(project) = self.ctx.project {
                if let Ok(workspace) = project.workspace_by_ident(ident) {
                    return self.descriptors_to_deps(&self.apply_overrides(&version.0, &workspace.manifest.remote.dependencies));
                }
            }
        }

        // Fetch the package manifest and extract its dependencies
        self.fetch_dependencies(version)
    }
}
