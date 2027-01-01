use std::borrow::Cow;

use zpm_primitives::{Descriptor, EcosystemName, Ident, Locator, PypiRegistryReference, PypiShorthandReference, PypiSpecifierRange, PypiSpecifierSet, PypiTagRange, Range, Reference, canonicalize_pypi_name};
use zpm_utils::{FromFileString, ToFileString};

use crate::{
    ecosystems::{BareRange, Ecosystem},
    error::Error,
    fetchers,
    install::{FetchResult, InstallContext, ResolutionResult},
    island::ResolvedIsland,
    island_types::{IslandSlot, IslandVersion, IslandVersionSet},
    project::Project,
    python_env::PythonTargets,
    resolvers,
};

pub struct PypiEcosystem;

#[derive(Clone, Debug, Default)]
pub struct PypiInputs {
    /// The Python version packages are resolved for, when it isn't the
    /// one of the `pythonVersion` setting: the `.python-version` files
    /// and the islands override it.
    pub python_version: Option<String>,

    /// PEP 508 requirements restricting the versions candidates may have
    /// (the `pypiConstraints` of the islands).
    pub constraints: Vec<String>,
}

/// The ranges naming the `pypi:` protocol.
pub enum PypiRange<'a> {
    Specifier(&'a PypiSpecifierRange),
    Tag(&'a PypiTagRange),
}

impl PypiRange<'_> {
    fn has_extras(&self) -> bool {
        let parameters = match self {
            PypiRange::Specifier(params) => &params.parameters,
            PypiRange::Tag(params) => &params.parameters,
        };

        parameters.as_ref()
            .is_some_and(|parameters| parameters.extras.is_some())
    }
}

impl Ecosystem for PypiEcosystem {
    const ID: EcosystemName = EcosystemName::Pypi;

    type Range<'a> = PypiRange<'a>;
    type Reference = PypiRegistryReference;
    type Inputs = PypiInputs;

    /// Islands without a `pythonVersion` of their own use the one of
    /// their `.python-version`, then the one of the project.
    fn island_inputs(project: &Project, inputs: &PypiInputs, island: &ResolvedIsland) -> PypiInputs {
        let definition
            = project.config.settings.unstable_islands.get(&island.id);

        let python_version = definition
            .and_then(|definition| definition.python_version.value.clone())
            .or_else(|| island.engine_python_version.clone())
            .or_else(|| inputs.python_version.clone());

        let constraints = definition
            .map(|definition| definition.pypi_constraints.iter().map(|constraint| constraint.value.clone()).collect())
            .unwrap_or_default();

        PypiInputs {
            python_version,
            constraints,
        }
    }

    fn fingerprint(project: Option<&Project>, inputs: &PypiInputs) -> Vec<String> {
        let mut parts = inputs.constraints.iter()
            .map(|constraint| format!("constraint:{}", constraint))
            .collect::<Vec<_>>();

        if let Some(project) = project {
            let targets
                = PythonTargets::from_config(&project.config, inputs.python_version.as_deref());

            parts.push(targets.fingerprint());
            parts.push(format!("registry:{}", project.config.settings.pypi_registry_server.value));
            parts.push(format!("age-gate:{:?}", project.config.settings.pypi_minimal_age_gate.value));

            for rule in &project.config.settings.package_rules {
                parts.push(format!("rule:{:?}:{:?}", rule.package_filter.value.as_ref().map(|filter| filter.to_file_string()), rule.pypi_registry_server.value));
            }
        }

        parts
    }

    /// PyPI doesn't tell `Foo_Bar` from `foo-bar`, but the lockfile does.
    fn canonicalize_ident(ident: &Ident) -> Ident {
        Ident::new(canonicalize_pypi_name(ident.as_str()))
    }

    fn qualify_range(range: &BareRange<'_>) -> Result<Range, String> {
        if range.source() == "latest" {
            return Ok(PypiTagRange {ident: None, tag: "latest".into(), parameters: None}.into());
        }

        let specifier = PypiSpecifierSet::from_file_string(range.source())
            .map_err(|err| err.to_string())?;

        Ok(PypiSpecifierRange {ident: None, specifier, parameters: None}.into())
    }

    fn unqualify_range(range: &Range) -> Option<Range> {
        // Everything else a `pypi:` range can have only exists with it
        let bare_range = match range {
            Range::PypiSpecifier(PypiSpecifierRange {ident: None, specifier, parameters: None}) => specifier.as_str(),
            Range::PypiTag(PypiTagRange {ident: None, tag, parameters: None}) => tag.as_str(),
            _ => return None,
        };

        Range::from_file_string(bare_range).ok()
            .filter(|range| BareRange::of(range).is_some())
    }

    fn range(range: &Range) -> Option<PypiRange<'_>> {
        match range {
            Range::PypiSpecifier(params) => Some(PypiRange::Specifier(params)),
            Range::PypiTag(params) => Some(PypiRange::Tag(params)),
            _ => None,
        }
    }

    fn reference(locator: &Locator) -> Option<Cow<'_, PypiRegistryReference>> {
        match &locator.reference {
            Reference::PypiRegistry(params) => Some(Cow::Borrowed(params)),

            Reference::PypiShorthand(params) => Some(Cow::Owned(PypiRegistryReference {
                ident: locator.ident.clone(),
                version: params.version.clone(),
                url: params.url.clone(),
            })),

            _ => None,
        }
    }

    fn features(range: &PypiRange<'_>) -> Vec<String> {
        let parameters = match range {
            PypiRange::Specifier(params) => &params.parameters,
            PypiRange::Tag(params) => &params.parameters,
        };

        parameters.iter()
            .flat_map(|parameters| parameters.extras.iter())
            .flat_map(|extras| extras.iter().map(|extra| extra.to_string()))
            .collect()
    }

    fn without_features(descriptor: &Descriptor, range: &PypiRange<'_>) -> Descriptor {
        if !range.has_extras() {
            return descriptor.clone();
        }

        let range = match range {
            PypiRange::Specifier(params) => Range::PypiSpecifier(PypiSpecifierRange {
                ident: params.ident.clone(),
                specifier: params.specifier.clone(),
                parameters: None,
            }),

            PypiRange::Tag(params) => Range::PypiTag(PypiTagRange {
                ident: params.ident.clone(),
                tag: params.tag.clone(),
                parameters: None,
            }),
        };

        Descriptor::new_bound(descriptor.ident.clone(), range, descriptor.parent.clone())
    }

    /// A PyPI requirement on a package that's a Python workspace of the
    /// project resolves to the workspace, whatever its range: uv does the
    /// same once a project gets the package from a local source (a project
    /// requiring `lib>=3.10` while a plugin brings the local `lib`).
    fn prefers_workspaces(range: &PypiRange<'_>) -> bool {
        matches!(range, PypiRange::Specifier(_))
    }

    /// PyPI specifier ranges (without alias nor platform selector) are
    /// solved natively, as PEP 440 version ranges.
    fn version_set(range: &PypiRange<'_>) -> Option<IslandVersionSet> {
        let PypiRange::Specifier(params) = range else {
            return None;
        };

        if params.ident.is_some() || params.parameters.as_ref().map_or(false, |parameters| parameters.platform.is_some()) {
            return None;
        }

        IslandVersionSet::from_pypi_specifier(&params.specifier)
    }

    fn owns_version_set(set: &IslandVersionSet) -> bool {
        matches!(set, IslandVersionSet::Pypi(_))
    }

    async fn candidates(ctx: &InstallContext<'_>, ident: &Ident, _slot: Option<&IslandSlot>) -> Result<Vec<IslandVersion>, Error> {
        let versions
            = resolvers::pypi::candidate_versions(ctx, ident).await?;

        let candidates = versions.into_iter()
            .map(|version| IslandVersion(Locator::new(ident.clone(), PypiShorthandReference {
                version,
                url: None,
            }.into())))
            .collect();

        Ok(candidates)
    }

    /// Pre-releases are only picked when no final release matches.
    fn pick<'a>(candidates: &'a [IslandVersion], set: &IslandVersionSet) -> Option<&'a IslandVersion> {
        use pubgrub::VersionSet;

        let stable = candidates.iter()
            .find(|candidate| candidate.pypi_version().map_or(false, |version| !version.any_prerelease()) && set.contains(candidate));

        stable.or_else(|| candidates.iter().find(|candidate| set.contains(candidate)))
    }

    /// The island's `pypiConstraints` (uv's constraint-dependencies);
    /// they don't apply to the packages pinned to an artifact.
    fn accepts(ctx: &InstallContext<'_>, ident: &Ident, reference: &PypiRegistryReference) -> bool {
        if reference.url.is_some() {
            return true;
        }

        resolvers::pypi::satisfies_constraints(ctx, ident, &reference.version)
    }

    async fn resolve_descriptor<'a>(ctx: &InstallContext<'_>, descriptor: &'a Descriptor, range: &PypiRange<'a>) -> Result<ResolutionResult, Error> {
        match range {
            PypiRange::Specifier(params)
                => resolvers::pypi::resolve_specifier_descriptor(ctx, descriptor, params).await,

            PypiRange::Tag(params)
                => resolvers::pypi::resolve_tag_descriptor(ctx, descriptor, params).await,
        }
    }

    async fn resolve_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &PypiRegistryReference) -> Result<ResolutionResult, Error> {
        resolvers::pypi::resolve_locator(ctx, locator, reference).await
    }

    async fn resolve_feature(ctx: &InstallContext<'_>, locator: &Locator, reference: &PypiRegistryReference, feature: &str) -> Result<Option<ResolutionResult>, Error> {
        let result
            = resolvers::pypi::resolve_locator_extra(ctx, locator, reference, feature).await?;

        Ok(Some(result))
    }

    fn try_fetch_locator_sync(ctx: &InstallContext<'_>, locator: &Locator, reference: &PypiRegistryReference, is_mock_request: bool) -> Result<Option<FetchResult>, Error> {
        fetchers::pypi::try_fetch_locator_sync(ctx, locator, reference, is_mock_request)
    }

    async fn fetch_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &PypiRegistryReference, is_mock_request: bool) -> Result<FetchResult, Error> {
        fetchers::pypi::fetch_locator(ctx, locator, reference, is_mock_request).await
    }
}
