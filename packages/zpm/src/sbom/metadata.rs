//! The information an SBOM reports about a package that only its manifest
//! has (license, homepage, ...).

use serde::Deserialize;
use serde_with::{serde_as, DefaultOnError};
use zpm_git::GitSource;
use zpm_utils::{FromFileString, UnwrapInfallible};

use crate::pypi::CoreMetadata;

use super::License;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PackageMetadata {
    pub description: Option<String>,
    pub license: Option<License>,

    /// The URLs below are only kept when they're valid absolute URLs
    pub homepage: Option<String>,
    pub repository: Option<String>,
    pub bugs: Option<String>,
}

/// The `license` field, and the entries of the deprecated `licenses` one.
#[derive(Deserialize)]
#[serde(untagged)]
enum LicenseField {
    Expression(String),

    Object {
        #[serde(rename = "type")]
        license_type: String,
    },
}

impl LicenseField {
    fn as_str(&self) -> &str {
        match self {
            LicenseField::Expression(value) => value,
            LicenseField::Object {license_type} => license_type,
        }
    }
}

/// The `repository` and `bugs` fields.
#[derive(Deserialize)]
#[serde(untagged)]
enum UrlField {
    Url(String),
    Object {url: String},
}

impl UrlField {
    fn url(&self) -> &str {
        match self {
            UrlField::Url(url) => url,
            UrlField::Object {url} => url,
        }
    }
}

/// The manifest fields an SBOM reports. Fields with unexpected values are
/// ignored rather than reported as errors: they don't prevent the package
/// from being installed either.
#[serde_as]
#[derive(Default, Deserialize)]
struct ManifestMetadata {
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    description: Option<String>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    license: Option<LicenseField>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError<Vec<DefaultOnError>>")]
    licenses: Vec<Option<LicenseField>>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    homepage: Option<String>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    repository: Option<UrlField>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    bugs: Option<UrlField>,
}

fn non_empty(value: &str) -> Option<String> {
    let value
        = value.trim();

    (!value.is_empty()).then(|| value.to_string())
}

impl PackageMetadata {
    /// Extracts the metadata of a package from its manifest.
    pub fn from_manifest_bytes(bytes: &[u8]) -> PackageMetadata {
        let manifest
            = serde_json::from_slice::<ManifestMetadata>(bytes)
                .unwrap_or_default();

        let licenses
            = manifest.licenses.iter()
                .flatten()
                .map(LicenseField::as_str)
                .collect::<Vec<_>>();

        PackageMetadata {
            description: manifest.description.as_deref().and_then(non_empty),
            license: License::from_manifest(manifest.license.as_ref().map(LicenseField::as_str), &licenses),
            homepage: manifest.homepage.as_deref().and_then(normalize_web_url),
            repository: manifest.repository.as_ref().and_then(|repository| normalize_repository_url(repository.url())),
            bugs: manifest.bugs.as_ref().and_then(|bugs| normalize_web_url(bugs.url())),
        }
    }

    /// Extracts the metadata of a PyPI package from its core metadata.
    pub fn from_core_metadata(metadata: &CoreMetadata) -> PackageMetadata {
        let mut homepage
            = None;
        let mut repository
            = None;
        let mut bugs
            = None;

        for (label, url) in &metadata.project_urls {
            // Labels are compared the way PEP 753 normalizes them
            let label
                = label.chars()
                    .filter(|c| c.is_alphanumeric())
                    .collect::<String>()
                    .to_lowercase();

            match label.as_str() {
                "homepage" => {
                    homepage = homepage.or_else(|| normalize_web_url(url));
                },

                "source" | "sourcecode" | "repository" | "code" => {
                    repository = repository.or_else(|| normalize_repository_url(url));
                },

                "issues" | "issuetracker" | "bugtracker" | "bugs" | "tracker" => {
                    bugs = bugs.or_else(|| normalize_web_url(url));
                },

                _ => {},
            }
        }

        // `License` is free text, which often is the whole license text
        // rather than its name; we only keep it when it's short enough to
        // be a name
        let license_name
            = metadata.license.as_deref()
                .and_then(non_empty)
                .filter(|value| value.len() <= 100 && value != "UNKNOWN");

        let license
            = metadata.license_expression.as_deref()
                .and_then(non_empty)
                .or(license_name)
                .map(|value| License::parse(&value));

        PackageMetadata {
            description: metadata.summary.as_deref().and_then(non_empty),
            license,
            homepage: homepage.or_else(|| metadata.home_page.as_deref().and_then(normalize_web_url)),
            repository,
            bugs,
        }
    }
}

impl PackageMetadata {
    /// Extracts the metadata of a crate from its Cargo.toml. The published
    /// ones have everything, whereas those of the project may inherit some
    /// of it from their workspace; it's then left out.
    pub fn from_cargo_manifest(text: &str) -> PackageMetadata {
        let Ok(document) = text.parse::<toml_edit::DocumentMut>() else {
            return PackageMetadata::default();
        };

        let field = |name: &str| document.get("package")
            .and_then(|package| package.get(name))
            .and_then(|value| value.as_str())
            .and_then(non_empty);

        PackageMetadata {
            description: field("description"),
            // Cargo used to separate the alternatives with slashes
            license: field("license").map(|license| License::parse(&license.replace('/', " OR "))),
            homepage: field("homepage").as_deref().and_then(normalize_web_url),
            repository: field("repository").as_deref().and_then(normalize_repository_url),
            bugs: None,
        }
    }
}

/// Extracts the metadata of a PyPI package from its archive. Only wheels
/// are supported: source distributions only get their metadata once built.
pub fn from_pypi_archive(archive_path: &zpm_utils::Path, bytes: &[u8]) -> PackageMetadata {
    if !bytes.starts_with(b"PK") || archive_path.as_str().ends_with(".src.zip") {
        return PackageMetadata::default();
    }

    // Only decompresses the entry it looks for, unlike `metadata_from_wheel`
    let entry = zpm_formats::zip::find_entry_from_zip(bytes, |name| {
        name.as_str().ends_with(".dist-info/METADATA") && name.as_str().matches('/').count() == 1
    });

    match entry {
        Ok(Some(entry)) => PackageMetadata::from_core_metadata(&crate::pypi::parse_core_metadata(&String::from_utf8_lossy(&entry.data))),
        _ => PackageMetadata::default(),
    }
}

/// Removes the credentials a URL may embed; they mustn't end up in a
/// document meant to be shared. The user of SSH URLs (`git@github.com`) is
/// an account name rather than a secret, and the URL doesn't work without it.
pub fn strip_credentials(url: &mut url::Url) {
    if !url.scheme().ends_with("ssh") {
        let _ = url.set_username("");
    }

    let _ = url.set_password(None);
}

/// Returns the URL if it's a valid absolute `http(s)` URL.
pub fn normalize_web_url(value: &str) -> Option<String> {
    let mut url
        = url::Url::parse(value.trim()).ok()?;

    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }

    strip_credentials(&mut url);

    Some(url.to_string())
}

/// The shorthands npm accepts in the `repository` field for the hosts other
/// than GitHub (cf `hosted-git-info`).
const HOSTED_SHORTHANDS: [(&str, &str); 3] = [
    ("gitlab:", "gitlab.com"),
    ("bitbucket:", "bitbucket.org"),
    ("gist:", "gist.github.com"),
];

/// Turns the `repository` field of a manifest into a URL. Besides URLs, it
/// accepts the shorthands npm does (`user/repo`, `github:user/repo`, ...)
/// and the scp-like syntax of git (`git@github.com:user/repo.git`).
pub fn normalize_repository_url(value: &str) -> Option<String> {
    let value
        = value.trim();

    for (prefix, host) in HOSTED_SHORTHANDS {
        if let Some(path) = value.strip_prefix(prefix) {
            return hosted_repository_url(host, path);
        }
    }

    // GitHub repositories, whichever way they're written, the same way
    // Yarn reads them in git dependencies
    if let GitSource::GitHub {owner, repository} = GitSource::from_file_string(value).unwrap_infallible() {
        return Some(format!("git+https://github.com/{}/{}.git", owner, repository));
    }

    // The scp-like syntax of git isn't a URL
    let value = match value.split_once(':') {
        Some((user_host, path)) if user_host.contains('@') && !user_host.contains('/') && !path.starts_with("//") => {
            format!("git+ssh://{}/{}", user_host, path.trim_start_matches('/'))
        },

        _ => {
            value.to_string()
        },
    };

    let mut url
        = url::Url::parse(&value).ok()?;

    let is_supported = match url.scheme() {
        "file" | "git+file" => true,
        "http" | "https" | "ssh" | "git" | "git+https" | "git+http" | "git+ssh" | "git+git" => url.host_str().is_some(),
        _ => false,
    };

    if !is_supported {
        return None;
    }

    strip_credentials(&mut url);

    Some(url.to_string())
}

/// `user/repo` on the given host, as a git URL.
fn hosted_repository_url(host: &str, path: &str) -> Option<String> {
    // Some manifests reference a specific commit or branch, which isn't
    // part of the repository URL
    let path
        = path.split('#').next()?.trim_matches('/');

    let path
        = path.strip_suffix(".git").unwrap_or(path);

    let is_valid
        = !path.is_empty()
            && path.split('/').count() <= 2
            && path.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'/'));

    is_valid.then(|| format!("git+https://{}/{}.git", host, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_repository_urls() {
        let cases = [
            ("https://github.com/user/repo", Some("git+https://github.com/user/repo.git")),
            ("git+https://github.com/user/repo.git", Some("git+https://github.com/user/repo.git")),
            ("git+https://token:x-oauth@github.com/user/repo.git", Some("git+https://github.com/user/repo.git")),
            ("git://github.com/user/repo.git", Some("git+https://github.com/user/repo.git")),
            ("git+ssh://git@github.com/user/repo.git", Some("git+https://github.com/user/repo.git")),
            ("git@github.com:user/repo.git", Some("git+https://github.com/user/repo.git")),
            ("user/repo", Some("git+https://github.com/user/repo.git")),
            ("github:user/repo#v1.0.0", Some("git+https://github.com/user/repo.git")),
            ("https://github.com/user/repo/tree/main/packages/pkg", Some("https://github.com/user/repo/tree/main/packages/pkg")),
            ("https://gitlab.com/group/subgroup/repo.git", Some("https://gitlab.com/group/subgroup/repo.git")),
            ("ssh://git:secret@gitlab.com/user/repo.git", Some("ssh://git@gitlab.com/user/repo.git")),
            ("git@gitlab.com:user/repo.git", Some("git+ssh://git@gitlab.com/user/repo.git")),
            ("gitlab:group/repo", Some("git+https://gitlab.com/group/repo.git")),
            ("bitbucket:user/repo", Some("git+https://bitbucket.org/user/repo.git")),
            ("gist:11081aaa281", Some("git+https://gist.github.com/11081aaa281.git")),
            ("not a repository", None),
            ("javascript:alert(1)", None),
            ("", None),
        ];

        for (value, expected) in cases {
            assert_eq!(normalize_repository_url(value).as_deref(), expected, "{}", value);
        }
    }

    #[test]
    fn test_web_urls() {
        assert_eq!(normalize_web_url("https://example.org/pkg#readme").as_deref(), Some("https://example.org/pkg#readme"));
        assert_eq!(normalize_web_url("https://user:secret@example.org/").as_deref(), Some("https://example.org/"));
        assert_eq!(normalize_web_url("example.org"), None);
        assert_eq!(normalize_web_url("ftp://example.org"), None);
    }

    #[test]
    fn test_from_manifest_bytes() {
        let metadata = PackageMetadata::from_manifest_bytes(br#"{
            "name": "pkg",
            "description": "  A package  ",
            "license": {"type": "MIT", "url": "https://opensource.org/license/mit"},
            "homepage": "https://example.org/pkg",
            "repository": {"type": "git", "url": "git+https://github.com/user/pkg.git"},
            "bugs": {"url": "https://github.com/user/pkg/issues"}
        }"#);

        assert_eq!(metadata, PackageMetadata {
            description: Some("A package".to_string()),
            license: Some(License::parse("MIT")),
            homepage: Some("https://example.org/pkg".to_string()),
            repository: Some("git+https://github.com/user/pkg.git".to_string()),
            bugs: Some("https://github.com/user/pkg/issues".to_string()),
        });

        // Invalid fields are ignored, without affecting the other ones
        let metadata = PackageMetadata::from_manifest_bytes(br#"{
            "description": 42,
            "license": ["MIT"],
            "licenses": [{"type": "ISC"}, 42, "Apache-2.0"],
            "homepage": "not a url",
            "repository": ["what"],
            "bugs": "https://github.com/user/pkg/issues"
        }"#);

        assert_eq!(metadata, PackageMetadata {
            license: Some(License::parse("ISC OR Apache-2.0")),
            bugs: Some("https://github.com/user/pkg/issues".to_string()),
            ..PackageMetadata::default()
        });

        let metadata = PackageMetadata::from_manifest_bytes(br#"{
            "license": "",
            "licenses": "MIT"
        }"#);

        assert_eq!(metadata, PackageMetadata::default());

        assert_eq!(PackageMetadata::from_manifest_bytes(b"not json"), PackageMetadata::default());
        assert_eq!(PackageMetadata::from_manifest_bytes(b"[]"), PackageMetadata::default());
    }

    #[test]
    fn test_from_core_metadata() {
        let metadata = PackageMetadata::from_core_metadata(&crate::pypi::parse_core_metadata(concat!(
            "Metadata-Version: 2.4\n",
            "Name: pkg\n",
            "Version: 1.0.0\n",
            "Summary: A package\n",
            "License-Expression: MIT OR Apache-2.0\n",
            "License: Some license text that would be ignored anyway\n",
            "Project-URL: Home-Page, https://example.org/pkg\n",
            "Project-URL: Source Code, https://gitlab.com/user/pkg\n",
            "Project-URL: Bug Tracker, https://gitlab.com/user/pkg/-/issues\n",
            "\n",
            "Summary: in the body\n",
        )));

        assert_eq!(metadata, PackageMetadata {
            description: Some("A package".to_string()),
            license: Some(License::parse("MIT OR Apache-2.0")),
            homepage: Some("https://example.org/pkg".to_string()),
            repository: Some("https://gitlab.com/user/pkg".to_string()),
            bugs: Some("https://gitlab.com/user/pkg/-/issues".to_string()),
        });

        let metadata = PackageMetadata::from_core_metadata(&crate::pypi::parse_core_metadata(concat!(
            "Metadata-Version: 2.1\n",
            "Name: pkg\n",
            "Home-page: https://example.org/pkg\n",
            "License: BSD-3-Clause\n",
        )));

        assert_eq!(metadata.homepage.as_deref(), Some("https://example.org/pkg"));
        assert_eq!(metadata.license, Some(License::parse("BSD-3-Clause")));

        let metadata = PackageMetadata::from_core_metadata(&crate::pypi::parse_core_metadata(concat!(
            "Metadata-Version: 2.1\n",
            "Name: pkg\n",
            "License: UNKNOWN\n",
        )));

        assert_eq!(metadata.license, None);
    }

    #[test]
    fn test_cargo_manifest() {
        let metadata
            = PackageMetadata::from_cargo_manifest("[package]\nname = \"foo\"\ndescription = \" A crate \"\nlicense = \"MIT/Apache-2.0\"\nhomepage.workspace = true\nrepository = \"https://github.com/user/repo\"\n");

        assert_eq!(metadata, PackageMetadata {
            description: Some("A crate".to_string()),
            license: Some(License::parse("MIT OR Apache-2.0")),
            homepage: None,
            repository: Some("git+https://github.com/user/repo.git".to_string()),
            bugs: None,
        });

        assert_eq!(PackageMetadata::from_cargo_manifest("???"), PackageMetadata::default());
    }
}
