//! Dependencies installed under another name than the one of the package
//! they ask for (`alias@npm:package@^1.0.0`), whatever the registry the
//! package comes from.
//!
//! An alias is resolved through the dependency it stands for (cf
//! `Range::alias_target`); the package it gets is then renamed.

use zpm_primitives::{Descriptor, Locator};

use crate::{
    error::Error,
    install::{InstallOpResult, ResolutionResult},
};

pub fn resolve_descriptor(descriptor: &Descriptor, dependencies: Vec<InstallOpResult>) -> Result<ResolutionResult, Error> {
    // When the inner resolution returns Pinned (e.g., during lockfile migration),
    // the graph will add a Refresh dependency that produces Resolved.
    // We need to find the first Resolved result in the dependencies.
    let mut inner_resolution = dependencies.iter()
        .find_map(|dependency| match dependency {
            InstallOpResult::Resolved(result) => Some(result.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Expected at least one Resolved result in dependencies for aliased package; got {:?}", dependencies));

    let inner_locator
        = &inner_resolution.resolution.locator;

    let reference = inner_locator.reference.aliasing(&inner_locator.ident)
        .unwrap_or_else(|| unreachable!("Unexpected reference type in alias resolution: {:?}", inner_locator.reference));

    inner_resolution.resolution.locator
        = Locator::new(descriptor.ident.clone(), reference);

    Ok(inner_resolution)
}
