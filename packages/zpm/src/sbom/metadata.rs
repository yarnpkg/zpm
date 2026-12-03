//! The information an SBOM reports about a package that only its manifest
//! has (license, homepage, ...).

use serde_json::Value;

use super::License;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageMetadata {
    pub description: Option<String>,
    pub license: Option<License>,

    /// The URLs below are only kept when they're valid absolute URLs
    pub homepage: Option<String>,
    pub repository: Option<String>,
    pub bugs: Option<String>,
}

impl PackageMetadata {
    /// Extracts the metadata of a package from its manifest. Fields with
    /// unexpected values are ignored rather than reported as errors: they
    /// don't prevent the package from being installed either.
    pub fn from_manifest_bytes(bytes: &[u8]) -> PackageMetadata {
        let Ok(Value::Object(manifest)) = serde_json::from_slice::<Value>(bytes) else {
            return PackageMetadata::default();
        };

        let description
            = manifest.get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|description| !description.is_empty())
                .map(str::to_string);

        let license
            = License::from_manifest(manifest.get("license"), manifest.get("licenses"));

        let homepage
            = manifest.get("homepage")
                .and_then(Value::as_str)
                .and_then(normalize_web_url);

        let repository = match manifest.get("repository") {
            Some(Value::String(url)) => normalize_repository_url(url),
            Some(Value::Object(repository)) => repository.get("url").and_then(Value::as_str).and_then(normalize_repository_url),
            _ => None,
        };

        let bugs = match manifest.get("bugs") {
            Some(Value::String(url)) => normalize_web_url(url),
            Some(Value::Object(bugs)) => bugs.get("url").and_then(Value::as_str).and_then(normalize_web_url),
            _ => None,
        };

        PackageMetadata {
            description,
            license,
            homepage,
            repository,
            bugs,
        }
    }
}

/// Extracts the metadata of a PyPI package from its archive. Only wheels
/// are supported: source distributions only get their metadata once built.
pub fn from_pypi_archive(archive_path: &zpm_utils::Path, bytes: &[u8]) -> PackageMetadata {
    if !bytes.starts_with(b"PK") || archive_path.as_str().ends_with(".src.zip") {
        return PackageMetadata::default();
    }

    let entry = zpm_formats::zip::find_entry_from_zip(bytes, |name| {
        name.as_str().ends_with(".dist-info/METADATA") && name.as_str().matches('/').count() == 1
    });

    match entry {
        Ok(Some(entry)) => from_core_metadata(&String::from_utf8_lossy(&entry.data)),
        _ => PackageMetadata::default(),
    }
}

/// Extracts the metadata of a PyPI package from its core metadata (the
/// `METADATA` file of its wheels).
pub fn from_core_metadata(text: &str) -> PackageMetadata {
    let mut metadata
        = PackageMetadata::default();

    let mut license_expression
        = None;
    let mut license_name
        = None;

    for (key, value) in crate::pypi::parse_core_metadata_headers(text) {
        if value.is_empty() {
            continue;
        }

        match key.as_str() {
            "summary" => {
                metadata.description = Some(value);
            },

            "license-expression" => {
                license_expression = Some(value);
            },

            // Free text, which often is the whole license text rather than
            // its name; we only keep it when it's short enough to be a name
            "license" if value.len() <= 100 && value != "UNKNOWN" => {
                license_name = Some(value);
            },

            "home-page" => {
                metadata.homepage = metadata.homepage.or_else(|| normalize_web_url(&value));
            },

            "project-url" => {
                let Some((label, url)) = value.split_once(',') else {
                    continue;
                };

                // Labels are compared the way PEP 753 normalizes them
                let label
                    = label.chars()
                        .filter(|c| c.is_alphanumeric())
                        .collect::<String>()
                        .to_lowercase();

                match label.as_str() {
                    "homepage" => {
                        metadata.homepage = normalize_web_url(url).or(metadata.homepage);
                    },

                    "source" | "sourcecode" | "repository" | "code" => {
                        metadata.repository = metadata.repository.or_else(|| normalize_repository_url(url));
                    },

                    "issues" | "issuetracker" | "bugtracker" | "bugs" | "tracker" => {
                        metadata.bugs = metadata.bugs.or_else(|| normalize_web_url(url));
                    },

                    _ => {},
                }
            },

            _ => {},
        }
    }

    metadata.license
        = license_expression.or(license_name)
            .map(|value| License::parse(&value));

    metadata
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

/// Turns the `repository` field of a manifest into a URL. Besides URLs, it
/// accepts the shorthands npm does (`user/repo`, `github:user/repo`, ...)
/// and the scp-like syntax of git (`git@github.com:user/repo.git`).
pub fn normalize_repository_url(value: &str) -> Option<String> {
    let value
        = value.trim();

    let hosted = [
        ("github:", "github.com"),
        ("gitlab:", "gitlab.com"),
        ("bitbucket:", "bitbucket.org"),
    ];

    for (prefix, host) in hosted {
        if let Some(path) = value.strip_prefix(prefix) {
            return hosted_repository_url(host, path);
        }
    }

    if let Some(id) = value.strip_prefix("gist:") {
        return hosted_repository_url("gist.github.com", id);
    }

    if !value.contains(':') {
        return hosted_repository_url("github.com", value);
    }

    if let Some((user_host, path)) = value.split_once(':') {
        if !user_host.contains('/') && user_host.contains('@') && !path.starts_with("//") {
            return normalize_repository_url(&format!("git+ssh://{}/{}", user_host, path.trim_start_matches('/')));
        }
    }

    let mut url
        = url::Url::parse(value).ok()?;

    let is_supported = match url.scheme() {
        "http" | "https" | "ssh" | "git" | "git+https" | "git+http" | "git+ssh" | "git+file" | "file" | "git+git" => true,
        _ => false,
    };

    if !is_supported || (url.scheme() != "file" && url.scheme() != "git+file" && url.host_str().is_none()) {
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
            ("https://github.com/user/repo", Some("https://github.com/user/repo")),
            ("git+https://github.com/user/repo.git", Some("git+https://github.com/user/repo.git")),
            ("git+https://token:x-oauth@github.com/user/repo.git", Some("git+https://github.com/user/repo.git")),
            ("git://github.com/user/repo.git", Some("git://github.com/user/repo.git")),
            ("git+ssh://git@github.com/user/repo.git", Some("git+ssh://git@github.com/user/repo.git")),
            ("ssh://git:secret@github.com/user/repo.git", Some("ssh://git@github.com/user/repo.git")),
            ("git@github.com:user/repo.git", Some("git+ssh://git@github.com/user/repo.git")),
            ("user/repo", Some("git+https://github.com/user/repo.git")),
            ("github:user/repo", Some("git+https://github.com/user/repo.git")),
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
            "license": "MIT",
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

        let metadata = PackageMetadata::from_manifest_bytes(br#"{
            "description": 42,
            "homepage": "not a url",
            "repository": ["what"],
            "bugs": "https://github.com/user/pkg/issues"
        }"#);

        assert_eq!(metadata, PackageMetadata {
            bugs: Some("https://github.com/user/pkg/issues".to_string()),
            ..PackageMetadata::default()
        });

        assert_eq!(PackageMetadata::from_manifest_bytes(b"not json"), PackageMetadata::default());
    }

    #[test]
    fn test_from_core_metadata() {
        let metadata = from_core_metadata(concat!(
            "Metadata-Version: 2.4\n",
            "Name: pkg\n",
            "Version: 1.0.0\n",
            "Summary: A package\n",
            "License-Expression: MIT OR Apache-2.0\n",
            "License: Some license text that would be ignored anyway\n",
            "Project-URL: Home-Page, https://example.org/pkg\n",
            "Project-URL: Source Code, https://github.com/user/pkg\n",
            "Project-URL: Bug Tracker, https://github.com/user/pkg/issues\n",
            "\n",
            "Summary: in the body\n",
        ));

        assert_eq!(metadata, PackageMetadata {
            description: Some("A package".to_string()),
            license: Some(License::parse("MIT OR Apache-2.0")),
            homepage: Some("https://example.org/pkg".to_string()),
            repository: Some("https://github.com/user/pkg".to_string()),
            bugs: Some("https://github.com/user/pkg/issues".to_string()),
        });

        let metadata = from_core_metadata(concat!(
            "Metadata-Version: 2.1\n",
            "Name: pkg\n",
            "Home-page: https://example.org/pkg\n",
            "License: BSD-3-Clause\n",
        ));

        assert_eq!(metadata.homepage.as_deref(), Some("https://example.org/pkg"));
        assert_eq!(metadata.license, Some(License::parse("BSD-3-Clause")));

        let metadata = from_core_metadata(concat!(
            "Metadata-Version: 2.1\n",
            "Name: pkg\n",
            "License: UNKNOWN\n",
        ));

        assert_eq!(metadata.license, None);
    }
}
