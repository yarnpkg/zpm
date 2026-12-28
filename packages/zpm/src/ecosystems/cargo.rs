use std::{borrow::Cow, collections::{BTreeMap, BTreeSet}};

use zpm_primitives::{CargoGitReference, CargoRange, CargoRegistryReference, CargoRequirement, CargoShorthandReference, Descriptor, EcosystemName, Ident, Locator, QualifiedReference, Range, Reference};
use zpm_utils::{FromFileString, ToFileString};

use crate::{
    cargo::{
        index::normalize_registry_url,
        repository::IslandGitSources,
        requirement::RequirementSet,
        summary::{accepted_versions, line_version, slot_source, source_slot},
    },
    ecosystems::{BareRange, DependencySlot, Ecosystem, Requirements, SolvedLocator, SolvedPackage},
    error::Error,
    fetchers,
    install::{FetchResult, InstallContext, ResolutionResult},
    island::ResolvedIsland,
    island_provider::LockedVersions,
    island_types::{IslandPackageKey, IslandSlot, IslandVersion, IslandVersionSet, SlotChoice},
    project::Project,
    resolvers::{self, Resolution},
};

/// What an island resolves its crates with, besides their dependencies.
#[derive(Clone, Debug, Default)]
pub struct CargoInputs {
    /// The registry the crates come from. Only the Cargo islands have one,
    /// so that it isn't part of what the other ones are resolved with.
    pub registry: Option<String>,

    /// The versions of Rust that the crates should support, if possible (cf
    /// `CargoWorkspace::preferred_rust_versions`).
    pub rust_versions: Vec<(u64, u64, u64)>,

    /// The native library each crate of the project links to.
    pub links: BTreeMap<Ident, String>,

    /// The repositories some of the crates come from.
    pub git_sources: IslandGitSources,
}

/// Where a crate comes from.
#[derive(Clone, Debug)]
pub enum CrateReference {
    Registry(CargoRegistryReference),
    Git(Ident, CargoGitReference),
}

/// The crates of crates.io and of the git repositories (`cargo:` ranges).
pub struct CargoEcosystem;

impl Ecosystem for CargoEcosystem {
    const ID: EcosystemName = EcosystemName::Cargo;

    type Range<'a> = &'a CargoRange;
    type Reference = CrateReference;
    type Inputs = CargoInputs;

    fn island_inputs(project: &Project, inputs: &CargoInputs, island: &ResolvedIsland) -> CargoInputs {
        let Some(crates) = island.manifests.crates() else {
            return inputs.clone();
        };

        // Their manifests already agree on how to write them
        let git_sources
            = IslandGitSources::default();

        for source in crates.summaries.values().flat_map(|summary| summary.git_sources()) {
            git_sources.spell(source);
        }

        CargoInputs {
            registry: Some(normalize_registry_url(&project.config.settings.cargo_registry_server.value)),
            rust_versions: crates.workspace.preferred_rust_versions(),
            links: crates.summaries.iter()
                .filter_map(|(ident, summary)| Some((ident.clone(), summary.links()?.to_string())))
                .collect(),
            git_sources,
        }
    }

    /// The crates of a repository are all on the same commit, so refreshing
    /// one of them refreshes the others.
    fn settle_locked_versions(inputs: &CargoInputs, locked_versions: &mut LockedVersions, refreshed_idents: &BTreeSet<Ident>) {
        let refreshed_sources = locked_versions.packages.values()
            .filter(|locator| refreshed_idents.contains(&locator.ident))
            .filter_map(|locator| match &locator.reference {
                Reference::CargoGit(params) => Some(params.source.canonical()),
                _ => None,
            })
            .collect::<BTreeSet<_>>();

        for (key, locator) in std::mem::take(&mut locked_versions.packages) {
            let Reference::CargoGit(params) = &locator.reference else {
                locked_versions.packages.insert(key, locator);
                continue;
            };

            if refreshed_sources.contains(&params.source.canonical()) {
                continue;
            }

            if let Some(source) = inputs.git_sources.lock(&params.source, &params.commit) {
                locked_versions.lock(&Locator::new(locator.ident.clone(), CargoGitReference {source, ..params.clone()}.into()));
            }
        }
    }

    fn fingerprint(_project: Option<&Project>, inputs: &CargoInputs) -> Vec<String> {
        let mut parts
            = Vec::new();

        if let Some(registry) = &inputs.registry {
            parts.push(format!("cargo-registry:{}", registry));
        }

        for (major, minor, patch) in &inputs.rust_versions {
            parts.push(format!("rust-version:{}.{}.{}", major, minor, patch));
        }

        for (ident, links) in &inputs.links {
            parts.push(format!("links:{}={}", ident.as_str(), links));
        }

        parts
    }

    fn qualify_range(range: &BareRange<'_>) -> Result<Range, String> {
        let requirement = CargoRequirement::from_file_string(range.source())
            .map_err(|err| err.to_string())?;

        Ok(CargoRange {ident: None, requirement, source: None, parameters: None}.into())
    }

    /// The Cargo.toml files don't declare ranges, but requirements in their
    /// own syntax (cf `CargoTomlHost`).
    fn unqualify_range(_range: &Range) -> Option<Range> {
        None
    }

    /// The crates of the git repositories have their own ranges, as they're
    /// known by their name rather than by where they are.
    fn accepts_location(range: &Range) -> Result<(), String> {
        let source = match range {
            Range::Git(_) => return Err("the git repositories of crates are written as `cargo:#git=<url>`".to_string()),
            Range::Url(_) | Range::Tarball(_) => "archives",
            Range::Folder(_) | Range::Link(_) | Range::Portal(_) => "folders",
            _ => "there",
        };

        Err(format!("crates can't come from {} yet", source))
    }

    fn range(range: &Range) -> Option<&CargoRange> {
        match range {
            Range::Cargo(params) => Some(params),
            _ => None,
        }
    }

    fn reference(locator: &Locator) -> Option<Cow<'_, CrateReference>> {
        let reference = match &locator.reference {
            Reference::CargoRegistry(params) => CrateReference::Registry(params.clone()),

            Reference::CargoShorthand(params) => CrateReference::Registry(CargoRegistryReference {
                ident: locator.ident.clone(),
                version: params.version.clone(),
            }),

            Reference::CargoGit(params) => CrateReference::Git(locator.ident.clone(), params.clone()),

            _ => return None,
        };

        Some(Cow::Owned(reference))
    }

    /// The aliases are left out: the solver would mistake the crate for the
    /// one its name belongs to. This only matters for the dependencies of
    /// the packages of other ecosystems; those of the crates tell which
    /// crate they're about (cf `requirements`).
    fn version_set(range: &&CargoRange) -> Option<IslandVersionSet> {
        if range.ident.is_some() {
            return None;
        }

        Some(IslandVersionSet::Cargo(accepted_versions(&range.requirement, range.source.as_ref())))
    }

    fn owns_version_set(set: &IslandVersionSet) -> bool {
        matches!(set, IslandVersionSet::Cargo(_))
    }

    /// The versions Cargo considers compatible with each other, of which
    /// it accepts a single one. It doesn't mix the crates of a repository
    /// with those of the registry.
    fn slot(version: &IslandVersion) -> IslandSlot {
        match &version.0.reference {
            Reference::CargoShorthand(params) => IslandSlot(params.version.compatibility_line()),
            Reference::CargoGit(params) => source_slot(&params.source),
            _ => IslandSlot::default(),
        }
    }

    fn slot_version(ident: &Ident, slot: &IslandSlot) -> Option<IslandVersion> {
        if slot_source(slot).is_some() {
            return None;
        }

        let reference = CargoShorthandReference {
            version: line_version(&slot.0),
        };

        Some(IslandVersion(Locator::new(ident.clone(), reference.into())))
    }

    /// The slots are lines of versions (`0.8` is lower than `0.10`).
    fn slot_key(slot: &IslandSlot) -> Vec<u64> {
        slot.0.split('.')
            .filter_map(|number| number.parse().ok())
            .collect()
    }

    /// The versions of the crates named by their own name only make sets of
    /// versions, which don't tell the crates apart (cf
    /// `IslandVersion::crate_version`).
    fn exclusive_version(version: &IslandVersion) -> IslandVersion {
        match &version.0.reference {
            Reference::CargoShorthand(params) => IslandVersion(Locator::new(version.0.ident.clone(), CargoRegistryReference {
                ident: version.0.ident.clone(),
                version: params.version.clone(),
            }.into())),

            Reference::CargoGit(_) => IslandVersion(Locator::new(version.0.ident.clone(), QualifiedReference {
                ecosystem: EcosystemName::Cargo,
                inner: Box::new(version.0.reference.clone()),
            }.into())),

            _ => version.clone(),
        }
    }

    /// A crate can be there in several versions; a dependency asks for the
    /// one of its compatibility line, or for the one the solver picked when
    /// its requirement spans several lines. The aliases name their crate, and
    /// a repository only has a version of each.
    fn dependency_slot(ident: &Ident, range: &&CargoRange) -> DependencySlot {
        let ident = range.ident.clone()
            .unwrap_or_else(|| ident.clone());

        if let Some(source) = &range.source {
            return DependencySlot::Package(IslandPackageKey {ident, slot: source_slot(source)});
        }

        match RequirementSet::new(&range.requirement).line {
            Some(line) => DependencySlot::Package(IslandPackageKey {ident, slot: IslandSlot(line)}),
            None => DependencySlot::Choice(SlotChoice {ident, range: range.requirement.to_file_string()}),
        }
    }

    /// The crates are only asked for by the ranges of their dependents.
    fn solved_locator(locator: &Locator, _reference: &CrateReference) -> SolvedLocator {
        SolvedLocator {
            locator: locator.clone(),
            descriptor: None,
            version: Default::default(),
        }
    }

    /// What a crate depends on follows from the features of the whole
    /// island, which are only known once it's solved.
    async fn solved_resolution(ctx: &InstallContext<'_>, solved_locator: &SolvedLocator, reference: &CrateReference, solved: SolvedPackage) -> Result<Resolution, Error> {
        resolvers::cargo::build_resolution(ctx, solved_locator.locator.clone(), reference, &solved.features).await
    }

    fn is_missing_package(error: &Error) -> bool {
        matches!(error, Error::CrateNotFound(..) | Error::MisspelledCrate(..) | Error::RepositoryCrateNotFound(..))
    }

    async fn requirements(ctx: &InstallContext<'_>, reference: &CrateReference, feature: Option<&str>) -> Result<Requirements, Error> {
        let summary = match resolvers::cargo::find_summary(ctx, reference).await? {
            Ok(summary) => summary,
            Err(reason) => return Ok(Requirements::Unavailable(reason)),
        };

        let requirements = match feature {
            Some(feature) => match summary.feature_requirements(feature) {
                Some(requirements) => requirements,
                None => return Ok(Requirements::Unavailable(format!("it doesn't have the feature `{}`", feature))),
            },

            None => summary.requirements(&BTreeSet::new()),
        };

        Ok(Requirements::Known(requirements))
    }

    /// A repository only has the crates of its current commit.
    fn candidates_slot(slot: &IslandSlot) -> IslandSlot {
        match slot_source(slot) {
            Some(_) => slot.clone(),
            None => IslandSlot::default(),
        }
    }

    async fn candidates(ctx: &InstallContext<'_>, key: &IslandPackageKey) -> Result<Vec<IslandVersion>, Error> {
        if let Some(source) = slot_source(&key.slot) {
            let references
                = resolvers::cargo::repository_candidates(ctx, &key.ident, &source).await?;

            return Ok(references.into_iter()
                .map(|reference| IslandVersion(Locator::new(key.ident.clone(), reference.into())))
                .collect());
        }

        let versions
            = resolvers::cargo::candidate_versions(ctx, &key.ident).await?;

        let candidates = versions.into_iter()
            .map(|version| IslandVersion(Locator::new(key.ident.clone(), CargoShorthandReference {version}.into())))
            .collect();

        Ok(candidates)
    }

    async fn resolve_descriptor<'a>(ctx: &InstallContext<'_>, descriptor: &'a Descriptor, range: &&'a CargoRange) -> Result<ResolutionResult, Error> {
        resolvers::cargo::resolve_descriptor(ctx, descriptor, range).await
    }

    async fn resolve_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &CrateReference) -> Result<ResolutionResult, Error> {
        resolvers::cargo::resolve_locator(ctx, locator, reference).await
    }

    fn try_fetch_locator_sync(ctx: &InstallContext<'_>, locator: &Locator, reference: &CrateReference, is_mock_request: bool) -> Result<Option<FetchResult>, Error> {
        fetchers::cargo::try_fetch_locator_sync(ctx, locator, reference, is_mock_request)
    }

    async fn fetch_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &CrateReference, is_mock_request: bool) -> Result<FetchResult, Error> {
        fetchers::cargo::fetch_locator(ctx, locator, reference, is_mock_request).await
    }
}
