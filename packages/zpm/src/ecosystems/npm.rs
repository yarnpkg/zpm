use std::borrow::Cow;

use zpm_primitives::{AnonymousSemverRange, AnonymousTagRange, Descriptor, EcosystemName, Ident, JsrSemverRange, JsrTagRange, Locator, Range, Reference, Registry, RegistryReference, RegistrySemverRange, RegistryTagRange, ShorthandReference};
use zpm_utils::ToFileString;

use crate::{
    ecosystems::{BareRange, Ecosystem, SolvedLocator},
    error::Error,
    fetchers,
    install::{FetchResult, InstallContext, ResolutionResult},
    island_types::{IslandSlot, IslandVersion, IslandVersionSet},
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
    const ID: EcosystemName = EcosystemName::Npm;

    type Range<'a> = NpmRange<'a>;
    type Reference = RegistryReference;
    type Inputs = ();

    fn qualify_range(range: &BareRange<'_>) -> Result<Range, String> {
        Ok(match range {
            BareRange::Semver(range) => RegistrySemverRange {ident: None, range: (*range).clone()}.into(),
            BareRange::Tag(tag) => RegistryTagRange {ident: None, tag: (*tag).into()}.into(),
        })
    }

    fn unqualify_range(range: &Range) -> Option<Range> {
        Some(range.to_anonymous_range())
    }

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

    /// The packages are recorded by their version alone, as the ranges
    /// asking for exactly this one.
    fn solved_locator(locator: &Locator, reference: &RegistryReference) -> SolvedLocator {
        let version
            = reference.version.clone();

        let descriptor = Descriptor::new_semver(locator.ident.clone(), &format!("npm:{}", version.to_file_string()))
            .unwrap_or_else(|_| Descriptor::new(locator.ident.clone(), AnonymousSemverRange {range: zpm_semver::Range::exact(version.clone())}.into()));

        SolvedLocator {
            locator: Locator::new(locator.ident.clone(), ShorthandReference {version: version.clone()}.into()),
            descriptor: Some(descriptor),
            version,
        }
    }

    async fn candidates(ctx: &InstallContext<'_>, ident: &Ident, _slot: Option<&IslandSlot>) -> Result<Vec<IslandVersion>, Error> {
        let versions
            = resolvers::resolve_versions(ctx, &Registry::Npm(ident.clone())).await?;

        // The registry lists them in ascending order; the highest ones
        // are tried first
        Ok(versions.into_iter().rev().map(IslandVersion).collect())
    }

    async fn resolve_descriptor<'a>(ctx: &InstallContext<'_>, descriptor: &'a Descriptor, range: &NpmRange<'a>) -> Result<ResolutionResult, Error> {
        match range {
            NpmRange::AnonymousSemver(params)
                => resolvers::semver::resolve_descriptor(ctx, descriptor, params).await,

            NpmRange::AnonymousTag(params)
                => resolvers::tag::resolve_descriptor(ctx, descriptor, params).await,

            NpmRange::RegistrySemver(params)
                => resolvers::npm::resolve_semver_descriptor(ctx, descriptor, params).await,

            NpmRange::RegistryTag(params)
                => resolvers::npm::resolve_tag_descriptor(ctx, descriptor, params).await,

            NpmRange::JsrSemver(params)
                => resolvers::jsr::resolve_semver_descriptor(ctx, descriptor, params).await,

            NpmRange::JsrTag(params)
                => resolvers::jsr::resolve_tag_descriptor(ctx, descriptor, params).await,
        }
    }

    async fn resolve_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &RegistryReference) -> Result<ResolutionResult, Error> {
        resolvers::npm::resolve_locator(ctx, locator, reference).await
    }

    fn try_fetch_locator_sync(ctx: &InstallContext<'_>, locator: &Locator, reference: &RegistryReference, is_mock_request: bool) -> Result<Option<FetchResult>, Error> {
        fetchers::npm::try_fetch_locator_sync(ctx, locator, reference, is_mock_request)
    }

    async fn fetch_locator(ctx: &InstallContext<'_>, locator: &Locator, reference: &RegistryReference, is_mock_request: bool) -> Result<FetchResult, Error> {
        fetchers::npm::fetch_locator(ctx, locator, reference, is_mock_request).await
    }
}
