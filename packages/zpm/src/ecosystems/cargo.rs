use std::{borrow::Cow, collections::{BTreeMap, BTreeSet}};

use zpm_primitives::{CargoGitRange, CargoGitReference, CargoGitSource, CargoRange, CargoRegistryReference, CargoRequirement, CargoShorthandReference, Descriptor, EcosystemName, Ident, Locator, QualifiedReference, Range, Reference};
use zpm_utils::{FromFileString, Hash64, Path, ToFileString};

use crate::{
    cargo::{
        git,
        index::normalize_registry_url,
        requirement::RequirementSet,
        summary::{CrateSummary, declare_dependencies, git_crate_slot, git_slot_source, git_version_set, line_version, path_crate_locator, path_crate_slot},
        workspace::PathCrate,
    },
    ecosystems::{BareRange, DependencySlot, Ecosystem, Requirements, SolvedLocator, SolvedPackage},
    error::Error,
    fetchers,
    install::{FetchResult, InstallContext, IntoResolutionResult, ResolutionResult},
    island::ResolvedIsland,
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

    /// The crates that the crates of the project reach through `path =`,
    /// which their manifest describes.
    pub path_crates: BTreeMap<Ident, PathCrate>,

    /// The commits of the git repositories that the lockfile already has
    /// crates from.
    pub locked_commits: BTreeMap<CargoGitSource, String>,
}

/// What a dependency asks for.
#[derive(Clone, Copy, Debug)]
pub enum CargoDependencyRange<'a> {
    /// The versions of a crate of crates.io.
    Registry(&'a CargoRange),

    /// The crate of a folder, relative to the project root (cf
    /// `path_crate_locator`).
    Path(&'a str),

    /// A crate of a git repository.
    Git(&'a CargoGitRange),
}

/// A version of a crate.
#[derive(Clone, Debug)]
pub enum CargoReference {
    /// From crates.io, which its index describes.
    Registry(CargoRegistryReference),

    /// Read in place (cf `path_crate_locator`).
    Path {ident: Ident, path: Path},

    /// From a git repository, at a given commit.
    Git {locator: Locator, params: CargoGitReference},
}

impl CargoInputs {
    fn path_crate(&self, ident: &Ident) -> Result<&PathCrate, Error> {
        self.path_crates.get(ident)
            .ok_or_else(|| Error::InvalidResolution(format!("{} isn't a crate that the island reaches through `path =`", ident.as_str())))
    }
}

/// The crates of crates.io and of the git repositories (`cargo:` ranges).
pub struct CargoEcosystem;

impl Ecosystem for CargoEcosystem {
    const ID: EcosystemName = EcosystemName::Cargo;

    type Range<'a> = CargoDependencyRange<'a>;
    type Reference = CargoReference;
    type Inputs = CargoInputs;

    fn island_inputs(project: &Project, inputs: &CargoInputs, island: &ResolvedIsland) -> CargoInputs {
        match island.manifests.crates() {
            Some(crates) => CargoInputs {
                registry: Some(normalize_registry_url(&project.config.settings.cargo_registry_server.value)),
                rust_versions: crates.workspace.preferred_rust_versions(),
                links: crates.summaries.iter()
                    .filter_map(|(ident, summary)| Some((ident.clone(), summary.links()?.to_string())))
                    .collect(),
                path_crates: crates.path_crates.clone(),
                locked_commits: inputs.locked_commits.clone(),
            },

            None => inputs.clone(),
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

        for (ident, path_crate) in &inputs.path_crates {
            parts.push(format!("path-crate:{}={}:{}", ident.as_str(), path_crate.path.to_file_string(), Hash64::from_data(format!("{:?}", path_crate.summary).as_bytes()).to_file_string()));
        }

        parts
    }

    fn qualify_range(range: &BareRange<'_>) -> Result<Range, String> {
        let requirement = CargoRequirement::from_file_string(range.source())
            .map_err(|err| err.to_string())?;

        Ok(CargoRange {ident: None, requirement, parameters: None}.into())
    }

    /// The Cargo.toml files don't declare ranges, but requirements in their
    /// own syntax (cf `CargoTomlHost`).
    fn unqualify_range(_range: &Range) -> Option<Range> {
        None
    }

    /// What a `cargo:` range can't say; the crates of git repositories have
    /// theirs, which keep the URL the way Cargo wants it.
    fn accepts_location(range: &Range) -> Result<(), String> {
        let source = match range {
            Range::Git(_) => return Err("the crates of git repositories are written `cargo:git+<url>`".to_string()),
            Range::Url(_) | Range::Tarball(_) => "archives",
            Range::Folder(_) | Range::Link(_) | Range::Portal(_) => "folders",
            _ => "there",
        };

        Err(format!("crates can't come from {} yet", source))
    }

    fn range(range: &Range) -> Option<CargoDependencyRange<'_>> {
        match range {
            Range::Cargo(params) => Some(CargoDependencyRange::Registry(params)),
            Range::CargoGit(params) => Some(CargoDependencyRange::Git(params)),

            Range::Qualified(params) if params.ecosystem == EcosystemName::Cargo => match &*params.inner {
                Range::Portal(portal) => Some(CargoDependencyRange::Path(&portal.path)),
                _ => None,
            },

            _ => None,
        }
    }

    fn reference(locator: &Locator) -> Option<Cow<'_, CargoReference>> {
        match &locator.reference {
            Reference::CargoRegistry(params) => Some(Cow::Owned(CargoReference::Registry(params.clone()))),

            Reference::CargoShorthand(params) => Some(Cow::Owned(CargoReference::Registry(CargoRegistryReference {
                ident: locator.ident.clone(),
                version: params.version.clone(),
            }))),

            Reference::CargoGit(params) => Some(Cow::Owned(CargoReference::Git {
                locator: locator.clone(),
                params: params.clone(),
            })),

            Reference::Qualified(params) if params.ecosystem == EcosystemName::Cargo => match &*params.inner {
                Reference::Portal(portal) => Some(Cow::Owned(CargoReference::Path {
                    ident: locator.ident.clone(),
                    path: Path::from_file_string(&portal.path).ok()?,
                })),

                _ => None,
            },

            _ => None,
        }
    }

    /// The aliases are left out: the solver would mistake the crate for the
    /// one its name belongs to. This only matters for the dependencies of
    /// the packages of other ecosystems; those of the crates tell which
    /// crate they're about (cf `requirements`).
    fn version_set(range: &CargoDependencyRange<'_>) -> Option<IslandVersionSet> {
        let range = match range {
            CargoDependencyRange::Registry(range) => range,
            CargoDependencyRange::Git(range) => return range.ident.is_none().then(|| git_version_set(range.requirement.as_ref())),
            CargoDependencyRange::Path(_) => return None,
        };

        if range.ident.is_some() {
            return None;
        }

        Some(IslandVersionSet::Cargo(RequirementSet::new(&range.requirement).versions))
    }

    fn owns_version_set(set: &IslandVersionSet) -> bool {
        matches!(set, IslandVersionSet::Cargo(_))
    }

    /// The versions Cargo considers compatible with each other, of which
    /// it accepts a single one.
    fn slot(version: &IslandVersion) -> IslandSlot {
        match Self::reference(&version.0).as_deref() {
            Some(CargoReference::Registry(reference)) => IslandSlot(reference.version.compatibility_line()),
            Some(CargoReference::Path {path, ..}) => path_crate_slot(path),
            Some(CargoReference::Git {params, ..}) => git_crate_slot(&params.source),
            None => IslandSlot::default(),
        }
    }

    fn slot_version(ident: &Ident, slot: &IslandSlot) -> Option<IslandVersion> {
        if let Some(path) = slot.0.strip_prefix("path:") {
            return Some(IslandVersion(path_crate_locator(ident, &Path::from_file_string(path).ok()?)));
        }

        // The ranges that could use one always name it
        if git_slot_source(slot).is_some() {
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

            Reference::CargoGit(params) => IslandVersion(Locator::new(version.0.ident.clone(), QualifiedReference {
                ecosystem: EcosystemName::Cargo,
                inner: Box::new(params.clone().into()),
            }.into())),

            _ => version.clone(),
        }
    }

    /// A crate can be there in several versions; a dependency asks for the
    /// one of its compatibility line, or for the one the solver picked when
    /// its requirement spans several lines. The aliases name their crate.
    fn dependency_slot(ident: &Ident, range: &CargoDependencyRange<'_>) -> DependencySlot {
        let range = match range {
            CargoDependencyRange::Registry(range) => range,

            CargoDependencyRange::Path(path) => return DependencySlot::Package(IslandPackageKey {
                ident: ident.clone(),
                slot: IslandSlot(format!("path:{}", path)),
            }),

            CargoDependencyRange::Git(range) => return DependencySlot::Package(IslandPackageKey {
                ident: range.ident.clone().unwrap_or_else(|| ident.clone()),
                slot: git_crate_slot(&range.source),
            }),
        };

        let ident = range.ident.clone()
            .unwrap_or_else(|| ident.clone());

        match RequirementSet::new(&range.requirement).line {
            Some(line) => DependencySlot::Package(IslandPackageKey {ident, slot: IslandSlot(line)}),
            None => DependencySlot::Choice(SlotChoice {ident, range: range.requirement.to_file_string()}),
        }
    }

    /// The crates are only asked for by the ranges of their dependents.
    fn solved_locator(locator: &Locator, _reference: &CargoReference) -> SolvedLocator {
        SolvedLocator {
            locator: locator.clone(),
            descriptor: None,
            version: Default::default(),
        }
    }

    /// What a crate depends on follows from the features of the whole
    /// island, which are only known once it's solved.
    async fn solved_resolution(ctx: &InstallContext<'_>, solved_locator: &SolvedLocator, reference: &CargoReference, solved: SolvedPackage) -> Result<Resolution, Error> {
        match reference {
            CargoReference::Registry(reference) => {
                let entry
                    = resolvers::cargo::find_entry(ctx, &reference.ident, &reference.version).await?;

                resolvers::cargo::build_resolution(solved_locator.locator.clone(), &entry, &solved.features)
            },

            CargoReference::Path {ident, ..} => {
                let path_crate
                    = ctx.ecosystems.cargo.path_crate(ident)?;

                let mut resolution
                    = Resolution::new_empty(solved_locator.locator.clone(), path_crate.package.version.to_lossy_semver());

                resolution.dependencies
                    = declare_dependencies(&path_crate.summary.active_dependencies(&solved.features))?.into_iter()
                        .map(|(descriptor, _)| (descriptor.ident.clone(), descriptor))
                        .collect();

                Ok(resolution)
            },

            CargoReference::Git {locator, params} => {
                resolvers::cargo::build_git_resolution(ctx, locator, params, &solved.features).await
            },
        }
    }

    fn is_missing_package(error: &Error) -> bool {
        matches!(error, Error::CrateNotFound(..) | Error::MisspelledCrate(..) | Error::CrateNotInRepository(..))
    }

    async fn requirements(ctx: &InstallContext<'_>, reference: &CargoReference, feature: Option<&str>) -> Result<Requirements, Error> {
        let summary = match reference {
            CargoReference::Registry(reference) => {
                let entry
                    = resolvers::cargo::find_entry(ctx, &reference.ident, &reference.version).await?;

                match CrateSummary::from_index_entry(&entry) {
                    Ok(summary) => summary,
                    Err(reason) => return Ok(Requirements::Unavailable(reason)),
                }
            },

            CargoReference::Path {ident, ..} => {
                ctx.ecosystems.cargo.path_crate(ident)?.summary.clone()
            },

            CargoReference::Git {locator, params} => {
                git::describe_crate(ctx, locator, &params.source).await?.summary.clone()
            },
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

    fn candidates_slot(slot: &IslandSlot) -> Option<IslandSlot> {
        git_slot_source(slot).map(|_| slot.clone())
    }

    /// The crates of a repository are all from the same commit.
    fn is_shared_slot(slot: &IslandSlot) -> bool {
        git_slot_source(slot).is_some()
    }

    fn lock_inputs(inputs: &mut CargoInputs, locators: &[&Locator]) {
        for locator in locators {
            if let Reference::CargoGit(params) = &locator.reference {
                inputs.locked_commits.insert(params.source.clone(), params.commit.clone());
            }
        }
    }

    async fn candidates(ctx: &InstallContext<'_>, ident: &Ident, slot: Option<&IslandSlot>) -> Result<Vec<IslandVersion>, Error> {
        if let Some(source) = slot.and_then(git_slot_source) {
            let (commit, versions)
                = git::candidate_versions(ctx, &source, ident).await?;

            let candidates = versions.into_iter()
                .map(|version| IslandVersion(Locator::new(ident.clone(), CargoGitReference {
                    source: source.clone(),
                    commit: commit.clone(),
                    version,
                }.into())))
                .collect();

            return Ok(candidates);
        }

        let versions
            = resolvers::cargo::candidate_versions(ctx, ident).await?;

        let candidates = versions.into_iter()
            .map(|version| IslandVersion(Locator::new(ident.clone(), CargoShorthandReference {version}.into())))
            .collect();

        Ok(candidates)
    }

    async fn resolve_descriptor<'a>(ctx: &InstallContext<'_>, descriptor: &'a Descriptor, range: &CargoDependencyRange<'a>) -> Result<ResolutionResult, Error> {
        match range {
            CargoDependencyRange::Registry(range) => resolvers::cargo::resolve_descriptor(ctx, descriptor, range).await,
            CargoDependencyRange::Path(_) | CargoDependencyRange::Git(_) => Err(Error::Unsupported),
        }
    }

    /// The crates read in place are resolved and fetched as the `portal:`
    /// packages they are (cf `resolvers::qualified`).
    async fn resolve_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &CargoReference) -> Result<ResolutionResult, Error> {
        match reference {
            CargoReference::Registry(reference) => resolvers::cargo::resolve_locator(ctx, locator, reference).await,
            CargoReference::Git {params, ..} => resolvers::cargo::build_git_resolution(ctx, locator, params, &BTreeSet::new()).await?.into_resolution_result(ctx),
            CargoReference::Path {..} => Err(Error::UnsupportedLocator(locator.clone())),
        }
    }

    fn try_fetch_locator_sync(ctx: &InstallContext<'_>, locator: &Locator, reference: &CargoReference, is_mock_request: bool) -> Result<Option<FetchResult>, Error> {
        match reference {
            CargoReference::Registry(reference) => fetchers::cargo::try_fetch_locator_sync(ctx, locator, reference, is_mock_request),
            CargoReference::Git {params, ..} => fetchers::cargo_git::try_fetch_locator_sync(ctx, locator, params, is_mock_request),
            CargoReference::Path {..} => Ok(None),
        }
    }

    async fn fetch_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &CargoReference, is_mock_request: bool) -> Result<FetchResult, Error> {
        match reference {
            CargoReference::Registry(reference) => fetchers::cargo::fetch_locator(ctx, locator, reference, is_mock_request).await,
            CargoReference::Git {params, ..} => fetchers::cargo_git::fetch_locator(ctx, locator, params, is_mock_request).await,
            CargoReference::Path {..} => Err(Error::UnsupportedLocator(locator.clone())),
        }
    }
}
