use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::rc::Rc;

use pubgrub::{DependencyProvider, Dependencies, PackageResolutionStatistics, VersionSet};
use zpm_primitives::{Descriptor, EcosystemName, Ident, Locator, WorkspaceIdentReference};

use crate::error::Error;
use crate::install::InstallContext;
use crate::ecosystems::{EcosystemExt, EcosystemRange, EcosystemReference, Requirement, Requirements};
use crate::island_types::{ExactSet, IslandPackage, IslandPackageKey, IslandSlot, IslandVersion, IslandVersionSet, SlotChoice};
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

/// What the previous lockfile resolved the packages of an island to. The
/// solver sticks to it as long as it can.
#[derive(Clone, Debug, Default)]
pub struct LockedVersions {
    pub packages: BTreeMap<IslandPackageKey, Locator>,

    /// The slot each range used.
    pub slots: BTreeMap<SlotChoice, IslandSlot>,
}

impl LockedVersions {
    /// Locks a package, in the slot of its version. Returns the key it's
    /// locked under.
    pub fn lock(&mut self, locator: &Locator) -> IslandPackageKey {
        let key = IslandPackageKey {
            ident: locator.ident.clone(),
            slot: EcosystemName::of_dependent(locator).slot(&IslandVersion(locator.clone())),
        };

        self.packages.entry(key.clone())
            .or_insert_with(|| locator.clone());

        key
    }
}

/// The pubgrub DependencyProvider for island resolution.
pub struct IslandDependencyProvider<'a> {
    pub island_id: String,
    pub locked_versions: LockedVersions,
    pub enforced_resolutions: BTreeMap<Descriptor, Option<Locator>>,
    pub handle: tokio::runtime::Handle,
    /// The root dependencies: one entry per workspace as an exact singleton.
    pub root_deps: BTreeMap<IslandPackage, IslandVersionSet>,
    /// Install context for resolving versions and dependencies from the registry.
    pub ctx: &'a InstallContext<'a>,
    /// Each workspace's manifest dependencies (regular + optionally dev),
    /// with the rules of the project applied to them.
    pub workspace_deps: BTreeMap<Ident, BTreeMap<Ident, Descriptor>>,
    /// What the workspaces whose dependencies have more to them than a
    /// package and its versions require instead.
    pub workspace_requirements: BTreeMap<Ident, (EcosystemName, Vec<Requirement>)>,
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
    discovery_order: RefCell<BTreeMap<IslandPackage, usize>>,
    /// Packages required through the ranges of a dedicated ecosystem
    /// (`pypi:`); their candidates come from its registry rather than from
    /// the one of the default ecosystem.
    package_ecosystems: RefCell<BTreeMap<IslandPackageKey, EcosystemName>>,
    /// The versions accepted by the ranges spanning several slots, and the
    /// ecosystem they're from.
    slot_ranges: RefCell<BTreeMap<SlotChoice, (EcosystemName, IslandVersionSet)>>,
    /// Memoized candidates, by ecosystem and package (preferred first). The
    /// slot is the one of `Ecosystem::candidates_slot`.
    candidates: RefCell<BTreeMap<(EcosystemName, IslandPackageKey), Rc<Vec<IslandVersion>>>>,

    /// Why the packages that don't exist have no candidates
    pub missing_packages: RefCell<BTreeMap<Ident, String>>,

    /// Memoized `local_workspaces()`
    local_workspaces: RefCell<Option<BTreeSet<Ident>>>,
}

impl<'a> IslandDependencyProvider<'a> {
    pub fn new(
        island_id: String,
        locked_versions: LockedVersions,
        enforced_resolutions: BTreeMap<Descriptor, Option<Locator>>,
        handle: tokio::runtime::Handle,
        root_deps: BTreeMap<IslandPackage, IslandVersionSet>,
        ctx: &'a InstallContext<'a>,
        workspace_deps: BTreeMap<Ident, BTreeMap<Ident, Descriptor>>,
        workspace_requirements: BTreeMap<Ident, (EcosystemName, Vec<Requirement>)>,
    ) -> Self {
        Self {
            island_id,
            locked_versions,
            enforced_resolutions,
            handle,
            root_deps,
            ctx,
            workspace_deps,
            workspace_requirements,
            slot_ranges: RefCell::new(BTreeMap::new()),
            resolution_cache: RefCell::new(BTreeMap::new()),
            extra_resolution_cache: RefCell::new(BTreeMap::new()),
            discovery_counter: Cell::new(0),
            discovery_order: RefCell::new(BTreeMap::new()),
            package_ecosystems: RefCell::new(BTreeMap::new()),
            candidates: RefCell::new(BTreeMap::new()),
            missing_packages: RefCell::new(BTreeMap::new()),
            local_workspaces: RefCell::new(None),
        }
    }

    /// The ecosystem the candidates of a package come from.
    fn package_ecosystem(&self, key: &IslandPackageKey, range: &IslandVersionSet) -> EcosystemName {
        EcosystemName::of_version_set(range)
            .or_else(|| self.package_ecosystems.borrow().get(key).copied())
            .unwrap_or(EcosystemName::DEFAULT)
    }

    /// Whether the version satisfies the constraints the island puts on
    /// the package (they only exist for the packages of a registry).
    fn satisfies_constraints(&self, ident: &Ident, version: &IslandVersion) -> bool {
        EcosystemReference::of(&version.0)
            .map_or(true, |reference| reference.accepts(self.ctx, ident))
    }

    fn candidates_key(ecosystem: EcosystemName, key: &IslandPackageKey) -> (EcosystemName, IslandPackageKey) {
        (ecosystem, IslandPackageKey {
            ident: key.ident.clone(),
            slot: ecosystem.candidates_slot(&key.slot),
        })
    }

    /// The versions the registry of an ecosystem has for a package, the
    /// preferred ones first.
    fn fetch_candidates(&self, ecosystem: EcosystemName, key: &IslandPackageKey) -> Result<Rc<Vec<IslandVersion>>, IslandResolutionError> {
        let cache_key
            = Self::candidates_key(ecosystem, key);

        if let Some(candidates) = self.candidates.borrow().get(&cache_key) {
            return Ok(candidates.clone());
        }

        let candidates = match self.handle.block_on(ecosystem.candidates(self.ctx, &cache_key.1)) {
            Ok(candidates) => candidates,

            // Only the versions that need it can't be used, and there may be
            // others; the reason is for when there aren't
            Err(err) if ecosystem.is_missing_package(&err) => {
                self.missing_packages.borrow_mut()
                    .insert(key.ident.clone(), err.to_string());

                Vec::new()
            },

            Err(err) => return Err(err.into()),
        };

        let candidates
            = Rc::new(candidates);

        self.candidates.borrow_mut()
            .insert(cache_key, candidates.clone());

        Ok(candidates)
    }

    /// Get the candidates of several packages at once, for the solver not to
    /// wait on them one after the other. The errors are left for `choose_version`.
    fn prefetch_candidates(&self, packages: impl Iterator<Item = (EcosystemName, IslandPackageKey)>) {
        let missing = packages
            .map(|(ecosystem, key)| Self::candidates_key(ecosystem, &key))
            .filter(|cache_key| !self.candidates.borrow().contains_key(cache_key))
            .collect::<BTreeSet<_>>();

        if missing.len() < 2 {
            return;
        }

        let fetched = self.handle.block_on(futures::future::join_all(missing.into_iter().map(|(ecosystem, key)| async move {
            let candidates
                = ecosystem.candidates(self.ctx, &key).await;

            ((ecosystem, key), candidates)
        })));

        for (cache_key, candidates) in fetched {
            if let Ok(candidates) = candidates {
                self.candidates.borrow_mut()
                    .insert(cache_key, Rc::new(candidates));
            }
        }
    }

    /// Convert what a package requires into the packages of the solver. The
    /// features are packages of their own, whose version is the one of the
    /// package they're a feature of.
    fn requirements_to_deps(&self, ecosystem: EcosystemName, key: &IslandPackageKey, version: &IslandVersion, requirements: Vec<Requirement>) -> BTreeMap<IslandPackage, IslandVersionSet> {
        let mut deps
            = BTreeMap::new();

        // The candidates of the locked packages most likely aren't needed
        let mut unlocked
            = Vec::new();

        for requirement in requirements {
            match requirement {
                Requirement::Package {ident, versions, slot: Some(slot), features, ..} => {
                    let key
                        = IslandPackageKey {ident, slot};

                    self.package_ecosystems.borrow_mut()
                        .insert(key.clone(), ecosystem);

                    for extra in features {
                        restrict_dependency(&mut deps, IslandPackage::ExtraFeature {key: key.clone(), extra}, versions.clone());
                    }

                    if !self.locked_versions.packages.contains_key(&key) {
                        unlocked.push((ecosystem, key.clone()));
                    }

                    restrict_dependency(&mut deps, IslandPackage::Named(key), versions);
                },

                Requirement::Package {ident, range, versions, slot: None, features} => {
                    let choice
                        = SlotChoice {ident: ident.clone(), range};

                    self.slot_ranges.borrow_mut()
                        .insert(choice.clone(), (ecosystem, versions));

                    for feature in features {
                        restrict_dependency(&mut deps, IslandPackage::SlotChoiceFeature {choice: choice.clone(), feature}, IslandVersionSet::full());
                    }

                    if !self.locked_versions.slots.contains_key(&choice) {
                        unlocked.push((ecosystem, IslandPackageKey::new(ident)));
                    }

                    restrict_dependency(&mut deps, IslandPackage::SlotChoice(choice), IslandVersionSet::full());
                },

                Requirement::Workspace(ident) => {
                    let locator
                        = Locator::new(ident.clone(), WorkspaceIdentReference {ident: ident.clone()}.into());

                    restrict_dependency(&mut deps, IslandPackage::Named(IslandPackageKey::new(ident)), IslandVersionSet::exact_singleton(IslandVersion(locator)));
                },

                Requirement::OwnFeature(extra) => {
                    restrict_dependency(&mut deps, IslandPackage::ExtraFeature {key: key.clone(), extra}, <IslandVersionSet as VersionSet>::singleton(version.clone()));
                },

                Requirement::Exclusive(name) => {
                    restrict_dependency(&mut deps, IslandPackage::Exclusive(name), IslandVersionSet::exact_singleton(ecosystem.exclusive_version(version)));
                },
            }
        }

        self.prefetch_candidates(unlocked.into_iter());

        deps
    }

    /// The versions standing for the slots a range can use, the preferred
    /// ones first: the one it was locked to, then those of the other
    /// locked packages, then in the order of the candidates.
    fn choose_slot(&self, choice: &SlotChoice, range: &IslandVersionSet) -> Result<Option<IslandVersion>, IslandResolutionError> {
        let (ecosystem, versions)
            = self.slot_ranges.borrow()[choice].clone();

        let is_accepted = |slot: &IslandSlot| ecosystem.slot_version(&choice.ident, slot)
            .filter(|slot_version| range.contains(slot_version));

        let locked_slot = self.locked_versions.slots.get(choice)
            .and_then(|slot| {
                let key = IslandPackageKey {
                    ident: choice.ident.clone(),
                    slot: slot.clone(),
                };

                Some((slot, self.locked_versions.packages.get(&key)?))
            });

        let mut locked_packages = self.locked_versions.packages.iter()
            .filter(|(key, _)| key.ident == choice.ident && !key.slot.0.is_empty())
            .map(|(key, locator)| (&key.slot, locator))
            .collect::<Vec<_>>();

        locked_packages.sort_by_cached_key(|(slot, _)| Reverse(ecosystem.slot_key(slot)));

        // As for the other packages, the constraints added since may have
        // excluded what was locked
        for (slot, locator) in locked_slot.into_iter().chain(locked_packages) {
            let locked_version
                = IslandVersion(locator.clone());

            if versions.contains(&locked_version) && self.satisfies_constraints(&choice.ident, &locked_version) {
                if let Some(slot_version) = is_accepted(slot) {
                    return Ok(Some(slot_version));
                }
            }
        }

        let candidates
            = self.fetch_candidates(ecosystem, &IslandPackageKey::new(choice.ident.clone()))?;

        Ok(candidates.iter()
            .filter(|candidate| versions.contains(candidate))
            .find_map(|candidate| is_accepted(&ecosystem.slot(candidate))))
    }

    /// What a range spanning several slots requires once it's settled on
    /// one of them.
    fn slot_choice_deps(&self, choice: &SlotChoice, version: &IslandVersion, feature: Option<&str>) -> BTreeMap<IslandPackage, IslandVersionSet> {
        let (ecosystem, versions)
            = self.slot_ranges.borrow()[choice].clone();

        let key = IslandPackageKey {
            ident: choice.ident.clone(),
            slot: ecosystem.slot(version),
        };

        self.package_ecosystems.borrow_mut()
            .insert(key.clone(), ecosystem);

        match feature {
            None => BTreeMap::from([
                (IslandPackage::Named(key), versions),
            ]),

            Some(feature) => BTreeMap::from([
                (IslandPackage::SlotChoice(choice.clone()), <IslandVersionSet as VersionSet>::singleton(version.clone())),
                (IslandPackage::ExtraFeature {key, extra: feature.to_string()}, versions),
            ]),
        }
    }

    /// What a package or one of its features requires, for the ecosystems
    /// where it's more than the dependencies its resolution lists (cf
    /// `Ecosystem::requirements`). None if it isn't, which is always the
    /// case of the packages without a slot: they're those of the other
    /// ecosystems, and the workspaces.
    fn fetch_requirements(&self, key: &IslandPackageKey, version: &IslandVersion, feature: Option<&str>) -> Result<Option<Dependencies<IslandPackage, IslandVersionSet, String>>, IslandResolutionError> {
        if key.slot.0.is_empty() {
            return Ok(None);
        }

        let Some(reference) = EcosystemReference::of(&version.0) else {
            return Ok(None);
        };

        let requirements = self.handle.block_on(reference.requirements(self.ctx, feature))
            .map_err(IslandResolutionError::from)?;

        let requirements = match requirements {
            Requirements::AsResolved => return Ok(None),
            Requirements::Unavailable(reason) => return Ok(Some(Dependencies::Unavailable(format!("({})", reason)))),
            Requirements::Known(requirements) => requirements,
        };

        let mut deps
            = self.requirements_to_deps(reference.ecosystem(), key, version, requirements);

        if feature.is_some() {
            restrict_dependency(&mut deps, IslandPackage::Named(key.clone()), <IslandVersionSet as VersionSet>::singleton(version.clone()));
        }

        Ok(Some(available_dependencies(deps)))
    }

    /// Convert a map of dependency descriptors into IslandVersionSets for pubgrub.
    ///
    /// Semver ranges are converted directly. Non-semver ranges are resolved
    /// on the spot via `resolve_descriptor` and injected as exact singletons.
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
    fn local_workspaces(&self) -> std::cell::Ref<'_, BTreeSet<Ident>> {
        if self.local_workspaces.borrow().is_none() {
            let mut seen
                = BTreeSet::new();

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
                    // What's wrong with them is reported once the solver
                    // gets their dependencies
                    None => self.ctx.project
                        .and_then(|project| project.workspace_by_ident(&ident).ok())
                        .and_then(|workspace| workspace.manifest.foreign_dependencies(self.ctx, workspace).ok())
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

    fn descriptors_to_deps(&self, descriptors: &BTreeMap<Ident, Descriptor>) -> Result<BTreeMap<IslandPackage, IslandVersionSet>, IslandResolutionError> {
        let mut deps = BTreeMap::new();
        let mut non_semver: Vec<(Ident, Descriptor, Vec<String>)> = Vec::new();

        for (ident, descriptor) in descriptors {
            let range
                = EcosystemRange::of(&descriptor.range);

            let extras = range.as_ref()
                .map(|range| range.features())
                .unwrap_or_default();

            // What the crates require goes through `Ecosystem::requirements`
            // instead, with their features and their slots
            if range.as_ref().is_some_and(|range| range.ecosystem() == EcosystemName::Cargo) {
                return Err(Error::CrateDependencyOfPackage(descriptor.clone()).into());
            }

            if let Some(range) = &range {
                if range.prefers_workspaces() {
                    if let Some(workspace_locator) = self.local_workspace_locator(ident) {
                        insert_dependency_packages(&mut deps, ident, extras, IslandVersionSet::exact_singleton(IslandVersion(workspace_locator)));
                        continue;
                    }
                }

                if let Some(vs) = range.version_set() {
                    // The packages of the default ecosystem don't need to
                    // be remembered: that's where the other ones go
                    if range.ecosystem() != EcosystemName::DEFAULT {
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

        Ok(deps)
    }

    /// Convert a Resolution's dependencies into IslandVersionSets for pubgrub.
    fn resolution_to_deps(&self, resolution: &Resolution) -> Result<BTreeMap<IslandPackage, IslandVersionSet>, IslandResolutionError> {
        self.descriptors_to_deps(&resolution.dependencies)
    }

    /// Fetch the dependencies of a specific package version from the registry.
    /// Also caches the full Resolution for later use in convert_solution.
    fn fetch_dependencies(&self, version: &IslandVersion) -> Result<BTreeMap<IslandPackage, IslandVersionSet>, IslandResolutionError> {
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
            return Ok(BTreeMap::new());
        };

        let resolution = self.handle.block_on(
            reference.resolve_locator(self.ctx, locator)
        ).map_err(IslandResolutionError::from)?.resolution;

        // Cache the full resolution for convert_solution
        self.resolution_cache.borrow_mut()
            .insert(locator.clone(), resolution.clone());

        self.resolution_to_deps(&resolution)
    }

    fn fetch_extra_dependencies(&self, version: &IslandVersion, extra: &str) -> Result<BTreeMap<IslandPackage, IslandVersionSet>, IslandResolutionError> {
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
            return Ok(BTreeMap::new());
        };

        let result = self.handle.block_on(
            reference.resolve_feature(self.ctx, locator, extra)
        ).map_err(IslandResolutionError::from)?;

        let Some(resolution) = result.map(|result| result.resolution) else {
            return Ok(BTreeMap::new());
        };

        self.extra_resolution_cache.borrow_mut()
            .insert(cache_key, resolution.clone());

        self.resolution_to_deps(&resolution)
    }
}

/// Adds a dependency to those of a package, which may already have one on
/// the same package.
fn restrict_dependency(deps: &mut BTreeMap<IslandPackage, IslandVersionSet>, package: IslandPackage, versions: IslandVersionSet) {
    let versions = match deps.get(&package) {
        Some(existing) => existing.intersection(&versions),
        None => versions,
    };

    deps.insert(package, versions);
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

fn available_dependencies(deps: BTreeMap<IslandPackage, IslandVersionSet>) -> Dependencies<IslandPackage, IslandVersionSet, String> {
    Dependencies::Available(deps.into_iter().collect())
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
        if matches!(package, IslandPackage::Root | IslandPackage::Exclusive(_)) {
            return IslandPriority::Locked(Reverse(0));
        }

        let package_without_feature
            = package.without_feature();

        // Assign a stable discovery index (first time we see this package).
        let discovery_idx = {
            let mut order = self.discovery_order.borrow_mut();
            *order.entry(package_without_feature.clone()).or_insert_with(|| {
                let idx = self.discovery_counter.get();
                self.discovery_counter.set(idx + 1);
                idx
            })
        };

        // The version of a package is chosen before looking at what its
        // features need, for them not to choose one on their own
        let discovery_idx
            = 2 * discovery_idx + usize::from(*package != package_without_feature);

        let is_locked = match &package_without_feature {
            IslandPackage::SlotChoice(choice) => self.locked_versions.slots.contains_key(choice),
            package => package.key().is_some_and(|key| self.locked_versions.packages.contains_key(key)),
        };

        if is_locked {
            return IslandPriority::Locked(Reverse(discovery_idx));
        }

        // Detect singleton constraints: exact non-semver (OneOf with one
        // element) or a semver range that matches exactly one version.
        let is_singleton = match range {
            IslandVersionSet::Exact(ExactSet::OneOf(vs)) => vs.len() == 1,
            IslandVersionSet::Semver(r) => r.as_singleton().is_some(),
            IslandVersionSet::Pypi(r) => r.as_singleton().is_some(),
            IslandVersionSet::Cargo(r) => r.as_singleton().is_some(),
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

            IslandPackage::SlotChoice(choice)
            | IslandPackage::SlotChoiceFeature { choice, .. } => {
                return self.choose_slot(choice, range);
            }

            // Only the packages having it ask for it, and each of them
            // wants to be the one
            IslandPackage::Exclusive(_) => {
                return Ok(match range {
                    IslandVersionSet::Exact(ExactSet::OneOf(vs)) => vs.first().cloned(),
                    _ => None,
                });
            }
        };

        let ident
            = &key.ident;

        // Exact singletons (workspace packages, non-semver deps from
        // descriptors_to_deps) have exactly one possible version — return it directly.
        if let IslandVersionSet::Exact(ExactSet::OneOf(vs)) = range {
            if vs.len() == 1 {
                return Ok(Some(vs[0].clone()));
            }
        }

        // Check locked version first; constraints added since it got locked
        // (uv's constraint-dependencies) may exclude it
        if let Some(locked_locator) = self.locked_versions.packages.get(key) {
            let iv = IslandVersion(locked_locator.clone());
            if range.contains(&iv) && self.satisfies_constraints(ident, &iv) {
                return Ok(Some(iv));
            }
        }

        // Fetch the candidates of the registry and pick the preferred one
        // amongst those satisfying the range.
        let ecosystem
            = self.package_ecosystem(key, range);

        let candidates
            = self.fetch_candidates(ecosystem, key)?;

        // The packages of the other slots aren't this one
        if !key.slot.0.is_empty() {
            let slot_candidates = candidates.iter()
                .filter(|candidate| ecosystem.slot(candidate) == key.slot)
                .cloned()
                .collect::<Vec<_>>();

            return Ok(ecosystem.pick(&slot_candidates, range).cloned());
        }

        Ok(ecosystem.pick(&candidates, range).cloned())
    }

    fn get_dependencies(
        &self,
        package: &IslandPackage,
        version: &IslandVersion,
    ) -> Result<Dependencies<IslandPackage, IslandVersionSet, String>, IslandResolutionError> {
        let key = match package {
            IslandPackage::Root => {
                let deps: pubgrub::DependencyConstraints<IslandPackage, IslandVersionSet> = self.root_deps.clone()
                    .into_iter()
                    .collect();
                return Ok(Dependencies::Available(deps));
            }
            IslandPackage::Named(key) => key,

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

            IslandPackage::ExtraFeature { key, extra } => {
                if let Some(dependencies) = self.fetch_requirements(key, version, Some(extra))? {
                    return Ok(dependencies);
                }

                let deps = self.fetch_extra_dependencies(version, extra)?;
                return Ok(Dependencies::Available(deps.into_iter().collect()));
            }

            IslandPackage::SlotChoice(choice) => {
                return Ok(available_dependencies(self.slot_choice_deps(choice, version, None)));
            }

            IslandPackage::SlotChoiceFeature { choice, feature } => {
                return Ok(available_dependencies(self.slot_choice_deps(choice, version, Some(feature))));
            }

            IslandPackage::Exclusive(_) => {
                return Ok(available_dependencies(BTreeMap::new()));
            }
        };

        let ident
            = &key.ident;

        if version.0.reference.is_workspace_reference() {
            if let Some((ecosystem, requirements)) = self.workspace_requirements.get(ident) {
                let deps = self.requirements_to_deps(*ecosystem, key, version, requirements.clone());
                return Ok(available_dependencies(deps));
            }
        }

        if let Some(dependencies) = self.fetch_requirements(key, version, None)? {
            return Ok(dependencies);
        }

        // Workspace packages: return their manifest dependencies
        if let Some(ws_deps) = self.workspace_deps.get(ident) {
            let deps = self.descriptors_to_deps(ws_deps)?;
            return Ok(Dependencies::Available(deps.into_iter().collect()));
        }

        // Workspaces from other trees (path dependencies between Python
        // projects) only contribute their regular dependencies, never their
        // devDependencies - same as uv's editable path dependencies. The
        // islands linked with Node.js leave them to their own tree (cf
        // `InstallContext::leaf_workspaces`).
        if version.0.reference.is_workspace_reference() {
            if let Some(project) = self.ctx.project {
                if let Ok(workspace) = project.workspace_by_ident(ident) {
                    let deps = self.descriptors_to_deps(&workspace.manifest.foreign_dependencies(self.ctx, workspace)?)?;
                    return Ok(Dependencies::Available(deps.into_iter().collect()));
                }
            }
        }

        // Fetch the package manifest and extract its dependencies
        let deps = self.fetch_dependencies(version)?;

        Ok(Dependencies::Available(deps.into_iter().collect()))
    }
}
