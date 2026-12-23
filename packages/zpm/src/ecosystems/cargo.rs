use std::borrow::Cow;

use zpm_primitives::{CargoRange, CargoRegistryReference, CargoRequirement, CargoShorthandReference, Descriptor, EcosystemName, Ident, Locator, Range, Reference};
use zpm_utils::FromFileString;

use crate::{
    cargo::index::normalize_registry_url,
    ecosystems::{BareRange, Ecosystem},
    error::Error,
    fetchers,
    install::{FetchResult, InstallContext, ResolutionResult},
    island_types::{IslandVersion, IslandVersionSet},
    project::Project,
    resolvers,
};

/// The crates of crates.io (`cargo:` ranges).
pub struct CargoEcosystem;

impl Ecosystem for CargoEcosystem {
    const ID: EcosystemName = EcosystemName::Cargo;

    type Range<'a> = &'a CargoRange;
    type Reference = CargoRegistryReference;
    type Inputs = ();

    fn fingerprint(project: Option<&Project>, _inputs: &()) -> Vec<String> {
        project.map(|project| vec![format!("cargo-registry:{}", normalize_registry_url(&project.config.settings.cargo_registry_server.value))])
            .unwrap_or_default()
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

    /// The crates only come from crates.io for now.
    fn accepts_location(range: &Range) -> Result<(), String> {
        let source = match range {
            Range::Git(_) => "git repositories",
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

    fn reference(locator: &Locator) -> Option<Cow<'_, CargoRegistryReference>> {
        match &locator.reference {
            Reference::CargoRegistry(params) => Some(Cow::Borrowed(params)),

            Reference::CargoShorthand(params) => Some(Cow::Owned(CargoRegistryReference {
                ident: locator.ident.clone(),
                version: params.version.clone(),
            })),

            _ => None,
        }
    }

    /// The solver doesn't know Cargo's versions yet; the crates get the
    /// version their range resolves to.
    fn version_set(_range: &&CargoRange) -> Option<IslandVersionSet> {
        None
    }

    async fn candidates(ctx: &InstallContext<'_>, ident: &Ident) -> Result<Vec<IslandVersion>, Error> {
        let versions
            = resolvers::cargo::candidate_versions(ctx, ident).await?;

        let candidates = versions.into_iter()
            .map(|version| IslandVersion(Locator::new(ident.clone(), CargoShorthandReference {version}.into())))
            .collect();

        Ok(candidates)
    }

    async fn resolve_descriptor<'a>(ctx: &InstallContext<'_>, descriptor: &'a Descriptor, range: &&'a CargoRange) -> Result<ResolutionResult, Error> {
        resolvers::cargo::resolve_descriptor(ctx, descriptor, range).await
    }

    async fn resolve_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &CargoRegistryReference) -> Result<ResolutionResult, Error> {
        resolvers::cargo::resolve_locator(ctx, locator, reference).await
    }

    fn try_fetch_locator_sync(ctx: &InstallContext<'_>, locator: &Locator, reference: &CargoRegistryReference, is_mock_request: bool) -> Result<Option<FetchResult>, Error> {
        fetchers::cargo::try_fetch_locator_sync(ctx, locator, reference, is_mock_request)
    }

    async fn fetch_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &CargoRegistryReference, is_mock_request: bool) -> Result<FetchResult, Error> {
        fetchers::cargo::fetch_locator(ctx, locator, reference, is_mock_request).await
    }
}
