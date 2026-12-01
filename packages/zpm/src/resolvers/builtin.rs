use zpm_primitives::{BuiltinRange, Descriptor, Ident, Locator};

use crate::{
    builtins, error::Error, install::{InstallContext, ResolutionResult}
};

/// Whether the package only exists through the `builtin:` protocol. A
/// request for it that doesn't name a protocol can't mean anything else.
pub fn is_builtin_package(ident: &Ident) -> bool {
    matches!(ident.as_str(), "@yarnpkg/node" | "@yarnpkg/python")
}

pub async fn resolve_builtin_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor, params: &BuiltinRange) -> Result<ResolutionResult, Error> {
    if descriptor.ident.as_str().starts_with("@yarnpkg/node-") {
        return builtins::node::resolve_nodejs_variant_descriptor(context, descriptor, &params.range).await;
    }

    if descriptor.ident.as_str().starts_with("@yarnpkg/python-") {
        return builtins::python::resolve_python_variant_descriptor(context, descriptor, &params.range).await;
    }

    match descriptor.ident.as_str() {
        "@yarnpkg/node"
            => builtins::node::resolve_nodejs_descriptor(context, descriptor, params).await,

        "@yarnpkg/python"
            => builtins::python::resolve_python_descriptor(context, descriptor, params).await,

        _ => Err(Error::Unsupported)?,
    }
}

pub async fn resolve_builtin_locator(context: &InstallContext<'_>, locator: &Locator, version: &zpm_semver::Version) -> Result<ResolutionResult, Error> {
    if locator.ident.as_str().starts_with("@yarnpkg/node-") {
        return builtins::node::resolve_nodejs_variant_locator(context, locator, version).await;
    }

    if locator.ident.as_str().starts_with("@yarnpkg/python-") {
        return builtins::python::resolve_python_variant_locator(context, locator, version).await;
    }

    match locator.ident.as_str() {
        "@yarnpkg/node"
            => builtins::node::resolve_nodejs_locator(context, locator, version).await,

        "@yarnpkg/python"
            => builtins::python::resolve_python_locator(context, locator, version).await,

        _ => Err(Error::Unsupported)?,
    }
}
