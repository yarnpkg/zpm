use reqwest::StatusCode;
use serde_json::{Map, Value};
use zpm_parsers::JsonDocument;
use zpm_primitives::Ident;
use zpm_semver::Version;

use crate::{
    error::Error,
    http_npm::{self, NpmHttpParams},
    npm,
    project::Project,
};

use super::publish_registry_auth;

/// The document a registry stores for a package (its "packument"), as
/// fetched to modify it. Commands send it back whole once modified, so it's
/// kept as raw JSON: the fields Yarn doesn't know about must be sent back
/// unchanged.
pub struct Packument {
    pub document: Map<String, Value>,
}

impl Packument {
    /// The revision of the document, which the registry requires to modify it.
    pub fn rev(&self, ident: &Ident) -> Result<String, Error> {
        self.document.get("_rev")
            .and_then(Value::as_str)
            .map(|rev| rev.to_string())
            .ok_or_else(|| Error::MissingNpmPackumentRevision(ident.clone()))
    }

    /// The keys of the `versions` field, in the order of the document.
    pub fn version_keys(&self) -> Vec<String> {
        self.versions_object()
            .map(|versions| versions.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// The published versions that are valid semver versions (the others are
    /// ignored, like Yarn does when installing packages), in increasing
    /// order, along with their key in the `versions` field.
    pub fn versions(&self) -> Vec<(Version, String)> {
        let mut versions = self.versions_object()
            .map(|versions| {
                versions.keys()
                    .filter_map(|key| Some((Version::from_strict_str(key)?, key.clone())))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        versions.sort();
        versions
    }

    pub fn versions_mut(&mut self) -> Option<&mut Map<String, Value>> {
        self.document.get_mut("versions")
            .and_then(Value::as_object_mut)
    }

    pub fn dist_tags_mut(&mut self) -> Option<&mut Map<String, Value>> {
        self.document.get_mut("dist-tags")
            .and_then(Value::as_object_mut)
    }

    fn versions_object(&self) -> Option<&Map<String, Value>> {
        self.document.get("versions")
            .and_then(Value::as_object)
    }
}

/// Sends the requests that modify a package to the registry it's published
/// to, with the credentials and the one-time password that apply, as `npm
/// deprecate` and `npm unpublish` do: the packument is fetched with
/// `?write=true` to get the document as stored (with its revision), then
/// edited and sent back, or deleted.
pub struct PackumentEditor<'a> {
    project: &'a Project,
    ident: &'a Ident,
    otp: Option<&'a str>,

    pub registry: String,
    authorization: Option<String>,
}

impl<'a> PackumentEditor<'a> {
    pub async fn new(project: &'a Project, ident: &'a Ident, otp: Option<&'a str>) -> Result<Self, Error> {
        let (registry, authorization)
            = publish_registry_auth(project, ident).await?;

        Ok(Self {
            project,
            ident,
            otp,
            registry,
            authorization,
        })
    }

    /// The path of the packument on the registry, with the escaped name
    /// (`/@scope%2fname`).
    pub fn packument_path(&self) -> String {
        npm::registry_url_for_all_versions(self.ident)
    }

    /// The path of a given revision of the packument, which is how registries
    /// expect clients to designate the document they modify.
    pub fn revision_path(&self, rev: &str) -> String {
        format!("{}/-rev/{}", self.packument_path(), rev)
    }

    pub async fn fetch(&self) -> Result<Packument, Error> {
        let response = http_npm::get(&self.params(&format!("{}?write=true", self.packument_path()))).await;

        let bytes = match response {
            Err(Error::HttpError {inner, ..}) if inner.status() == Some(StatusCode::NOT_FOUND)
                => return Err(Error::PackageNotFound(self.ident.clone())),

            response
                => response?,
        };

        Ok(Packument {
            document: JsonDocument::hydrate_from_slice(&bytes)?,
        })
    }

    pub async fn put(&self, path: &str, packument: &Packument) -> Result<(), Error> {
        http_npm::put(&self.params(path), JsonDocument::to_string(&packument.document)?).await?;

        Ok(())
    }

    pub async fn delete(&self, path: &str) -> Result<(), Error> {
        http_npm::delete(&self.params(path)).await?;

        Ok(())
    }

    fn params<'b>(&'b self, path: &'b str) -> NpmHttpParams<'b> {
        NpmHttpParams {
            http_client: &self.project.http_client,
            registry: &self.registry,
            path,
            authorization: self.authorization.as_deref(),
            otp: self.otp,
        }
    }
}
