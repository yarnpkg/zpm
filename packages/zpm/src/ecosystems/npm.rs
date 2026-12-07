use std::borrow::Cow;

use zpm_primitives::{AnonymousSemverRange, AnonymousTagRange, Ident, JsrSemverRange, JsrTagRange, Locator, Range, Reference, Registry, RegistryReference, RegistrySemverRange, RegistryTagRange};

use crate::{
    ecosystems::{Ecosystem, EcosystemId},
    error::Error,
    install::{InstallContext, ResolutionResult},
    island_types::{IslandVersion, IslandVersionSet},
    resolvers,
};

pub struct NpmEcosystem;

/// The ranges resolved against the npm registry: those that don't name
/// any protocol, those naming the `npm:` one, and those naming the `jsr:`
/// one (whose packages the npm registry of JSR serves).
pub enum NpmRange<'a> {
    AnonymousSemver(&'a AnonymousSemverRange),
    AnonymousTag(&'a AnonymousTagRange),
    RegistrySemver(&'a RegistrySemverRange),
    RegistryTag(&'a RegistryTagRange),
    JsrSemver(&'a JsrSemverRange),
    JsrTag(&'a JsrTagRange),
}

impl Ecosystem for NpmEcosystem {
    const ID: EcosystemId = EcosystemId::Npm;

    type Range<'a> = NpmRange<'a>;
    type Reference = RegistryReference;

    fn range(range: &Range) -> Option<NpmRange<'_>> {
        match range {
            Range::AnonymousSemver(params) => Some(NpmRange::AnonymousSemver(params)),
            Range::AnonymousTag(params) => Some(NpmRange::AnonymousTag(params)),
            Range::RegistrySemver(params) => Some(NpmRange::RegistrySemver(params)),
            Range::RegistryTag(params) => Some(NpmRange::RegistryTag(params)),
            Range::JsrSemver(params) => Some(NpmRange::JsrSemver(params)),
            Range::JsrTag(params) => Some(NpmRange::JsrTag(params)),
            _ => None,
        }
    }

    fn reference(locator: &Locator) -> Option<Cow<'_, RegistryReference>> {
        match &locator.reference {
            Reference::Registry(params) => Some(Cow::Borrowed(params)),

            Reference::Shorthand(params) => Some(Cow::Owned(RegistryReference {
                ident: locator.ident.clone(),
                version: params.version.clone(),
                url: None,
            })),

            _ => None,
        }
    }

    fn version_set(range: &NpmRange<'_>) -> Option<IslandVersionSet> {
        match range {
            NpmRange::AnonymousSemver(params)
                => Some(IslandVersionSet::from_semver_range(&params.range)),

            NpmRange::RegistrySemver(params)
                => Some(IslandVersionSet::from_semver_range(&params.range)),

            _ => None,
        }
    }

    async fn candidates(ctx: &InstallContext<'_>, ident: &Ident) -> Result<Vec<IslandVersion>, Error> {
        let versions
            = resolvers::resolve_versions(ctx, &Registry::Npm(ident.clone())).await?;

        // The registry lists them in ascending order; the highest ones
        // are tried first
        Ok(versions.into_iter().rev().map(IslandVersion).collect())
    }

    async fn resolve_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &RegistryReference) -> Result<ResolutionResult, Error> {
        resolvers::npm::resolve_locator(ctx, locator, reference).await
    }
}
