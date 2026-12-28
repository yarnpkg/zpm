pub mod audit;
pub mod deprecate;
pub mod info;
pub mod login;
pub mod logout_all;
pub mod logout;
mod packument;
pub mod publish;
pub mod stage;
pub mod tag;
pub mod unpublish;
pub mod whoami;

use zpm_parsers::DataDocument;
use zpm_primitives::Ident;

use crate::{
    error::Error,
    http_npm::{self, AuthorizationMode, GetAuthorizationOptions},
    project::Project,
};

/// Returns the `npmRegistries` keys of the given rc document that apply to
/// the registry, best match first (see `http_npm::matching_registry_keys`).
/// Used to edit an existing entry in place, whatever its spelling, rather
/// than adding a second one for the same registry.
fn matching_rc_registry_keys(document: &str, registry: &str) -> Result<Vec<String>, Error> {
    let document
        = DataDocument::new(document.as_bytes().to_vec())?;

    let mut keys
        = document.paths().keys()
            .filter(|path| path.len() >= 2 && path[0] == "npmRegistries")
            .map(|path| path[1].as_str())
            .collect::<Vec<_>>();

    keys.dedup();

    Ok(http_npm::matching_registry_keys(keys, registry).into_iter().map(|key| key.to_string()).collect())
}

/// Returns the registry and credentials used to modify the given package on
/// the registry (its dist-tags, its deprecations, or its published versions).
/// This is the registry the package would be published to: a workspace's
/// `publishConfig.registry` applies when the package is one of the project's
/// workspaces, otherwise the publish registry configured for its scope or
/// matching package rules.
async fn publish_registry_auth(project: &Project, ident: &Ident) -> Result<(String, Option<String>), Error> {
    let workspace_manifest
        = project.try_package_workspace_by_ident(ident)
            .and_then(|workspace| workspace.package_json())
            .filter(|manifest| manifest.name.as_ref() == Some(ident));

    let registry = match workspace_manifest {
        Some(manifest) => http_npm::get_publish_registry(&project.config, manifest)?,
        None => http_npm::get_registry_for_ident(&project.config, Some(ident), true)?,
    }.to_string();

    let authorization
        = http_npm::get_authorization(&GetAuthorizationOptions {
            configuration: &project.config,
            http_client: &project.http_client,
            registry: &registry,
            ident: Some(ident),
            auth_mode: AuthorizationMode::AlwaysAuthenticate,
            allow_oidc: false,
        }).await?;

    Ok((registry, authorization))
}
