//! The packages of an ecosystem whose range only says where they are (cf
//! `Range::Qualified`). They're resolved and fetched from there, as if they
//! weren't qualified, then keep the ecosystem in their locator: their own
//! dependencies are then normalized as those of a package of this ecosystem
//! (cf `EcosystemName::of_dependent`).

use zpm_primitives::{Descriptor, EcosystemName, Locator, QualifiedRange, QualifiedReference};

use crate::{
    error::Error,
    fetchers,
    install::{FetchResult, InstallContext, InstallOpResult, IntoResolutionResult, ResolutionResult},
};

fn qualify_locator(ecosystem: EcosystemName, locator: &Locator) -> Locator {
    let reference = QualifiedReference {
        ecosystem,
        inner: Box::new(locator.reference.clone()),
    };

    Locator::new_bound(locator.ident.clone(), reference.into(), locator.parent.clone())
}

fn inner_locator(locator: &Locator, params: &QualifiedReference) -> Locator {
    Locator::new_bound(locator.ident.clone(), (*params.inner).clone(), locator.parent.clone())
}

/// The resolution of the inner range, for the qualified package. Its
/// dependencies are normalized again, now that their dependent is of the
/// ecosystem.
fn qualify_resolution(context: &InstallContext<'_>, ecosystem: EcosystemName, result: ResolutionResult) -> Result<ResolutionResult, Error> {
    let mut resolution
        = result.original_resolution;

    resolution.locator
        = qualify_locator(ecosystem, &resolution.locator);

    let mut qualified
        = resolution.into_resolution_result(context)?;

    qualified.package_data
        = result.package_data;

    Ok(qualified)
}

pub async fn resolve_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor, params: &QualifiedRange, dependencies: Vec<InstallOpResult>) -> Result<ResolutionResult, Error> {
    let inner_descriptor
        = Descriptor::new_bound(descriptor.ident.clone(), (*params.inner).clone(), descriptor.parent.clone());

    let result
        = Box::pin(super::resolve_descriptor(context.clone(), inner_descriptor, dependencies)).await?;

    qualify_resolution(context, params.ecosystem, result)
}

pub async fn resolve_locator(context: &InstallContext<'_>, locator: &Locator, params: &QualifiedReference, dependencies: Vec<InstallOpResult>) -> Result<ResolutionResult, Error> {
    let result
        = Box::pin(super::resolve_locator(context.clone(), inner_locator(locator, params), dependencies)).await?;

    qualify_resolution(context, params.ecosystem, result)
}

pub async fn fetch_locator(context: &InstallContext<'_>, locator: &Locator, params: &QualifiedReference, is_mock_request: bool, dependencies: Vec<InstallOpResult>) -> Result<FetchResult, Error> {
    let mut fetch_result
        = Box::pin(fetchers::fetch_locator(context.clone(), &inner_locator(locator, params), is_mock_request, dependencies)).await?;

    // The fetchers that read the manifest of the package describe it
    if let Some(resolution) = &mut fetch_result.resolution {
        resolution.locator = locator.clone();
    }

    Ok(fetch_result)
}

