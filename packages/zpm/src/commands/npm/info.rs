use std::collections::BTreeMap;

use clipanion::cli;
use serde::Deserialize;
use serde_json::Value as JsonValue;
use zpm_parsers::{JsonDocument, RawJsonValue};
use zpm_primitives::{split_ident_and_selector, Ident};
use zpm_utils::FromFileString;

use crate::{
    error::Error,
    http_npm::{self, AuthorizationMode, GetAuthorizationOptions, GetPackageMetadataParams, get_authorization, get_registry_for_ident},
    npm,
    project::Project,
};

/// Show information about a package
///
/// This command fetches package metadata from the configured npm registry and prints the selected version manifest as JSON.
///
/// The argument can be any of the following forms:
///
/// - `<name>` — return information about the version associated with the `latest` dist-tag.
///
/// - `<name>@<version>` — return information about the specified version.
///
/// - `<name>@<range>` — return information about the highest version that satisfies the range.
///
/// - `<name>@<tag>` — return information about the version associated with the given dist-tag.
///
/// ## Examples
///
/// Show the latest version of react
///
/// `yarn npm info react`
///
/// Show information about react@16.12.0
///
/// `yarn npm info react@16.12.0`
///
/// Show the version of react tagged as `next`
///
/// `yarn npm info react@next`
///
/// Show the highest version of react matching a range
///
/// `yarn npm info react@^17`
///
#[cli::command]
#[cli::path("npm", "info")]
#[cli::category("Npm-related commands")]
pub struct Info {
    /// Keep the output in JSON format
    #[cli::option("--json", default = false)]
    _json: bool,

    /// Package selector (`name`, `name@version`, `name@range`, or `name@tag`)
    package: String,
}

impl Info {
    pub async fn execute(&self) -> Result<(), Error> {
        let project = Project::new(None).await?;

        let (ident, selector) = parse_package_arg(&self.package)?;

        let registry_base
            = get_registry_for_ident(&project.config, Some(&ident), false)?
                .to_string();

        let authorization
            = get_authorization(&GetAuthorizationOptions {
                configuration: &project.config,
                http_client: &project.http_client,
                registry: &registry_base,
                ident: Some(&ident),
                auth_mode: AuthorizationMode::RespectConfiguration,
                allow_oidc: false,
            }).await?;

        let bytes
            = http_npm::get_package_metadata(&GetPackageMetadataParams {
                http_client: &project.http_client,
                registry: &registry_base,
                ident: &ident,
                authorization: authorization.as_deref(),
                global_folder: &project.config.settings.global_folder.value,
                refresh_lockfile: false,
                trust_evidence: http_npm::needs_trust_evidence(&project.config, &registry_base, &ident),
                background_writes: None,
            }).await?;

        #[derive(Deserialize)]
        struct RegistryMetadata<'a> {
            #[serde(default, rename = "dist-tags")]
            dist_tags: BTreeMap<String, String>,
            #[serde(borrow, deserialize_with = "npm::deserialize_packument_versions")]
            versions: BTreeMap<zpm_semver::Version, RawJsonValue<'a>>,
        }

        let registry_data: RegistryMetadata
            = JsonDocument::hydrate_from_slice(&bytes[..])?;

        let target_version = match selector {
            Selector::Latest => {
                npm::get_dist_tag_version(&ident, &registry_data.dist_tags, "latest")?
            },
            Selector::Tag(tag) => {
                npm::get_dist_tag_version(&ident, &registry_data.dist_tags, &tag)
                    .map_err(|error| match error {
                        Error::TagNotFound(_) => npm::find_ignored_version_error(&ident, &bytes[..], &tag).unwrap_or(error),
                        error => error,
                    })?
            },
            Selector::Range(range) => {
                registry_data.versions.keys().rev()
                    .find(|version| range.check(version))
                    .cloned()
                    .ok_or_else(|| npm::find_ignored_version_error(&ident, &bytes[..], range.source.as_str()).unwrap_or_else(|| Error::PackageNotFound(ident.clone())))?
            },
        };

        let manifest_value = registry_data.versions.get(&target_version)
            .ok_or_else(|| Error::PackageNotFound(ident.clone()))?;

        let manifest_json: JsonValue
            = JsonDocument::hydrate_from_value(manifest_value)?;

        println!("{}", serde_json::to_string(&manifest_json).unwrap());

        Ok(())
    }
}

enum Selector {
    Latest,
    Tag(String),
    Range(zpm_semver::Range),
}

fn parse_package_arg(arg: &str) -> Result<(Ident, Selector), Error> {
    let (ident_str, range_str) = split_ident_and_selector(arg);

    let ident = Ident::from_file_string(ident_str)
        .map_err(|_| Error::InvalidIdent(ident_str.to_string()))?;

    let selector = match range_str {
        None | Some("") => Selector::Latest,
        Some(range_str) => zpm_semver::Range::from_file_string(range_str)
            .map(Selector::Range)
            .unwrap_or_else(|_| Selector::Tag(range_str.to_string())),
    };

    Ok((ident, selector))
}
