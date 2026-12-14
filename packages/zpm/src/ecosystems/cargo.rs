use std::borrow::Cow;

use zpm_primitives::{CargoRange, CargoRegistryReference, CargoShorthandReference, Descriptor, Ident, Locator, Range, Reference};

use crate::{
    ecosystems::{Ecosystem, EcosystemId},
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
    const ID: EcosystemId = EcosystemId::Cargo;

    type Range<'a> = &'a CargoRange;
    type Reference = CargoRegistryReference;
    type Inputs = ();

    fn fingerprint(project: Option<&Project>, _inputs: &()) -> Vec<String> {
        project.map(|project| vec![format!("cargo-registry:{}", project.config.settings.cargo_registry_server.value)])
            .unwrap_or_default()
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
