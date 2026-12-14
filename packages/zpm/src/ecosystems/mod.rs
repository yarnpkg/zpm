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

use std::borrow::Cow;

use pubgrub::VersionSet;
use zpm_primitives::{Descriptor, Ident, Locator, Range};

use crate::{
    error::Error,
    install::{FetchResult, InstallContext, ResolutionResult},
    island::ResolvedIsland,
    island_types::{IslandVersion, IslandVersionSet},
    project::Project,
};

pub mod cargo;
pub mod npm;
pub mod pypi;

use cargo::CargoEcosystem;
use npm::NpmEcosystem;
use pypi::PypiEcosystem;

// The trait is only called on the types of this module, never on a type
// parameter, which is what lets the compiler tell whether the futures can
// be sent across threads
#[allow(async_fn_in_trait)]
pub trait Ecosystem {
    const ID: EcosystemId;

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

    /// The versions of a package the solver may pick, the preferred ones
    /// first.
    async fn candidates(ctx: &InstallContext<'_>, ident: &Ident) -> Result<Vec<IslandVersion>, Error>;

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

/// Declares the ecosystems along with the list of them all, so that one
/// can't be added to the former without being in the latter. Everything
/// else that names the ecosystems matches on them, and stops compiling
/// until the new one is handled.
macro_rules! ecosystem_ids {
    ($($name:ident),* $(,)?) => {
        /// Names an ecosystem, for what is known about a package before
        /// any of its versions is.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum EcosystemId {
            $($name,)*
        }

        impl EcosystemId {
            /// Every ecosystem, in the order they get asked whether a
            /// range or a package is theirs.
            pub const ALL: &'static [EcosystemId] = &[$(EcosystemId::$name,)*];
        }
    };
}

ecosystem_ids!(Npm, Pypi, Cargo);

impl EcosystemId {
    /// The ecosystem of the dependencies that don't ask for another one.
    pub const DEFAULT: EcosystemId = EcosystemId::Npm;

    /// The ecosystem a set of versions can only belong to, if any.
    pub fn of_version_set(set: &IslandVersionSet) -> Option<EcosystemId> {
        EcosystemId::ALL.iter().copied()
            .find(|ecosystem| dispatch!(match ecosystem; EcosystemId, E => E::owns_version_set(set)))
    }

    pub async fn candidates(self, ctx: &InstallContext<'_>, ident: &Ident) -> Result<Vec<IslandVersion>, Error> {
        dispatch!(match self; EcosystemId, E => E::candidates(ctx, ident).await)
    }

    pub fn pick<'a>(self, candidates: &'a [IslandVersion], set: &IslandVersionSet) -> Option<&'a IslandVersion> {
        dispatch!(match self; EcosystemId, E => E::pick(candidates, set))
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
        EcosystemId::ALL.iter().find_map(|ecosystem| match ecosystem {
            EcosystemId::Npm => NpmEcosystem::range(range).map(EcosystemRange::Npm),
            EcosystemId::Pypi => PypiEcosystem::range(range).map(EcosystemRange::Pypi),
            EcosystemId::Cargo => CargoEcosystem::range(range).map(EcosystemRange::Cargo),
        })
    }

    pub fn ecosystem(&self) -> EcosystemId {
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
        EcosystemId::ALL.iter().find_map(|ecosystem| match ecosystem {
            EcosystemId::Npm => NpmEcosystem::reference(locator).map(EcosystemReference::Npm),
            EcosystemId::Pypi => PypiEcosystem::reference(locator).map(EcosystemReference::Pypi),
            EcosystemId::Cargo => CargoEcosystem::reference(locator).map(EcosystemReference::Cargo),
        })
    }

    pub fn accepts(&self, ctx: &InstallContext<'_>, ident: &Ident) -> bool {
        dispatch!(match self; EcosystemReference(reference), E => E::accepts(ctx, ident, reference))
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
    use zpm_primitives::Reference;
    use zpm_utils::FromFileString;

    use super::*;

    #[test]
    fn it_should_tell_which_ecosystem_a_range_asks_for() {
        let cases: &[(&str, Option<EcosystemId>)] = &[
            ("^1.0.0", Some(EcosystemId::Npm)),
            ("latest", Some(EcosystemId::Npm)),
            ("npm:^1.0.0", Some(EcosystemId::Npm)),
            ("npm:latest", Some(EcosystemId::Npm)),
            ("npm:other@^1.0.0", Some(EcosystemId::Npm)),
            ("jsr:^1.0.0", Some(EcosystemId::Npm)),
            ("jsr:latest", Some(EcosystemId::Npm)),
            ("pypi:>=1.0", Some(EcosystemId::Pypi)),
            ("pypi:other@>=1.0", Some(EcosystemId::Pypi)),
            ("cargo:^1.0", Some(EcosystemId::Cargo)),
            ("cargo:other@1.2", Some(EcosystemId::Cargo)),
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
    fn it_should_tell_which_ecosystem_a_package_comes_from() {
        let cases: &[(&str, Option<EcosystemId>)] = &[
            ("foo@npm:1.0.0", Some(EcosystemId::Npm)),
            ("foo@npm:other@1.0.0", Some(EcosystemId::Npm)),
            ("foo@pypi:1.0.0", Some(EcosystemId::Pypi)),
            ("foo@pypi:other@1.0.0", Some(EcosystemId::Pypi)),
            ("foo@cargo:1.0.0", Some(EcosystemId::Cargo)),
            ("foo@cargo:other@1.0.0+meta", Some(EcosystemId::Cargo)),
            ("foo@workspace:foo", None),
            ("foo@workspace:packages/foo", None),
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
                Some(EcosystemReference::Npm(_)) => Some(EcosystemId::Npm),
                Some(EcosystemReference::Pypi(_)) => Some(EcosystemId::Pypi),
                Some(EcosystemReference::Cargo(_)) => Some(EcosystemId::Cargo),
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
