//! What sets the packages of an ecosystem (npm, PyPI) apart: which ranges
//! ask for them, which versions a range accepts, which candidates their
//! registry has and which one to try first, and what a given version
//! depends on.
//!
//! Each ecosystem implements the `Ecosystem` trait, with its own types for
//! the ranges and the references it understands, and for the settings its
//! resolutions depend on. The rest of the codebase doesn't name the
//! ecosystems: it goes through the enums of this module, which have one
//! variant per ecosystem and forward to its implementation. Adding an
//! ecosystem starts with `ecosystem_ids` and `EcosystemInputs`; the
//! compiler then points at everything else that has to know about it.

use std::{borrow::Cow, collections::BTreeSet};

use pubgrub::VersionSet;
use zpm_primitives::{Descriptor, EcosystemName, Ident, Locator, QualifiedRange, Range, Reference};
use zpm_utils::{FromFileString, ToFileString, impl_file_string_from_str};

use crate::{
    error::Error,
    install::{FetchResult, InstallContext, ResolutionResult},
    island::ResolvedIsland,
    island_types::{IslandPackageKey, IslandSlot, IslandVersion, IslandVersionSet, SlotChoice},
    project::Project,
    resolvers::Resolution,
};

pub mod cargo;
pub mod npm;
pub mod pypi;

use cargo::CargoEcosystem;
use npm::NpmEcosystem;
use pypi::PypiEcosystem;

/// Something a package can't be installed without.
#[derive(Clone, Debug)]
pub enum Requirement {
    /// Another package, in one of the given versions and with the given
    /// features.
    Package {
        ident: Ident,

        /// The range as the package writes it, in the syntax of the
        /// ecosystem.
        range: String,

        versions: IslandVersionSet,

        /// The slot the versions are all in; none if there are several.
        slot: Option<IslandSlot>,

        features: BTreeSet<String>,
    },

    Workspace(Ident),

    /// Another feature of the package itself.
    OwnFeature(String),

    /// Being the only package of the island to have something.
    Exclusive(String),
}

/// The package of the solution a dependency asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DependencySlot {
    Package(IslandPackageKey),

    /// The one of the slot the solver picked for the range, which spans
    /// several of them.
    Choice(SlotChoice),
}

/// What the solver found out about a package of its solution.
#[derive(Clone, Debug, Default)]
pub struct SolvedPackage {
    /// The features its dependents enable.
    pub features: BTreeSet<String>,

    /// What it resolved to, and what its features add to it, when that's
    /// what the solver got its dependencies from (cf
    /// `Requirements::AsResolved`).
    pub resolution: Option<Resolution>,
    pub feature_resolutions: Vec<Resolution>,
}

impl SolvedPackage {
    /// The resolution of the package along with the dependencies of its
    /// features.
    pub fn into_resolution(self, solved_locator: &SolvedLocator) -> Result<Resolution, Error> {
        let mut resolution = self.resolution
            .unwrap_or_else(|| Resolution::new_empty(solved_locator.locator.clone(), solved_locator.version.clone()));

        resolution.locator = solved_locator.locator.clone();

        for feature_resolution in self.feature_resolutions {
            for (ident, descriptor) in feature_resolution.dependencies {
                match resolution.dependencies.get_mut(&ident) {
                    Some(existing) => crate::resolvers::pypi::merge_dependency_descriptor(existing, descriptor)?,
                    None => {resolution.dependencies.insert(ident, descriptor);},
                }
            }
        }

        Ok(resolution)
    }
}

/// How a package of the solution is recorded.
#[derive(Clone, Debug)]
pub struct SolvedLocator {
    pub locator: Locator,

    pub descriptor: Option<Descriptor>,

    /// Its version, if nothing resolved it.
    pub version: zpm_semver::Version,
}

impl SolvedLocator {
    /// The package as it is, standing for the range of its reference.
    pub fn as_is(locator: &Locator) -> Self {
        let range = Range::from_file_string(&locator.reference.to_file_string())
            .unwrap_or_else(|_| zpm_primitives::AnonymousSemverRange {range: zpm_semver::Range::any()}.into());

        SolvedLocator {
            locator: locator.clone(),
            descriptor: Some(Descriptor::new(locator.ident.clone(), range)),
            version: zpm_semver::Version::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Requirements {
    /// The dependencies the package resolves to, one version of each.
    AsResolved,

    Known(Vec<Requirement>),

    /// The package can't be used, for the given reason.
    Unavailable(String),
}

// The trait is only called on the types of this module, never on a type
// parameter, which is what lets the compiler tell whether the futures can
// be sent across threads
#[allow(async_fn_in_trait)]
pub trait Ecosystem {
    const ID: EcosystemName;

    /// The ranges asking for a package of the ecosystem.
    type Range<'a>;

    /// A version of a package, as the registry of the ecosystem serves it.
    type Reference: Clone;

    /// What resolving the packages of the ecosystem depends on, besides
    /// the dependencies themselves and the settings of the project.
    type Inputs: Clone + Default + std::fmt::Debug;

    /// The inputs an island resolves its packages with, given those of
    /// the project.
    fn island_inputs(_project: &Project, inputs: &Self::Inputs, _island: &ResolvedIsland) -> Self::Inputs {
        inputs.clone()
    }

    /// Everything the solver gets from the inputs and from the settings
    /// of the project, for the hashes that must change when the packages
    /// an island resolves to may.
    fn fingerprint(_project: Option<&Project>, _inputs: &Self::Inputs) -> Vec<String> {
        Vec::new()
    }

    /// The name the packages of the ecosystem know this one by.
    fn canonicalize_ident(ident: &Ident) -> Ident {
        ident.clone()
    }

    /// The range a dependency has when it's declared without a protocol by
    /// a manifest of the ecosystem, or the reason why it can't be one.
    fn qualify_range(range: &BareRange<'_>) -> Result<Range, String>;

    /// The same range without its protocol, if it's one that a manifest of
    /// the ecosystem can declare that way.
    fn unqualify_range(range: &Range) -> Option<Range>;

    /// Whether a package of the ecosystem can come from where the range says
    /// (cf `Range::is_location`), or the reason why it can't.
    fn accepts_location(_range: &Range) -> Result<(), String> {
        Ok(())
    }

    /// The range, if it asks for a package of the ecosystem.
    fn range(range: &Range) -> Option<Self::Range<'_>>;

    /// The reference of the package, if the registry of the ecosystem
    /// serves it.
    fn reference(locator: &Locator) -> Option<Cow<'_, Self::Reference>>;

    /// The features of the package the dependency asks for (PyPI's
    /// extras). The solver gives each of them its own dependencies.
    fn features(_range: &Self::Range<'_>) -> Vec<String> {
        Vec::new()
    }

    /// The same dependency, on the package alone.
    fn without_features(descriptor: &Descriptor, _range: &Self::Range<'_>) -> Descriptor {
        descriptor.clone()
    }

    /// Whether a dependency written with this range is satisfied by the
    /// workspace of the same name, whatever its version, when the island
    /// already uses that workspace.
    fn prefers_workspaces(_range: &Self::Range<'_>) -> bool {
        false
    }

    /// The versions the range accepts, for the ranges the solver can pick
    /// a candidate for. The other ones are resolved on the spot, and the
    /// solver only gets to take or leave what they resolve to.
    fn version_set(range: &Self::Range<'_>) -> Option<IslandVersionSet>;

    /// Whether only packages of the ecosystem can be in the set.
    fn owns_version_set(_set: &IslandVersionSet) -> bool {
        false
    }

    /// The slot a version is in, for the ecosystems whose packages can be
    /// installed in several versions at once.
    fn slot(_version: &IslandVersion) -> IslandSlot {
        IslandSlot::default()
    }

    /// The version standing for all those of a slot.
    fn slot_version(_ident: &Ident, _slot: &IslandSlot) -> Option<IslandVersion> {
        None
    }

    /// What the slots of a package sort by, the oldest first.
    fn slot_key(_slot: &IslandSlot) -> Vec<u64> {
        Vec::new()
    }

    /// The version telling a package apart from the others, as the one
    /// having what only one of them can have (cf `Requirement::Exclusive`).
    fn exclusive_version(version: &IslandVersion) -> IslandVersion {
        version.clone()
    }

    /// Whether an error getting the candidates of a package means that it
    /// doesn't exist, which only makes the versions needing it unusable.
    fn is_missing_package(_error: &Error) -> bool {
        false
    }

    /// The package of the solution that a dependency asks for: the one of
    /// its name, unless the ecosystem has slots.
    fn dependency_slot(ident: &Ident, _range: &Self::Range<'_>) -> DependencySlot {
        DependencySlot::Package(IslandPackageKey::new(ident.clone()))
    }

    /// How a package of the solution is recorded.
    fn solved_locator(locator: &Locator, _reference: &Self::Reference) -> SolvedLocator {
        SolvedLocator::as_is(locator)
    }

    /// What a package of the solution depends on, given what the solver
    /// found out about it.
    async fn solved_resolution(_ctx: &InstallContext<'_>, solved_locator: &SolvedLocator, _reference: &Self::Reference, solved: SolvedPackage) -> Result<Resolution, Error> {
        solved.into_resolution(solved_locator)
    }

    /// What a package requires or, given a feature, what this one requires
    /// on top of it. Only the ecosystems whose features do more than adding
    /// dependencies have to tell.
    async fn requirements(_ctx: &InstallContext<'_>, _reference: &Self::Reference, _feature: Option<&str>) -> Result<Requirements, Error> {
        Ok(Requirements::AsResolved)
    }

    /// Where the candidates of a package come from, when it's not from the
    /// registry, in which case none of its other slots have them.
    fn candidates_slot(_slot: &IslandSlot) -> Option<IslandSlot> {
        None
    }

    /// Whether the packages of a slot all go together, whatever their name:
    /// upgrading one of them upgrades the other ones.
    fn is_shared_slot(_slot: &IslandSlot) -> bool {
        false
    }

    /// Makes the solver stick to what's implied by the packages that the
    /// lockfile already has.
    fn lock_inputs(_inputs: &mut Self::Inputs, _locators: &[&Locator]) {}

    /// The versions of a package the solver may pick, the preferred ones
    /// first. The slot is the one `candidates_slot` returned.
    async fn candidates(ctx: &InstallContext<'_>, ident: &Ident, slot: Option<&IslandSlot>) -> Result<Vec<IslandVersion>, Error>;

    /// The candidate to try first amongst those a set accepts.
    fn pick<'a>(candidates: &'a [IslandVersion], set: &IslandVersionSet) -> Option<&'a IslandVersion> {
        candidates.iter()
            .find(|candidate| set.contains(candidate))
    }

    /// Whether the version satisfies the constraints the island puts on
    /// the package, on top of what its dependents ask for.
    fn accepts(_ctx: &InstallContext<'_>, _ident: &Ident, _reference: &Self::Reference) -> bool {
        true
    }

    /// The package a dependency resolves to. The range is the one of the
    /// descriptor; sharing a lifetime is what lets the implementations
    /// name their own range type in an async function.
    async fn resolve_descriptor<'a>(ctx: &InstallContext<'_>, descriptor: &'a Descriptor, range: &Self::Range<'a>) -> Result<ResolutionResult, Error>;

    /// The package a reference stands for, along with its dependencies.
    async fn resolve_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &Self::Reference) -> Result<ResolutionResult, Error>;

    /// The same package, with the dependencies one of its features adds.
    async fn resolve_feature(_ctx: &InstallContext<'_>, _locator: &Locator, _reference: &Self::Reference, _feature: &str) -> Result<Option<ResolutionResult>, Error> {
        Ok(None)
    }

    /// The content of the package, when getting it doesn't take waiting
    /// on anything (it's already in the cache, typically).
    fn try_fetch_locator_sync(ctx: &InstallContext<'_>, locator: &Locator, reference: &Self::Reference, is_mock_request: bool) -> Result<Option<FetchResult>, Error>;

    /// The content of the package.
    async fn fetch_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &Self::Reference, is_mock_request: bool) -> Result<FetchResult, Error>;
}

/// Evaluates an expression for the ecosystem of a value, with the given
/// name standing for its implementation. Every ecosystem has an arm here.
macro_rules! dispatch {
    (match $value:expr; $enum:ident $(($binding:pat))?, $ecosystem:ident => $body:expr) => {
        match $value {
            $enum::Npm $(($binding))? => {
                type $ecosystem = NpmEcosystem;
                $body
            },

            $enum::Pypi $(($binding))? => {
                type $ecosystem = PypiEcosystem;
                $body
            },

            $enum::Cargo $(($binding))? => {
                type $ecosystem = CargoEcosystem;
                $body
            },
        }
    };
}

/// The inputs of each ecosystem (cf `Ecosystem::Inputs`).
#[derive(Clone, Debug, Default)]
pub struct EcosystemInputs {
    pub npm: <NpmEcosystem as Ecosystem>::Inputs,
    pub pypi: <PypiEcosystem as Ecosystem>::Inputs,
    pub cargo: <CargoEcosystem as Ecosystem>::Inputs,
}

impl EcosystemInputs {
    pub fn for_island(&self, project: &Project, island: &ResolvedIsland) -> EcosystemInputs {
        // Destructured so that the inputs of a new ecosystem can't be
        // left out
        let EcosystemInputs {npm, pypi, cargo} = self;

        EcosystemInputs {
            npm: NpmEcosystem::island_inputs(project, npm, island),
            pypi: PypiEcosystem::island_inputs(project, pypi, island),
            cargo: CargoEcosystem::island_inputs(project, cargo, island),
        }
    }

    /// Has the solver stick to what the locked packages imply (cf
    /// `Ecosystem::lock_inputs`).
    pub fn lock(&mut self, locators: &[&Locator]) {
        let EcosystemInputs {npm, pypi, cargo} = self;

        NpmEcosystem::lock_inputs(npm, locators);
        PypiEcosystem::lock_inputs(pypi, locators);
        CargoEcosystem::lock_inputs(cargo, locators);
    }

    pub fn fingerprint(&self, project: Option<&Project>) -> Vec<String> {
        let EcosystemInputs {npm, pypi, cargo} = self;

        let mut parts
            = Vec::new();

        parts.extend(NpmEcosystem::fingerprint(project, npm));
        parts.extend(PypiEcosystem::fingerprint(project, pypi));
        parts.extend(CargoEcosystem::fingerprint(project, cargo));

        parts
    }
}

/// What the ecosystems do, which their names stand for: each method calls
/// the implementation of `Ecosystem` of the ecosystem.
#[allow(async_fn_in_trait)]
pub trait EcosystemExt: Sized {
    /// The name of the ecosystem in the options of the commands.
    fn option_name(self) -> &'static str;

    /// The ecosystem of the dependencies a package declares without saying
    /// which one they're of: the one of its registry, or the one it got from
    /// its dependent (cf `qualify_location`). The other packages are those of
    /// the default ecosystem; the workspaces, which have theirs, are for the
    /// caller to deal with.
    fn of_dependent(locator: &Locator) -> Self;

    fn canonicalize_ident(self, ident: &Ident) -> Ident;

    /// The range of a dependency declared by a manifest of the ecosystem,
    /// with the protocol it goes without. This is what gets resolved, and
    /// what the lockfile stores: once there, a range means the same thing
    /// whoever declared it.
    fn qualify_range(self, ident: &Ident, range: &Range) -> Result<Range, Error>;

    /// The range of a dependency that says where its package is rather than
    /// which one it is (cf `Range::is_location`), qualified with the ecosystem
    /// of its dependent: the package is resolved as one of this ecosystem, and
    /// forwards it to its own dependencies (cf `of_dependent`). Those of npm
    /// go without.
    fn qualify_location(self, ident: &Ident, range: &Range) -> Result<Range, Error>;

    /// How a manifest of the ecosystem declares a range, in place of the
    /// one it had for the dependency, if any. The npm ranges are written
    /// without their protocol in the manifests of npm packages; everywhere
    /// else the protocol only goes away if the dependency was already
    /// declared without it.
    fn declare_range(self, range: &Range, previous_range: Option<&Range>) -> Range;

    /// The ecosystem a set of versions can only belong to, if any.
    fn of_version_set(set: &IslandVersionSet) -> Option<Self>;

    fn slot(self, version: &IslandVersion) -> IslandSlot;

    fn slot_version(self, ident: &Ident, slot: &IslandSlot) -> Option<IslandVersion>;

    fn slot_key(self, slot: &IslandSlot) -> Vec<u64>;

    fn exclusive_version(self, version: &IslandVersion) -> IslandVersion;

    fn is_missing_package(self, error: &Error) -> bool;

    fn candidates_slot(self, slot: &IslandSlot) -> Option<IslandSlot>;

    fn is_shared_slot(self, slot: &IslandSlot) -> bool;

    async fn candidates(self, ctx: &InstallContext<'_>, ident: &Ident, slot: Option<&IslandSlot>) -> Result<Vec<IslandVersion>, Error>;

    fn pick<'a>(self, candidates: &'a [IslandVersion], set: &IslandVersionSet) -> Option<&'a IslandVersion>;

    /// The name of the registry of the ecosystem, for the messages.
    fn registry_name(self) -> &'static str;
}

impl EcosystemExt for EcosystemName {
    fn option_name(self) -> &'static str {
        match self {
            EcosystemName::Npm => "js",
            EcosystemName::Pypi => "py",
            EcosystemName::Cargo => "rs",
        }
    }

    fn of_dependent(locator: &Locator) -> EcosystemName {
        if let Reference::Qualified(params) = locator.reference.physical_reference() {
            return params.ecosystem;
        }

        EcosystemReference::of(locator)
            .map_or(EcosystemName::DEFAULT, |reference| reference.ecosystem())
    }

    fn canonicalize_ident(self, ident: &Ident) -> Ident {
        dispatch!(match self; EcosystemName, E => E::canonicalize_ident(ident))
    }

    fn qualify_range(self, ident: &Ident, range: &Range) -> Result<Range, Error> {
        let Some(bare_range) = BareRange::of(range) else {
            return Ok(range.clone());
        };

        dispatch!(match self; EcosystemName, E => E::qualify_range(&bare_range))
            .map_err(|reason| Error::InvalidBareRange(Descriptor::new(ident.clone(), range.clone()), self, reason))
    }

    fn qualify_location(self, ident: &Ident, range: &Range) -> Result<Range, Error> {
        if self == EcosystemName::DEFAULT || !range.is_location() {
            return Ok(range.clone());
        }

        dispatch!(match self; EcosystemName, E => E::accepts_location(range))
            .map_err(|reason| Error::UnsupportedLocation(Descriptor::new(ident.clone(), range.clone()), self, reason))?;

        Ok(QualifiedRange {
            ecosystem: self,
            inner: Box::new(range.clone()),
        }.into())
    }

    fn declare_range(self, range: &Range, previous_range: Option<&Range>) -> Range {
        let is_bare
            = self == EcosystemName::DEFAULT || previous_range.is_some_and(|range| BareRange::of(range).is_some());

        is_bare
            .then(|| dispatch!(match self; EcosystemName, E => E::unqualify_range(range)))
            .flatten()
            .unwrap_or_else(|| range.clone())
    }

    fn of_version_set(set: &IslandVersionSet) -> Option<EcosystemName> {
        EcosystemName::ALL.iter().copied()
            .find(|ecosystem| dispatch!(match ecosystem; EcosystemName, E => E::owns_version_set(set)))
    }

    fn slot(self, version: &IslandVersion) -> IslandSlot {
        dispatch!(match self; EcosystemName, E => E::slot(version))
    }

    fn slot_version(self, ident: &Ident, slot: &IslandSlot) -> Option<IslandVersion> {
        dispatch!(match self; EcosystemName, E => E::slot_version(ident, slot))
    }

    fn slot_key(self, slot: &IslandSlot) -> Vec<u64> {
        dispatch!(match self; EcosystemName, E => E::slot_key(slot))
    }

    fn exclusive_version(self, version: &IslandVersion) -> IslandVersion {
        dispatch!(match self; EcosystemName, E => E::exclusive_version(version))
    }

    fn is_missing_package(self, error: &Error) -> bool {
        dispatch!(match self; EcosystemName, E => E::is_missing_package(error))
    }

    fn candidates_slot(self, slot: &IslandSlot) -> Option<IslandSlot> {
        dispatch!(match self; EcosystemName, E => E::candidates_slot(slot))
    }

    fn is_shared_slot(self, slot: &IslandSlot) -> bool {
        dispatch!(match self; EcosystemName, E => E::is_shared_slot(slot))
    }

    async fn candidates(self, ctx: &InstallContext<'_>, ident: &Ident, slot: Option<&IslandSlot>) -> Result<Vec<IslandVersion>, Error> {
        dispatch!(match self; EcosystemName, E => E::candidates(ctx, ident, slot).await)
    }

    fn pick<'a>(self, candidates: &'a [IslandVersion], set: &IslandVersionSet) -> Option<&'a IslandVersion> {
        dispatch!(match self; EcosystemName, E => E::pick(candidates, set))
    }

    fn registry_name(self) -> &'static str {
        match self {
            EcosystemName::Npm => "npm",
            EcosystemName::Pypi => "PyPI",
            EcosystemName::Cargo => "crates.io",
        }
    }
}

/// An ecosystem named by an option of a command. The options that can be
/// repeated need a type that isn't `Copy`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EcosystemOption(pub EcosystemName);

impl FromFileString for EcosystemOption {
    type Error = Error;

    fn from_file_string(src: &str) -> Result<Self, Self::Error> {
        EcosystemName::ALL.iter().copied()
            .find(|ecosystem| ecosystem.option_name() == src)
            .map(EcosystemOption)
            .ok_or_else(|| Error::InvalidEcosystem(src.to_string()))
    }
}

impl_file_string_from_str!(EcosystemOption);

/// A range declared without a protocol, whose meaning depends on the
/// manifest declaring it (cf `EcosystemName::qualify_range`).
pub enum BareRange<'a> {
    Semver(&'a zpm_semver::Range),
    Tag(&'a str),
}

impl<'a> BareRange<'a> {
    pub fn of(range: &'a Range) -> Option<Self> {
        match range {
            Range::AnonymousSemver(params) => Some(BareRange::Semver(&params.range)),
            Range::AnonymousTag(params) => Some(BareRange::Tag(params.tag.as_str())),
            _ => None,
        }
    }

    /// The range as it's written; telling the versions from the tags was
    /// done with the syntax of npm.
    pub fn source(&self) -> &'a str {
        match self {
            BareRange::Semver(range) => range.source.as_str(),
            BareRange::Tag(tag) => tag,
        }
    }
}

/// What a declared dependency is about, besides what it says itself.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DependencyScope {
    /// The ecosystem the dependency is part of when its range doesn't name
    /// a protocol
    pub ecosystem: EcosystemName,

    /// The islands installing the dependency; none when it's part of the
    /// main tree of the project
    pub islands: BTreeSet<String>,
}

impl Default for DependencyScope {
    fn default() -> Self {
        DependencyScope {
            ecosystem: EcosystemName::DEFAULT,
            islands: BTreeSet::new(),
        }
    }
}

impl DependencyScope {
    /// The scope of a dependency that several workspaces share (an entry of
    /// a catalog or of a profile), limited to those of the given ecosystems.
    /// None if none of them is.
    ///
    /// Workspaces of several ecosystems only share the dependencies whose
    /// range names its protocol (cf `Error::AmbiguousBareRange`), so which
    /// of their ecosystems is kept doesn't matter.
    pub fn merge(scopes: &[DependencyScope], ecosystems: &BTreeSet<EcosystemName>) -> Option<DependencyScope> {
        let selected_scopes = scopes.iter()
            .filter(|scope| ecosystems.contains(&scope.ecosystem))
            .collect::<Vec<_>>();

        let ecosystem
            = selected_scopes.first()?.ecosystem;

        let islands = selected_scopes.iter()
            .flat_map(|scope| scope.islands.iter().cloned())
            .collect();

        Some(DependencyScope {ecosystem, islands})
    }
}

/// A range asking for a package of an ecosystem.
pub enum EcosystemRange<'a> {
    Npm(<NpmEcosystem as Ecosystem>::Range<'a>),
    Pypi(<PypiEcosystem as Ecosystem>::Range<'a>),
    Cargo(<CargoEcosystem as Ecosystem>::Range<'a>),
}

impl<'a> EcosystemRange<'a> {
    /// None for the ranges that say where a package is rather than which
    /// one to pick (`git:`, `file:`, `workspace:`, ...).
    pub fn of(range: &'a Range) -> Option<Self> {
        EcosystemName::ALL.iter().find_map(|ecosystem| match ecosystem {
            EcosystemName::Npm => NpmEcosystem::range(range).map(EcosystemRange::Npm),
            EcosystemName::Pypi => PypiEcosystem::range(range).map(EcosystemRange::Pypi),
            EcosystemName::Cargo => CargoEcosystem::range(range).map(EcosystemRange::Cargo),
        })
    }

    pub fn ecosystem(&self) -> EcosystemName {
        dispatch!(match self; EcosystemRange(_), E => E::ID)
    }

    pub fn features(&self) -> Vec<String> {
        dispatch!(match self; EcosystemRange(range), E => E::features(range))
    }

    pub fn without_features(&self, descriptor: &Descriptor) -> Descriptor {
        dispatch!(match self; EcosystemRange(range), E => E::without_features(descriptor, range))
    }

    pub fn prefers_workspaces(&self) -> bool {
        dispatch!(match self; EcosystemRange(range), E => E::prefers_workspaces(range))
    }

    pub fn version_set(&self) -> Option<IslandVersionSet> {
        dispatch!(match self; EcosystemRange(range), E => E::version_set(range))
    }

    pub fn dependency_slot(&self, ident: &Ident) -> DependencySlot {
        dispatch!(match self; EcosystemRange(range), E => E::dependency_slot(ident, range))
    }

    pub async fn resolve_descriptor(&self, ctx: &InstallContext<'_>, descriptor: &'a Descriptor) -> Result<ResolutionResult, Error> {
        dispatch!(match self; EcosystemRange(range), E => E::resolve_descriptor(ctx, descriptor, range).await)
    }
}

/// A version of a package served by the registry of an ecosystem.
pub enum EcosystemReference<'a> {
    Npm(Cow<'a, <NpmEcosystem as Ecosystem>::Reference>),
    Pypi(Cow<'a, <PypiEcosystem as Ecosystem>::Reference>),
    Cargo(Cow<'a, <CargoEcosystem as Ecosystem>::Reference>),
}

impl<'a> EcosystemReference<'a> {
    /// None for the packages that don't come from a registry.
    pub fn of(locator: &'a Locator) -> Option<Self> {
        EcosystemName::ALL.iter().find_map(|ecosystem| match ecosystem {
            EcosystemName::Npm => NpmEcosystem::reference(locator).map(EcosystemReference::Npm),
            EcosystemName::Pypi => PypiEcosystem::reference(locator).map(EcosystemReference::Pypi),
            EcosystemName::Cargo => CargoEcosystem::reference(locator).map(EcosystemReference::Cargo),
        })
    }

    pub fn ecosystem(&self) -> EcosystemName {
        dispatch!(match self; EcosystemReference(_), E => E::ID)
    }

    pub fn accepts(&self, ctx: &InstallContext<'_>, ident: &Ident) -> bool {
        dispatch!(match self; EcosystemReference(reference), E => E::accepts(ctx, ident, reference))
    }

    pub fn solved_locator(&self, locator: &Locator) -> SolvedLocator {
        dispatch!(match self; EcosystemReference(reference), E => E::solved_locator(locator, reference))
    }

    pub async fn solved_resolution(&self, ctx: &InstallContext<'_>, solved_locator: &SolvedLocator, solved: SolvedPackage) -> Result<Resolution, Error> {
        dispatch!(match self; EcosystemReference(reference), E => E::solved_resolution(ctx, solved_locator, reference, solved).await)
    }

    pub async fn requirements(&self, ctx: &InstallContext<'_>, feature: Option<&str>) -> Result<Requirements, Error> {
        dispatch!(match self; EcosystemReference(reference), E => E::requirements(ctx, reference, feature).await)
    }

    pub async fn resolve_locator(&self, ctx: &InstallContext<'_>, locator: &Locator) -> Result<ResolutionResult, Error> {
        dispatch!(match self; EcosystemReference(reference), E => E::resolve_locator(ctx, locator, reference).await)
    }

    pub async fn resolve_feature(&self, ctx: &InstallContext<'_>, locator: &Locator, feature: &str) -> Result<Option<ResolutionResult>, Error> {
        dispatch!(match self; EcosystemReference(reference), E => E::resolve_feature(ctx, locator, reference, feature).await)
    }

    pub fn try_fetch_locator_sync(&self, ctx: &InstallContext<'_>, locator: &Locator, is_mock_request: bool) -> Result<Option<FetchResult>, Error> {
        dispatch!(match self; EcosystemReference(reference), E => E::try_fetch_locator_sync(ctx, locator, reference, is_mock_request))
    }

    pub async fn fetch_locator(&self, ctx: &InstallContext<'_>, locator: &Locator, is_mock_request: bool) -> Result<FetchResult, Error> {
        dispatch!(match self; EcosystemReference(reference), E => E::fetch_locator(ctx, locator, reference, is_mock_request).await)
    }
}

#[cfg(test)]
mod tests {
    use super::EcosystemExt;
    use zpm_primitives::Reference;
    use zpm_utils::FromFileString;

    use super::*;

    #[test]
    fn it_should_tell_which_ecosystem_a_range_asks_for() {
        let cases: &[(&str, Option<EcosystemName>)] = &[
            ("^1.0.0", Some(EcosystemName::Npm)),
            ("latest", Some(EcosystemName::Npm)),
            ("npm:^1.0.0", Some(EcosystemName::Npm)),
            ("npm:latest", Some(EcosystemName::Npm)),
            ("npm:other@^1.0.0", Some(EcosystemName::Npm)),
            ("jsr:^1.0.0", Some(EcosystemName::Npm)),
            ("jsr:latest", Some(EcosystemName::Npm)),
            ("pypi:>=1.0", Some(EcosystemName::Pypi)),
            ("pypi:other@>=1.0", Some(EcosystemName::Pypi)),
            ("cargo:^1.0", Some(EcosystemName::Cargo)),
            ("cargo:other@1.2", Some(EcosystemName::Cargo)),
            ("workspace:^", None),
            ("workspace:^1.0.0", None),
            ("workspace:packages/foo", None),
            ("link:./foo", None),
            ("portal:./foo", None),
            ("exec:./foo.js", None),
            ("file:./foo", None),
            ("file:./foo.tgz", None),
            ("https://example.org/foo.tgz", None),
            ("git@github.com:foo/bar.git#main", None),
            ("patch:foo@npm:1.0.0#./foo.patch", None),
            ("catalog:", None),
            ("builtin:^1.0.0", None),
        ];

        for (range, expected) in cases {
            let range
                = Range::from_file_string(range).unwrap();

            let ecosystem = EcosystemRange::of(&range)
                .map(|range| range.ecosystem());

            assert_eq!(ecosystem, *expected, "{range:?}");
        }
    }

    #[test]
    fn it_should_forward_the_ecosystem_of_the_qualified_packages() {
        let locator = |source: &str| Locator::from_file_string(source).unwrap();

        assert_eq!(EcosystemName::of_dependent(&locator("foo@ecosystem:pypi/link:./foo")), EcosystemName::Pypi);
        assert_eq!(EcosystemName::of_dependent(&locator("foo@link:./foo")), EcosystemName::Npm);
        assert_eq!(EcosystemName::of_dependent(&locator("foo@pypi:1.0.0")), EcosystemName::Pypi);
    }

    #[test]
    fn it_should_tell_which_ecosystem_a_package_comes_from() {
        let cases: &[(&str, Option<EcosystemName>)] = &[
            ("foo@npm:1.0.0", Some(EcosystemName::Npm)),
            ("foo@npm:other@1.0.0", Some(EcosystemName::Npm)),
            ("foo@pypi:1.0.0", Some(EcosystemName::Pypi)),
            ("foo@pypi:other@1.0.0", Some(EcosystemName::Pypi)),
            ("foo@cargo:1.0.0", Some(EcosystemName::Cargo)),
            ("foo@cargo:other@1.0.0+meta", Some(EcosystemName::Cargo)),
            ("foo@workspace:foo", None),
            ("foo@workspace:packages/foo", None),
            ("foo@ecosystem:pypi/link:./foo", None),
            ("foo@link:./foo", None),
            ("foo@file:./foo.tgz", None),
            ("foo@https://example.org/foo.tgz", None),
            ("foo@builtin:1.0.0", None),
            ("foo@patch:foo@npm:1.0.0#./foo.patch", None),
        ];

        for (locator, expected) in cases {
            let locator
                = Locator::from_file_string(locator).unwrap();

            let ecosystem = match EcosystemReference::of(&locator) {
                Some(EcosystemReference::Npm(_)) => Some(EcosystemName::Npm),
                Some(EcosystemReference::Pypi(_)) => Some(EcosystemName::Pypi),
                Some(EcosystemReference::Cargo(_)) => Some(EcosystemName::Cargo),
                None => None,
            };

            assert_eq!(ecosystem, *expected, "{locator:?}");
        }
    }

    #[test]
    fn it_should_expand_the_references_naming_their_own_package() {
        let locator
            = Locator::from_file_string("foo@npm:1.0.0").unwrap();

        assert!(matches!(locator.reference, Reference::Shorthand(_)));

        let Some(EcosystemReference::Npm(reference)) = EcosystemReference::of(&locator) else {
            panic!("Expected a package of the npm registry");
        };

        assert_eq!(reference.ident, locator.ident);
        assert_eq!(reference.url, None);
    }
}

#[cfg(test)]
mod range_tests {
    use super::EcosystemExt;
    use rstest::rstest;
    use zpm_primitives::{Ident, Range};
    use zpm_utils::{FromFileString, ToFileString};

    use super::EcosystemName;

    fn range(source: &str) -> Range {
        Range::from_file_string(source).unwrap()
    }

    #[rstest]
    #[case(EcosystemName::Npm, "^1.0.0", "npm:^1.0.0")]
    #[case(EcosystemName::Npm, ">=1.15", "npm:>=1.15")]
    #[case(EcosystemName::Npm, "latest", "npm:latest")]
    #[case(EcosystemName::Pypi, "*", "pypi:*")]
    #[case(EcosystemName::Pypi, "latest", "pypi:latest")]
    #[case(EcosystemName::Pypi, "1.2.3", "pypi:1.2.3")]
    #[case(EcosystemName::Pypi, ">=1.15", "pypi:>=1.15")]
    #[case(EcosystemName::Pypi, "~=1.2", "pypi:~=1.2")]
    #[case(EcosystemName::Pypi, "==1.*", "pypi:==1.*")]
    #[case(EcosystemName::Pypi, "1.0.post1", "pypi:1.0.post1")]
    #[case(EcosystemName::Cargo, "1.2", "cargo:1.2")]
    fn it_should_give_the_bare_ranges_the_protocol_of_the_ecosystem(#[case] ecosystem: EcosystemName, #[case] bare: &str, #[case] qualified: &str) {
        assert_eq!(ecosystem.qualify_range(&Ident::new("foo"), &range(bare)).unwrap(), range(qualified));
    }

    #[rstest]
    #[case("npm:^1.0.0")]
    #[case("pypi:>=1.15")]
    #[case("cargo:1.2")]
    #[case("workspace:*")]
    #[case("catalog:")]
    fn it_should_leave_the_other_ranges_alone(#[case] source: &str) {
        for ecosystem in EcosystemName::ALL {
            assert_eq!(ecosystem.qualify_range(&Ident::new("foo"), &range(source)).unwrap(), range(source));
        }
    }

    #[rstest]
    #[case(EcosystemName::Pypi, "git+https://example.org/foo.git", "ecosystem:pypi/git+https://example.org/foo.git")]
    #[case(EcosystemName::Pypi, "file:./foo", "ecosystem:pypi/file:./foo")]
    #[case(EcosystemName::Pypi, "link:./foo", "ecosystem:pypi/link:./foo")]
    #[case(EcosystemName::Pypi, "https://example.org/foo.tgz", "ecosystem:pypi/https://example.org/foo.tgz")]
    #[case(EcosystemName::Npm, "git+https://example.org/foo.git", "git+https://example.org/foo.git")]
    #[case(EcosystemName::Npm, "file:./foo", "file:./foo")]
    #[case(EcosystemName::Pypi, "pypi:>=1.15", "pypi:>=1.15")]
    #[case(EcosystemName::Pypi, "npm:^1.0.0", "npm:^1.0.0")]
    #[case(EcosystemName::Cargo, "workspace:*", "workspace:*")]
    fn it_should_qualify_the_locations_with_the_ecosystem(#[case] ecosystem: EcosystemName, #[case] source: &str, #[case] qualified: &str) {
        assert_eq!(ecosystem.qualify_location(&Ident::new("foo"), &range(source)).unwrap(), range(qualified));
    }

    #[rstest]
    #[case("git+https://example.org/foo.git", "written `cargo:git+<url>`")]
    #[case("file:./foo", "crates can't come from folders yet")]
    #[case("https://example.org/foo.tgz", "crates can't come from archives yet")]
    fn it_should_refuse_the_locations_cargo_cant_install(#[case] source: &str, #[case] reason: &str) {
        let message = EcosystemName::Cargo.qualify_location(&Ident::new("foo"), &range(source))
            .unwrap_err()
            .to_string();

        assert!(message.contains(reason), "{message}");
    }

    #[rstest]
    #[case(EcosystemName::Pypi, "^1.0.0")]
    #[case(EcosystemName::Pypi, "next")]
    #[case(EcosystemName::Cargo, "latest")]
    fn it_should_refuse_the_ranges_of_other_ecosystems(#[case] ecosystem: EcosystemName, #[case] source: &str) {
        assert!(ecosystem.qualify_range(&Ident::new("foo"), &range(source)).is_err());
    }

    #[rstest]
    #[case(EcosystemName::Npm, "npm:^1.0.0", None, "^1.0.0")]
    #[case(EcosystemName::Npm, "npm:^1.0.0", Some("npm:^0.1.0"), "^1.0.0")]
    #[case(EcosystemName::Npm, "npm:bar@^1.0.0", Some("^0.1.0"), "npm:bar@^1.0.0")]
    #[case(EcosystemName::Npm, "pypi:>=1.15", Some("^0.1.0"), "pypi:>=1.15")]
    #[case(EcosystemName::Pypi, "pypi:>=1.15", None, "pypi:>=1.15")]
    #[case(EcosystemName::Pypi, "pypi:>=1.15", Some("pypi:>=1"), "pypi:>=1.15")]
    #[case(EcosystemName::Pypi, "pypi:>=1.15", Some(">=1"), ">=1.15")]
    #[case(EcosystemName::Pypi, "pypi:~=1.2.3", Some(">=1"), "~=1.2.3")]
    #[case(EcosystemName::Pypi, "pypi:>=1.15#extras=foo", Some(">=1"), "pypi:>=1.15#extras=foo")]
    #[case(EcosystemName::Pypi, "pypi:bar@>=1.15", Some(">=1"), "pypi:bar@>=1.15")]
    #[case(EcosystemName::Pypi, "npm:^1.0.0", Some(">=1"), "npm:^1.0.0")]
    fn it_should_declare_ranges_the_way_the_manifest_does(#[case] ecosystem: EcosystemName, #[case] new: &str, #[case] previous: Option<&str>, #[case] expected: &str) {
        let previous
            = previous.map(range);

        assert_eq!(ecosystem.declare_range(&range(new), previous.as_ref()).to_file_string(), expected);
    }
}
