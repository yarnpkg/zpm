//! What the registry tells about a version of a package (its license, its
//! author) and how popular the package is.

use std::collections::BTreeMap;

use futures::StreamExt;
use serde::Serialize;
use serde_json::Value;
use zpm_primitives::Ident;
use zpm_semver::Version;

use crate::{
    error::Error,
    http::HttpClient,
    http_npm::{self, AuthorizationMode, GetAuthorizationOptions, NpmHttpParams},
    npm,
    project::Project,
};

const DOWNLOADS_API: &str = "https://api.npmjs.org/downloads/point/last-week";

/// The bulk queries of the downloads API accept that many packages at most.
const DOWNLOADS_BULK_SIZE: usize = 128;

/// How many scoped packages we ask the downloads API about; it has no bulk
/// queries for them, and it rate limits its callers.
const MAX_SINGLE_LOOKUPS: usize = 40;

/// How many queries we send to the downloads API at the same time.
const DOWNLOADS_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageInfo {
    pub description: Option<String>,
    pub license: Option<String>,
    pub author: Option<String>,

    /// Downloads over the last seven days, for the packages of the public
    /// npm registry
    pub weekly_downloads: Option<u64>,

    /// The deprecation notice of the version, if any
    pub deprecated: Option<String>,

    pub unpacked_size: Option<u64>,
}

fn non_empty(value: &str) -> Option<String> {
    let value
        = value.trim();

    (!value.is_empty()).then(|| value.to_string())
}

/// The `license` field is a SPDX expression nowadays, but old packages
/// still have objects (`{type, url}`) and lists of them (`licenses`).
fn parse_license(manifest: &Value) -> Option<String> {
    let from_value = |value: &Value| match value {
        Value::String(license) => non_empty(license),
        Value::Object(license) => license.get("type").and_then(Value::as_str).and_then(non_empty),
        _ => None,
    };

    if let Some(license) = manifest.get("license").and_then(from_value) {
        return Some(license);
    }

    let licenses
        = manifest.get("licenses")?.as_array()?.iter()
            .filter_map(from_value)
            .collect::<Vec<_>>();

    (!licenses.is_empty()).then(|| licenses.join(" OR "))
}

/// People are either objects (`{name, email, url}`) or strings that pack
/// the same fields together (`Name <email> (url)`).
fn parse_person(value: &Value) -> Option<String> {
    match value {
        Value::String(person) => {
            let name_end
                = person.find(['<', '(']).unwrap_or(person.len());

            non_empty(&person[..name_end])
        },

        Value::Object(person) => {
            person.get("name").and_then(Value::as_str).and_then(non_empty)
        },

        _ => None,
    }
}

/// The accounts that can publish the package, which is the closest thing
/// to an author for the packages that don't name one.
fn parse_maintainers(manifest: &Value) -> Option<String> {
    let maintainers
        = manifest.get("maintainers")?.as_array()?.iter()
            .filter_map(parse_person)
            .collect::<Vec<_>>();

    match maintainers.as_slice() {
        [] => None,
        [first] => Some(first.clone()),
        [first, second] => Some(format!("{}, {}", first, second)),
        [first, second, others @ ..] => Some(format!("{}, {} +{}", first, second, others.len())),
    }
}

/// Reads the manifest of a version as the registry serves it. The author
/// is whoever the package says wrote it; when it doesn't say, the accounts
/// that maintain it are the closest thing we know. Whoever published the
/// version comes last: it's often a CI system rather than a person.
pub fn parse_version_manifest(manifest: &Value) -> PackageInfo {
    let author
        = manifest.get("author").and_then(parse_person)
            .or_else(|| parse_maintainers(manifest))
            .or_else(|| manifest.get("_npmUser").and_then(parse_person));

    let deprecated = match manifest.get("deprecated") {
        Some(Value::String(message)) => non_empty(message),
        Some(Value::Bool(true)) => Some("This version is deprecated".to_string()),
        _ => None,
    };

    PackageInfo {
        description: manifest.get("description").and_then(Value::as_str).and_then(non_empty),
        license: parse_license(manifest),
        author,
        weekly_downloads: None,
        deprecated,
        unpacked_size: manifest.get("dist").and_then(|dist| dist.get("unpackedSize")).and_then(Value::as_u64),
    }
}

/// Whether a registry serves the packages everyone can install, whose
/// names are fine to send to the downloads API.
pub fn is_public_npm_registry(registry: &str) -> bool {
    let Ok(url) = url::Url::parse(registry) else {
        return false;
    };

    matches!(url.host_str(), Some("registry.npmjs.org" | "registry.yarnpkg.com"))
}

pub async fn fetch_version_info(project: &Project, ident: &Ident, version: &Version) -> Result<PackageInfo, Error> {
    let registry
        = http_npm::get_registry_for_ident(&project.config, Some(ident), false)?;

    let authorization
        = http_npm::get_authorization(&GetAuthorizationOptions {
            configuration: &project.config,
            http_client: &project.http_client,
            registry,
            ident: Some(ident),
            auth_mode: AuthorizationMode::RespectConfiguration,
            allow_oidc: false,
        }).await?;

    let bytes
        = http_npm::get(&NpmHttpParams {
            http_client: &project.http_client,
            registry,
            path: &npm::registry_url_for_one_version(ident, version),
            authorization: authorization.as_deref(),
            otp: None,
        }).await?;

    let manifest: Value
        = serde_json::from_slice(&bytes)
            .map_err(|error| Error::SerializationError(error.to_string()))?;

    Ok(parse_version_manifest(&manifest))
}

/// Reads the answer of the downloads API, which is an object for a single
/// package and a map of such objects (or of nulls, for the packages it
/// doesn't know) for a bulk query.
fn parse_downloads(names: &[&str], response: &Value) -> BTreeMap<String, u64> {
    let mut downloads
        = BTreeMap::new();

    if let [name] = names {
        if let Some(count) = response.get("downloads").and_then(Value::as_u64) {
            downloads.insert(name.to_string(), count);
            return downloads;
        }
    }

    for name in names {
        if let Some(count) = response.get(*name).and_then(|entry| entry.get("downloads")).and_then(Value::as_u64) {
            downloads.insert(name.to_string(), count);
        }
    }

    downloads
}

async fn fetch_downloads_batch(http_client: &HttpClient, names: Vec<&str>) -> BTreeMap<String, u64> {
    let url
        = format!("{}/{}", DOWNLOADS_API, names.join(","));

    let Ok(bytes) = http_client.cached_get(&url).await else {
        return BTreeMap::new();
    };

    match serde_json::from_slice::<Value>(&bytes) {
        Ok(response) => parse_downloads(&names, &response),
        Err(_) => BTreeMap::new(),
    }
}

/// How many times each package got downloaded over the last week. The
/// numbers are only there to give a sense of how established a package is,
/// so the packages we can't get them for are simply left out.
///
/// The names are expected to be sorted by how much we care about them: the
/// API only accepts so many requests, and scoped packages take one each.
pub async fn fetch_weekly_downloads(http_client: &HttpClient, names: &[String]) -> BTreeMap<String, u64> {
    // The bulk queries don't support the scoped packages
    let (scoped, unscoped): (Vec<&str>, Vec<&str>)
        = names.iter()
            .map(|name| name.as_str())
            .partition(|name| name.starts_with('@'));

    let batches
        = unscoped.chunks(DOWNLOADS_BULK_SIZE)
            .map(|chunk| chunk.to_vec())
            .chain(scoped.into_iter().take(MAX_SINGLE_LOOKUPS).map(|name| vec![name]))
            .collect::<Vec<_>>();

    let results: Vec<BTreeMap<String, u64>>
        = futures::stream::iter(batches)
            .map(|batch| fetch_downloads_batch(http_client, batch))
            .buffer_unordered(DOWNLOADS_CONCURRENCY)
            .collect().await;

    results.into_iter()
        .flatten()
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_the_fields_of_a_version_manifest() {
        let info = parse_version_manifest(&json!({
            "name": "left-pad",
            "version": "1.3.0",
            "description": "String left pad",
            "license": "WTFPL",
            "author": {"name": "azer", "email": "azer@example.org"},
            "deprecated": "use String.prototype.padStart()",
            "dist": {"unpackedSize": 9463, "fileCount": 10},
        }));

        assert_eq!(info, PackageInfo {
            description: Some("String left pad".to_string()),
            license: Some("WTFPL".to_string()),
            author: Some("azer".to_string()),
            weekly_downloads: None,
            deprecated: Some("use String.prototype.padStart()".to_string()),
            unpacked_size: Some(9463),
        });
    }

    #[test]
    fn reads_the_legacy_forms_of_the_license() {
        assert_eq!(parse_license(&json!({"license": {"type": "MIT", "url": "https://example.org"}})), Some("MIT".to_string()));
        assert_eq!(parse_license(&json!({"licenses": [{"type": "MIT"}, {"type": "Apache-2.0"}]})), Some("MIT OR Apache-2.0".to_string()));
        assert_eq!(parse_license(&json!({"license": ""})), None);
        assert_eq!(parse_license(&json!({})), None);
    }

    #[test]
    fn keeps_the_name_of_people_written_as_strings() {
        assert_eq!(parse_person(&json!("Jane Doe <jane@example.org> (https://example.org)")), Some("Jane Doe".to_string()));
        assert_eq!(parse_person(&json!("Jane Doe (https://example.org)")), Some("Jane Doe".to_string()));
        assert_eq!(parse_person(&json!("Jane Doe")), Some("Jane Doe".to_string()));
        assert_eq!(parse_person(&json!("<jane@example.org>")), None);
    }

    #[test]
    fn falls_back_to_the_maintainers_when_theres_no_author() {
        let info = parse_version_manifest(&json!({
            "_npmUser": {"name": "GitHub Actions", "email": "ci@example.org"},
            "maintainers": [{"name": "first"}, "second <second@example.org>", {"name": "third"}, {"name": "fourth"}],
        }));

        assert_eq!(info.author, Some("first, second +2".to_string()));

        let info = parse_version_manifest(&json!({
            "_npmUser": {"name": "publisher", "email": "publisher@example.org"},
            "maintainers": [],
        }));

        assert_eq!(info.author, Some("publisher".to_string()));
    }

    #[test]
    fn only_trusts_the_public_registries_with_package_names() {
        assert!(is_public_npm_registry("https://registry.npmjs.org"));
        assert!(is_public_npm_registry("https://registry.yarnpkg.com"));
        assert!(!is_public_npm_registry("https://npm.pkg.github.com"));
        assert!(!is_public_npm_registry("http://localhost:4873"));
        assert!(!is_public_npm_registry("not a url"));
    }

    #[test]
    fn reads_the_downloads_of_a_single_package() {
        let response
            = json!({"downloads": 1234, "start": "2026-12-10", "end": "2026-12-16", "package": "@scope/name"});

        assert_eq!(parse_downloads(&["@scope/name"], &response), BTreeMap::from([("@scope/name".to_string(), 1234)]));
    }

    #[test]
    fn reads_the_downloads_of_a_bulk_query() {
        let response = json!({
            "foo": {"downloads": 10, "package": "foo"},
            "bar": {"downloads": 20, "package": "bar"},
            "unknown": null,
        });

        assert_eq!(parse_downloads(&["foo", "bar", "unknown"], &response), BTreeMap::from([
            ("foo".to_string(), 10),
            ("bar".to_string(), 20),
        ]));
    }
}
