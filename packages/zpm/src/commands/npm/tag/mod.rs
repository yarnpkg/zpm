use std::collections::BTreeMap;

use reqwest::StatusCode;
use zpm_parsers::JsonDocument;
use zpm_primitives::Ident;

use crate::{
    error::Error,
    http_npm::{self, NpmHttpParams},
    project::Project,
};

pub mod add;
pub mod list;
pub mod remove;

fn encode_uri_component(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn dist_tags_path(ident: &Ident, tag: Option<&str>) -> String {
    let mut path
        = format!("/-/package/{}/dist-tags", http_npm::get_ident_url(ident));

    if let Some(tag) = tag {
        path.push('/');
        path.push_str(&encode_uri_component(tag));
    }

    path
}

async fn get_dist_tags(project: &Project, registry: &str, ident: &Ident, authorization: Option<&str>) -> Result<BTreeMap<String, String>, Error> {
    let response = http_npm::get(&NpmHttpParams {
        http_client: &project.http_client,
        registry,
        path: &dist_tags_path(ident, None),
        authorization,
        otp: None,
    }).await;

    let bytes = match response {
        Err(Error::HttpError {inner, ..}) if inner.status() == Some(StatusCode::NOT_FOUND)
            => return Err(Error::PackageNotFound(ident.clone())),

        response
            => response?,
    };

    Ok(JsonDocument::hydrate_from_slice(&bytes)?)
}
