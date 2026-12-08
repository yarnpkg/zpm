//! What the solver of an island needs to know about the packages of an
//! ecosystem: which versions a range accepts, which candidates the
//! registry has for a package and which one to try first, and what a
//! given version depends on.
//!
//! The solver itself (cf `island_provider`) doesn't know about registries:
//! it asks the ecosystem a dependency or a version belongs to.

use futures::future::{FutureExt, LocalBoxFuture};
use pubgrub::VersionSet;
use zpm_primitives::{Descriptor, Ident, Locator, PypiRegistryReference, PypiShorthandReference, PypiSpecifierRange, PypiTagRange, Range, Reference, Registry, RegistryReference};

use crate::{
    error::Error,
    install::InstallContext,
    island_types::{IslandVersion, IslandVersionSet},
    resolvers::{self, Resolution},
};

pub trait IslandEcosystem: Send + Sync {
    /// Tells the ecosystems apart (`npm`, `pypi`).
    fn name(&self) -> &'static str;

    /// The features of the package the dependency asks for (PyPI's
    /// extras). The solver gives each of them its own dependencies.
    fn features(&self, _range: &Range) -> Vec<String> {
        Vec::new()
    }

    /// The same dependency, on the package alone.
    fn without_features(&self, descriptor: &Descriptor) -> Descriptor {
        descriptor.clone()
    }

    /// Whether a dependency written with this range is satisfied by the
    /// workspace of the same name, whatever its version, when the island
    /// already uses that workspace.
    fn prefers_workspaces(&self, _range: &Range) -> bool {
        false
    }

    /// The versions the range accepts, for the ranges the solver can pick
    /// a candidate for. The other ones are resolved on the spot, and the
    /// solver only gets to take or leave what they resolve to.
    fn version_set(&self, range: &Range) -> Option<IslandVersionSet>;

    /// The versions of a package the solver may pick, the preferred ones
    /// first.
    fn candidates<'a>(&self, ctx: &'a InstallContext<'a>, ident: &'a Ident) -> LocalBoxFuture<'a, Result<Vec<IslandVersion>, Error>>;

    /// The candidate to try first amongst those a set accepts.
    fn pick<'a>(&self, candidates: &'a [IslandVersion], set: &IslandVersionSet) -> Option<&'a IslandVersion> {
        candidates.iter()
            .find(|candidate| set.contains(candidate))
    }

    /// Whether the version satisfies the constraints the island puts on
    /// the package, on top of what its dependents ask for.
    fn accepts(&self, _ctx: &InstallContext<'_>, _ident: &Ident, _version: &IslandVersion) -> bool {
        true
    }

    /// The package a version stands for, along with its dependencies.
    fn resolve<'a>(&self, ctx: &'a InstallContext<'a>, locator: &'a Locator) -> LocalBoxFuture<'a, Result<Option<Resolution>, Error>>;

    /// The same package, with the dependencies one of its features adds.
    fn resolve_feature<'a>(&self, _ctx: &'a InstallContext<'a>, _locator: &'a Locator, _feature: &'a str) -> LocalBoxFuture<'a, Result<Option<Resolution>, Error>> {
        async { Ok(None) }.boxed_local()
    }
}

static NPM: NpmEcosystem = NpmEcosystem;
static PYPI: PypiEcosystem = PypiEcosystem;

/// The ecosystem of the dependencies that don't ask for another one.
pub fn default_ecosystem() -> &'static dyn IslandEcosystem {
    &NPM
}

/// The ecosystem a range asks for by its protocol (`pypi:`), if any.
pub fn dedicated_ecosystem(range: &Range) -> Option<&'static dyn IslandEcosystem> {
    match range {
        Range::PypiSpecifier(_) | Range::PypiTag(_)
            => Some(&PYPI),

        _ => None,
    }
}

/// The ecosystem whose registry serves the package, if one does.
pub fn reference_ecosystem(reference: &Reference) -> Option<&'static dyn IslandEcosystem> {
    match reference {
        Reference::Registry(_) | Reference::Shorthand(_)
            => Some(&NPM),

        Reference::PypiRegistry(_) | Reference::PypiShorthand(_)
            => Some(&PYPI),

        _ => None,
    }
}

/// The ecosystem a set of versions can only belong to, when it's not the
/// default one.
pub fn version_set_ecosystem(set: &IslandVersionSet) -> Option<&'static dyn IslandEcosystem> {
    match set {
        IslandVersionSet::Pypi(_)
            => Some(&PYPI),

        _ => None,
    }
}

struct NpmEcosystem;

impl IslandEcosystem for NpmEcosystem {
    fn name(&self) -> &'static str {
        "npm"
    }

    fn version_set(&self, range: &Range) -> Option<IslandVersionSet> {
        match range {
            Range::AnonymousSemver(params)
                => Some(IslandVersionSet::from_semver_range(&params.range)),

            Range::RegistrySemver(params)
                => Some(IslandVersionSet::from_semver_range(&params.range)),

            _ => None,
        }
    }

    fn candidates<'a>(&self, ctx: &'a InstallContext<'a>, ident: &'a Ident) -> LocalBoxFuture<'a, Result<Vec<IslandVersion>, Error>> {
        async move {
            let versions
                = resolvers::resolve_versions(ctx, &Registry::Npm(ident.clone())).await?;

            // The registry lists them in ascending order; the highest ones
            // are tried first
            Ok(versions.into_iter().rev().map(IslandVersion).collect())
        }.boxed_local()
    }

    fn resolve<'a>(&self, ctx: &'a InstallContext<'a>, locator: &'a Locator) -> LocalBoxFuture<'a, Result<Option<Resolution>, Error>> {
        async move {
            let params = match &locator.reference {
                Reference::Registry(params) => params.clone(),

                Reference::Shorthand(params) => RegistryReference {
                    ident: locator.ident.clone(),
                    version: params.version.clone(),
                    url: None,
                },

                _ => return Ok(None),
            };

            let result
                = resolvers::npm::resolve_locator(ctx, locator, &params).await?;

            Ok(Some(result.resolution))
        }.boxed_local()
    }
}

struct PypiEcosystem;

impl PypiEcosystem {
    fn registry_params(locator: &Locator) -> Option<PypiRegistryReference> {
        match &locator.reference {
            Reference::PypiRegistry(params) => Some(params.clone()),

            Reference::PypiShorthand(params) => Some(PypiRegistryReference {
                ident: locator.ident.clone(),
                version: params.version.clone(),
                url: params.url.clone(),
            }),

            _ => None,
        }
    }
}

impl IslandEcosystem for PypiEcosystem {
    fn name(&self) -> &'static str {
        "pypi"
    }

    fn features(&self, range: &Range) -> Vec<String> {
        let parameters = match range {
            Range::PypiSpecifier(params) => &params.parameters,
            Range::PypiTag(params) => &params.parameters,
            _ => return Vec::new(),
        };

        parameters.iter()
            .flat_map(|parameters| parameters.extras.iter())
            .flat_map(|extras| extras.iter().map(|extra| extra.to_string()))
            .collect()
    }

    fn without_features(&self, descriptor: &Descriptor) -> Descriptor {
        let range = match &descriptor.range {
            Range::PypiSpecifier(params) if params.parameters.as_ref().and_then(|parameters| parameters.extras.as_ref()).is_some() => {
                Range::PypiSpecifier(PypiSpecifierRange {
                    ident: params.ident.clone(),
                    specifier: params.specifier.clone(),
                    parameters: None,
                })
            },

            Range::PypiTag(params) if params.parameters.as_ref().and_then(|parameters| parameters.extras.as_ref()).is_some() => {
                Range::PypiTag(PypiTagRange {
                    ident: params.ident.clone(),
                    tag: params.tag.clone(),
                    parameters: None,
                })
            },

            _ => descriptor.range.clone(),
        };

        Descriptor::new_bound(descriptor.ident.clone(), range, descriptor.parent.clone())
    }

    /// A PyPI requirement on a package that's a Python workspace of the
    /// project resolves to the workspace, whatever its range: uv does the
    /// same once a project gets the package from a local source (a project
    /// requiring `lib>=3.10` while a plugin brings the local `lib`).
    fn prefers_workspaces(&self, range: &Range) -> bool {
        matches!(range, Range::PypiSpecifier(_))
    }

    /// PyPI specifier ranges (without alias nor platform selector) are
    /// solved natively, as PEP 440 version ranges.
    fn version_set(&self, range: &Range) -> Option<IslandVersionSet> {
        let Range::PypiSpecifier(params) = range else {
            return None;
        };

        if params.ident.is_some() || params.parameters.as_ref().map_or(false, |parameters| parameters.platform.is_some()) {
            return None;
        }

        IslandVersionSet::from_pypi_specifier(&params.specifier)
    }

    fn candidates<'a>(&self, ctx: &'a InstallContext<'a>, ident: &'a Ident) -> LocalBoxFuture<'a, Result<Vec<IslandVersion>, Error>> {
        async move {
            let versions
                = resolvers::pypi::candidate_versions(ctx, ident).await?;

            let candidates = versions.into_iter()
                .map(|version| IslandVersion(Locator::new(ident.clone(), PypiShorthandReference {
                    version,
                    url: None,
                }.into())))
                .collect();

            Ok(candidates)
        }.boxed_local()
    }

    /// Pre-releases are only picked when no final release matches.
    fn pick<'a>(&self, candidates: &'a [IslandVersion], set: &IslandVersionSet) -> Option<&'a IslandVersion> {
        let stable = candidates.iter()
            .find(|candidate| candidate.pypi_version().map_or(false, |version| !version.any_prerelease()) && set.contains(candidate));

        stable.or_else(|| candidates.iter().find(|candidate| set.contains(candidate)))
    }

    /// The island's `pypiConstraints` (uv's constraint-dependencies).
    fn accepts(&self, ctx: &InstallContext<'_>, ident: &Ident, version: &IslandVersion) -> bool {
        let pypi_version = match &version.0.reference {
            Reference::PypiShorthand(params) if params.url.is_none() => &params.version,
            Reference::PypiRegistry(params) if params.url.is_none() => &params.version,
            _ => return true,
        };

        resolvers::pypi::satisfies_constraints(ctx, ident, pypi_version)
    }

    fn resolve<'a>(&self, ctx: &'a InstallContext<'a>, locator: &'a Locator) -> LocalBoxFuture<'a, Result<Option<Resolution>, Error>> {
        async move {
            let Some(params) = Self::registry_params(locator) else {
                return Ok(None);
            };

            let result
                = resolvers::pypi::resolve_locator(ctx, locator, &params).await?;

            Ok(Some(result.resolution))
        }.boxed_local()
    }

    fn resolve_feature<'a>(&self, ctx: &'a InstallContext<'a>, locator: &'a Locator, feature: &'a str) -> LocalBoxFuture<'a, Result<Option<Resolution>, Error>> {
        async move {
            let Some(params) = Self::registry_params(locator) else {
                return Ok(None);
            };

            let result
                = resolvers::pypi::resolve_locator_extra(ctx, locator, &params, feature).await?;

            Ok(Some(result.resolution))
        }.boxed_local()
    }
}
