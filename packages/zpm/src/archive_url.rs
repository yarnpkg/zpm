//! The archive URLs that locators store.
//!
//! Some packages can't be downloaded from a location derived from their name
//! and version: PyPI artifacts are found by listing them on the index, and
//! some npm registries serve tarballs at unconventional URLs. Their locators
//! then store the URL of the archive. When it's served by the host of the
//! registry the package comes from, the URL is stored relative to that
//! registry (`../packages/foo-1.0.0-py3-none-any.whl` for an index at
//! `https://example.com/pypi/simple/`), so that moving to another registry
//! with the same layout (a mirror, another instance of the same product, ...)
//! doesn't leave the lockfile pointing at the old one.

use crate::error::Error;

/// The URL that relative references are resolved against. Registries are
/// directories whether their URL ends with a slash or not (npm registries are
/// configured without one), and their credentials never get into the URL of
/// the archives they serve.
fn registry_base(registry: &str) -> Result<url::Url, Error> {
    let mut base
        = url::Url::parse(&format!("{}/", registry.trim_end_matches('/')))?;

    // Only fails for URLs that can't have credentials
    let _ = base.set_username("");
    let _ = base.set_password(None);

    Ok(base)
}

/// The URL to store in a locator for an archive served at `url`: relative to
/// the registry when possible, as-is otherwise.
pub fn to_locator_url(registry: &str, url: &str) -> String {
    relative_url(registry, url)
        .unwrap_or_else(|| url.to_string())
}

fn relative_url(registry: &str, url: &str) -> Option<String> {
    let base
        = registry_base(registry).ok()?;
    let target
        = url::Url::parse(url).ok()?;

    // Fails when the scheme, the host, or the port differ
    let relative
        = base.make_relative(&target)?;

    // The registry itself, which would be stored as an empty URL
    if relative.is_empty() {
        return None;
    }

    // Not every reference `make_relative` returns reads back as the URL it
    // was made from (those starting with a segment that looks like a scheme,
    // those dropping credentials, ...); the URL is stored as-is then
    let resolved
        = resolve_locator_url(registry, &relative).ok()?;

    (url::Url::parse(&resolved).ok()? == target)
        .then_some(relative)
}

/// The URL to download an archive from, given the URL its locator stores
/// and the registry the package comes from.
pub fn resolve_locator_url(registry: &str, url: &str) -> Result<String, Error> {
    match url::Url::parse(url) {
        Ok(_) => Ok(url.to_string()),
        Err(url::ParseError::RelativeUrlWithoutBase) => Ok(registry_base(registry)?.join(url)?.to_string()),
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::{resolve_locator_url, to_locator_url};

    #[test]
    fn it_stores_archive_urls_relative_to_their_registry() {
        let cases = [
            // Indexes listing artifacts next to their Simple API (Artifactory, Nexus, CodeArtifact, ...)
            ("https://example.com/pypi/simple/", "https://example.com/pypi/packages/ab/cd/foo-1.0.0-py3-none-any.whl", "../packages/ab/cd/foo-1.0.0-py3-none-any.whl"),
            ("https://example.com/pypi/simple/", "https://example.com/pypi/packages/foo-1.0.0.tar.gz#sha256=abcdef", "../packages/foo-1.0.0.tar.gz#sha256=abcdef"),
            ("https://example.com/pypi/simple", "https://example.com/pypi/simple/foo/foo-1.0.0-py3-none-any.whl", "foo/foo-1.0.0-py3-none-any.whl"),
            ("https://example.com/a/b/simple/", "https://example.com/files/foo-1.0.0-py3-none-any.whl", "../../../files/foo-1.0.0-py3-none-any.whl"),
            ("https://user:secret@example.com/simple/", "https://example.com/packages/foo-1.0.0-py3-none-any.whl", "../packages/foo-1.0.0-py3-none-any.whl"),

            // npm registries are configured without a trailing slash
            ("https://npm.pkg.github.com", "https://npm.pkg.github.com/download/@scope/name/1.0.0/abcdef", "download/@scope/name/1.0.0/abcdef"),
            ("https://example.com/api/npm/npm-remote", "https://example.com/api/npm/npm-remote/@scope/name/-/@scope/name-1.0.0.tgz", "@scope/name/-/@scope/name-1.0.0.tgz"),
        ];

        for (registry, url, expected) in cases {
            assert_eq!(to_locator_url(registry, url), expected, "{url}");
            assert_eq!(resolve_locator_url(registry, expected).unwrap(), url, "{url}");
        }
    }

    #[test]
    fn it_keeps_other_archive_urls_as_they_are() {
        let cases = [
            // Hosted elsewhere (pypi.org serves its artifacts from files.pythonhosted.org)
            ("https://pypi.org/simple/", "https://files.pythonhosted.org/packages/ab/cd/foo-1.0.0-py3-none-any.whl"),
            ("https://example.com/simple/", "http://example.com/packages/foo-1.0.0-py3-none-any.whl"),
            ("https://example.com/simple/", "https://example.com:8443/packages/foo-1.0.0-py3-none-any.whl"),

            // Can't be told apart from an absolute URL once relative
            ("https://example.com/simple/", "https://example.com/simple/foo:bar.whl"),

            // Would be empty once relative
            ("https://example.com/simple/", "https://example.com/simple/"),

            // Credentials that the registry doesn't have
            ("https://example.com/simple/", "https://user:secret@example.com/packages/foo-1.0.0-py3-none-any.whl"),

            // Not a registry
            ("not a url", "https://example.com/packages/foo-1.0.0-py3-none-any.whl"),
        ];

        for (registry, url) in cases {
            assert_eq!(to_locator_url(registry, url), url);
            assert_eq!(resolve_locator_url(registry, url).unwrap(), url);
        }
    }

    #[test]
    fn it_resolves_relative_urls_against_the_current_registry() {
        let stored
            = to_locator_url("https://a.example.com/pypi/simple/", "https://a.example.com/pypi/packages/foo-1.0.0-py3-none-any.whl");

        assert_eq!(resolve_locator_url("https://b.example.com/mirror/pypi/simple/", &stored).unwrap(), "https://b.example.com/mirror/pypi/packages/foo-1.0.0-py3-none-any.whl");
    }
}
