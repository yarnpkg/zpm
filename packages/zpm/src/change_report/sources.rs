//! Where the packages of a project are downloaded from: the registries, the
//! git repositories, and the urls of the tarballs. A source that a branch
//! is the first to use deserves more attention than the packages it serves.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use zpm_config::Configuration;
use zpm_primitives::{Locator, Reference};
use zpm_utils::ToFileString;

use crate::http_npm;

use super::packages::{package_name, physical_reference};

/// How many packages are listed along with the source they come from.
const MAX_LISTED_PACKAGES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceKind {
    NpmRegistry,
    PypiRegistry,
    Git,
    Url,
    NodeDist,
}

impl SourceKind {
    pub fn label(&self) -> &'static str {
        match self {
            SourceKind::NpmRegistry => "npm registry",
            SourceKind::PypiRegistry => "PyPI index",
            SourceKind::Git => "git repository",
            SourceKind::Url => "tarball url",
            SourceKind::NodeDist => "Node.js builds",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub kind: SourceKind,
    pub location: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSource {
    #[serde(flatten)]
    pub source: Source,

    /// Some of the packages fetched from the source, as `name@version`
    pub packages: Vec<String>,

    /// How many packages are fetched from the source in total
    pub package_count: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceChanges {
    pub added: Vec<NewSource>,

    /// The sources that the base used already and that are still used
    pub known: Vec<Source>,
}

/// The scheme and the host of a url, which is all that tells a download
/// server apart from another.
fn url_origin(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(parsed) => parsed.origin().ascii_serialization(),
        Err(_) => url.to_string(),
    }
}

fn npm_registry(config: &Configuration, locator: &Locator) -> Option<Source> {
    let registry
        = http_npm::get_registry_for_ident(config, Some(package_name(locator)), false).ok()?;

    Some(Source {
        kind: SourceKind::NpmRegistry,
        location: registry.trim_end_matches('/').to_string(),
    })
}

/// The sources a locator is fetched from; none for the packages that are
/// part of the project itself.
pub fn sources_of(config: &Configuration, locator: &Locator) -> Vec<Source> {
    let mut sources
        = Vec::new();

    match physical_reference(&locator.reference) {
        Reference::Shorthand(_) => {
            sources.extend(npm_registry(config, locator));
        },

        Reference::Registry(params) => {
            // The registry is what says which tarball a version is, even
            // when it doesn't host the tarball itself
            sources.extend(npm_registry(config, locator));

            // Tarballs that aren't where the registry is expected to serve
            // them from can be hosted by anyone
            if let Some(url) = &params.url {
                sources.push(Source {
                    kind: SourceKind::NpmRegistry,
                    location: url_origin(&url.0),
                });
            }
        },

        Reference::PypiShorthand(params) => {
            sources.push(Source {
                kind: SourceKind::PypiRegistry,
                location: crate::pypi::get_registry(config, package_name(locator)),
            });

            if let Some(url) = &params.url {
                sources.push(Source {
                    kind: SourceKind::PypiRegistry,
                    location: url_origin(&url.0),
                });
            }
        },

        Reference::PypiRegistry(params) => {
            sources.push(Source {
                kind: SourceKind::PypiRegistry,
                location: crate::pypi::get_registry(config, &params.ident),
            });

            if let Some(url) = &params.url {
                sources.push(Source {
                    kind: SourceKind::PypiRegistry,
                    location: url_origin(&url.0),
                });
            }
        },

        Reference::Git(params) => {
            // GitHub repositories have two urls; the https one comes last
            if let Some(location) = params.git.repo.to_urls().pop() {
                sources.push(Source {
                    kind: SourceKind::Git,
                    location,
                });
            }
        },

        Reference::Url(params) => {
            sources.push(Source {
                kind: SourceKind::Url,
                location: params.url.clone(),
            });
        },

        Reference::Builtin(_) => {
            sources.push(Source {
                kind: SourceKind::NodeDist,
                // The builds for musl-based systems aren't official ones
                location: match locator.ident.name().ends_with("-musl") {
                    true => config.settings.node_unofficial_dist_url.value.clone(),
                    false => config.settings.node_dist_url.value.clone(),
                },
            });
        },

        _ => {},
    }

    sources
}

/// The sources of a set of locked packages, with the packages each of them
/// serves.
pub fn collect_sources<'a>(config: &Configuration, locators: impl Iterator<Item = (&'a Locator, &'a zpm_semver::Version)>) -> BTreeMap<Source, BTreeSet<String>> {
    let mut sources: BTreeMap<Source, BTreeSet<String>>
        = BTreeMap::new();

    for (locator, version) in locators {
        for source in sources_of(config, locator) {
            sources.entry(source)
                .or_default()
                .insert(format!("{}@{}", package_name(locator).as_str(), version.to_file_string()));
        }
    }

    sources
}

pub fn diff_sources(base: &BTreeMap<Source, BTreeSet<String>>, head: &BTreeMap<Source, BTreeSet<String>>) -> SourceChanges {
    let mut changes
        = SourceChanges::default();

    for (source, packages) in head {
        if base.contains_key(source) {
            changes.known.push(source.clone());
            continue;
        }

        changes.added.push(NewSource {
            source: source.clone(),
            packages: packages.iter().take(MAX_LISTED_PACKAGES).cloned().collect(),
            package_count: packages.len(),
        });
    }

    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources(entries: &[(SourceKind, &str, &[&str])]) -> BTreeMap<Source, BTreeSet<String>> {
        entries.iter()
            .map(|(kind, location, packages)| {
                let source
                    = Source {kind: *kind, location: location.to_string()};
                let packages
                    = packages.iter().map(|package| package.to_string()).collect();

                (source, packages)
            })
            .collect()
    }

    #[test]
    fn keeps_the_origin_of_tarball_urls() {
        assert_eq!(url_origin("https://npm.pkg.github.com/download/@scope/pkg/1.0.0/abcdef"), "https://npm.pkg.github.com");
        assert_eq!(url_origin("http://localhost:4873/pkg/-/pkg-1.0.0.tgz"), "http://localhost:4873");
    }

    #[test]
    fn reports_the_sources_the_base_didnt_use() {
        let base = sources(&[
            (SourceKind::NpmRegistry, "https://registry.yarnpkg.com", &["foo@1.0.0"]),
        ]);

        let head = sources(&[
            (SourceKind::NpmRegistry, "https://registry.yarnpkg.com", &["foo@1.0.0", "bar@1.0.0"]),
            (SourceKind::Git, "https://github.com/yarnpkg/example.git", &["example@1.0.0"]),
        ]);

        let changes
            = diff_sources(&base, &head);

        assert_eq!(changes.known.len(), 1);
        assert_eq!(changes.added.len(), 1);
        assert_eq!(changes.added[0].source.kind, SourceKind::Git);
        assert_eq!(changes.added[0].source.location, "https://github.com/yarnpkg/example.git");
        assert_eq!(changes.added[0].packages, vec!["example@1.0.0"]);
    }

    #[test]
    fn caps_the_packages_listed_for_a_source() {
        let packages
            = (0..20).map(|index| format!("pkg-{:02}@1.0.0", index)).collect::<Vec<_>>();
        let package_refs
            = packages.iter().map(|package| package.as_str()).collect::<Vec<_>>();

        let head = sources(&[
            (SourceKind::NpmRegistry, "https://npm.example.org", &package_refs),
        ]);

        let changes
            = diff_sources(&BTreeMap::new(), &head);

        assert_eq!(changes.added[0].packages.len(), MAX_LISTED_PACKAGES);
        assert_eq!(changes.added[0].package_count, 20);
    }
}
