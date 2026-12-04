use std::{collections::{BTreeMap, BTreeSet}, sync::LazyLock};

use regex::Regex;
use zpm_primitives::{Descriptor, Ident, Locator, Range, RegistrySemverRange, RegistryTagRange, ShorthandReference};
use zpm_utils::{DataType, FromFileString, ToHumanString};

/// Hosts serving the public npm registry; tarballs resolved from one of them
/// are equivalent to tarballs resolved from the other.
const PUBLIC_NPM_REGISTRY_HOSTS: &[&str] = &[
    "registry.npmjs.org",
    "registry.yarnpkg.com",
];

static NPM_TARBALL_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| vec![
    // Regular npm registries; `/download/` is used by some mirrors (Taobao),
    // which also add a query string after the tarball name
    Regex::new(r"^https?://[^/]+/(?:[^/]+/)*(?:@.+(?:/|%2f))?(?<name>[^/]+)/(?:-|download)/(?<file>[^/?#]+)\.tgz(?:\?[^#]*)?(?:#|$)").unwrap(),
    // GitHub Packages
    Regex::new(r"^https://npm\.pkg\.github\.com/download/(?:@[^/]+)/(?:[^/]+)/(?:[^/]+)/(?:[0-9a-f]+)(?:#|$)").unwrap(),
    // FontAwesome
    Regex::new(r"^https://npm\.fontawesome\.com/(?:@[^/]+)/(?<name>[^/]+)/-/(?:[^/]+)/(?<file>[^/?#]+)\.tgz(?:\?[^#]*)?(?:#|$)").unwrap(),
    // JFrog Artifactory, which repeats the scope in the tarball path
    Regex::new(r"^https?://[^/]+/.*/(?<scope>@[^/]+)/(?<name>[^/]+)/-/(?<scope2>@[^/]+)/(?<file>[.\w-]+)\.tgz(?:\?[^#]*)?(?:#|$)").unwrap(),
    // Yarn Classic offline mirror
    Regex::new(r"^[^/]+\.tgz#[0-9a-f]+$").unwrap(),
]);

/// Whether the url an entry was resolved from points to the tarball of the
/// given package on an npm registry (as opposed to a git repository or an
/// arbitrary tarball, for instance because of an override).
pub(crate) fn is_npm_tarball_url(resolved: &str, ident: &Ident) -> bool {
    NPM_TARBALL_PATTERNS.iter().any(|pattern| {
        let Some(captures) = pattern.captures(resolved) else {
            return false;
        };

        if let (Some(scope), Some(scope2)) = (captures.name("scope"), captures.name("scope2")) {
            if scope.as_str() != scope2.as_str() {
                return false;
            }
        }

        match (captures.name("name"), captures.name("file")) {
            (Some(name), Some(file))
                => name.as_str() == ident.name() && file.as_str().starts_with(&format!("{}-", name.as_str())),

            _
                => true,
        }
    })
}

fn url_host(url: &str) -> Option<String> {
    url::Url::parse(url).ok()?
        .host_str()
        .map(|host| host.to_string())
}

fn is_same_registry_host(a: &str, b: &str) -> bool {
    a == b || (PUBLIC_NPM_REGISTRY_HOSTS.contains(&a) && PUBLIC_NPM_REGISTRY_HOSTS.contains(&b))
}

/// Turns a range found in a foreign lockfile (or the manifests it copies the
/// ranges from) into the range Yarn uses for npm dependencies, or `None` if
/// it doesn't refer to the npm registry.
pub(crate) fn normalize_registry_range(selector: &str) -> Option<Range> {
    match Range::from_file_string(selector).ok()? {
        Range::AnonymousSemver(params) => Some(RegistrySemverRange {
            ident: None,
            range: params.range,
        }.into()),

        Range::AnonymousTag(params) => match Range::from_file_string(&format!("npm:{}", params.tag)).ok()? {
            Range::RegistryTag(tag_params) if tag_params.ident.is_none() => Some(RegistryTagRange {
                ident: None,
                tag: tag_params.tag,
            }.into()),

            _ => None,
        },

        range @ (Range::RegistrySemver(_) | Range::RegistryTag(_))
            => Some(range),

        _ => None,
    }
}

/// The package a registry descriptor resolves to: its own, or the one its
/// alias points to (`foo@npm:bar@^1.0.0`).
pub(crate) fn registry_package_ident(descriptor: &Descriptor) -> Option<&Ident> {
    match &descriptor.range {
        Range::RegistrySemver(params) => Some(params.ident.as_ref().unwrap_or(&descriptor.ident)),
        Range::RegistryTag(params) => Some(params.ident.as_ref().unwrap_or(&descriptor.ident)),
        _ => None,
    }
}

pub(crate) fn normalize_workspace_path(rel_path: &str) -> String {
    let rel_path = rel_path.trim_start_matches("./")
        .trim_end_matches('/');

    match rel_path {
        "." => String::new(),
        rel_path => rel_path.to_string(),
    }
}

/// What a lockfile written by another package manager tells about the
/// packages it locked.
#[derive(Debug, Default)]
pub struct LockfileImport {
    /// The descriptors that keep the version they were locked to, along with
    /// the locator of that version.
    pub pins: BTreeMap<Descriptor, Locator>,

    /// The versions the lockfile lists for each package. Some lockfiles don't
    /// record the ranges the transitive dependencies were requested with
    /// (pnpm), so the descriptors that aren't pinned resolve to the highest
    /// of those versions that satisfies them.
    pub preferred_versions: BTreeMap<Ident, BTreeSet<zpm_semver::Version>>,

    /// Messages to report to the user about the entries that couldn't be
    /// imported, and the registries they were locked from.
    pub warnings: Vec<String>,
}

/// What the import of a lockfile needs to know about the project.
pub struct ImportContext<'a, E> {
    /// The paths of the workspaces, relative to the project root (the root
    /// workspace being the empty string).
    workspace_paths: BTreeSet<String>,

    pub(crate) registry_for: &'a dyn Fn(&Ident) -> Result<&'a str, E>,
}

impl<'a, E> ImportContext<'a, E> {
    /// Takes the paths of the workspaces, relative to the project root, and a
    /// function returning the url of the registry Yarn fetches a package from.
    pub fn new<P: AsRef<str>>(workspace_paths: impl IntoIterator<Item = P>, registry_for: &'a dyn Fn(&Ident) -> Result<&'a str, E>) -> Self {
        Self {
            workspace_paths: workspace_paths.into_iter()
                .map(|rel_path| normalize_workspace_path(rel_path.as_ref()))
                .collect(),
            registry_for,
        }
    }

    /// Foreign lockfiles list their workspaces by path; we warn about those
    /// Yarn doesn't know about, since their dependencies won't be installed.
    pub(crate) fn check_workspace(&self, importer: &mut LockfileImporter<'_, E>, lockfile_name: &str, rel_path: &str) {
        let rel_path
            = normalize_workspace_path(rel_path);

        if !self.workspace_paths.contains(&rel_path) {
            importer.warn(format!(
                "{} lists the {} workspace, which isn't part of the project; Yarn reads the workspaces from the workspaces field of package.json",
                DataType::Path.colorize(lockfile_name),
                DataType::Path.colorize(&rel_path),
            ));
        }
    }
}

/// Collects what a foreign lockfile says about the packages it locked, then
/// builds the import.
pub(crate) struct LockfileImporter<'a, E> {
    registry_for: &'a dyn Fn(&Ident) -> Result<&'a str, E>,

    pinned: BTreeMap<Descriptor, zpm_semver::Version>,

    // The inner descriptors of aliases can also be pinned on their own; in
    // case of conflict the regular descriptor wins
    pinned_by_alias: BTreeMap<Descriptor, zpm_semver::Version>,

    preferred_versions: BTreeMap<Ident, BTreeSet<zpm_semver::Version>>,

    foreign_registries: BTreeMap<String, String>,

    warnings: Vec<String>,
    reported_warnings: BTreeSet<String>,
}

impl<'a, E> LockfileImporter<'a, E> {
    pub(crate) fn new(registry_for: &'a dyn Fn(&Ident) -> Result<&'a str, E>) -> Self {
        Self {
            registry_for,
            pinned: BTreeMap::new(),
            pinned_by_alias: BTreeMap::new(),
            preferred_versions: BTreeMap::new(),
            foreign_registries: BTreeMap::new(),
            warnings: Vec::new(),
            reported_warnings: BTreeSet::new(),
        }
    }

    /// Queues a message for the user; the same message is only reported once.
    pub(crate) fn warn(&mut self, message: String) {
        if self.reported_warnings.insert(message.clone()) {
            self.warnings.push(message);
        }
    }

    /// Records that a registry descriptor (`foo@npm:^1.0.0`, or an alias such
    /// as `foo@npm:bar@^1.0.0`) was locked to the given version. Aliases are
    /// resolved through their inner descriptor (`bar@npm:^1.0.0`), so that's
    /// the one we pin.
    ///
    /// Returns false (and records nothing) when the version doesn't satisfy
    /// the range, which happens when the other package manager was told to
    /// override it. When a descriptor is pinned more than once, the highest
    /// version wins.
    pub(crate) fn pin(&mut self, descriptor: &Descriptor, version: &zpm_semver::Version) -> bool {
        let (package_ident, inner_range, is_alias): (Ident, Range, bool) = match &descriptor.range {
            Range::RegistrySemver(params) => {
                // The npm resolver lets a `*` range fall back on prereleases
                // when the package doesn't have any stable version
                let in_range = params.range.check(version)
                    || (params.range.is_wildcard() && params.range.check_ignore_rc(version));

                if !in_range {
                    return false;
                }

                (
                    params.ident.clone().unwrap_or_else(|| descriptor.ident.clone()),
                    RegistrySemverRange {ident: None, range: params.range.clone()}.into(),
                    params.ident.is_some(),
                )
            },

            Range::RegistryTag(params) => (
                params.ident.clone().unwrap_or_else(|| descriptor.ident.clone()),
                RegistryTagRange {ident: None, tag: params.tag.clone()}.into(),
                params.ident.is_some(),
            ),

            _ => return false,
        };

        let table = match is_alias {
            true => &mut self.pinned_by_alias,
            false => &mut self.pinned,
        };

        let pinned_version = table.entry(Descriptor::new(package_ident, inner_range))
            .or_insert_with(|| version.clone());

        if *pinned_version < *version {
            *pinned_version = version.clone();
        }

        true
    }

    /// Records a version the foreign lockfile locked for a package. They're
    /// used for the descriptors that aren't pinned (pnpm doesn't record the
    /// ranges the transitive dependencies were requested with): they then
    /// resolve to the highest of those versions that satisfies them.
    pub(crate) fn prefer(&mut self, ident: Ident, version: zpm_semver::Version) {
        self.preferred_versions.entry(ident)
            .or_default()
            .insert(version);
    }

    /// Other package managers store the tarball urls in their lockfiles,
    /// whereas we always fetch the packages from the configured registry;
    /// we remember the hosts that don't match to warn about them.
    pub(crate) fn check_registry(&mut self, package_ident: &Ident, resolved: &str) -> Result<(), E> {
        let Some(resolved_host) = url_host(resolved) else {
            return Ok(());
        };

        let registry
            = (self.registry_for)(package_ident)?;

        if url_host(registry).map_or(true, |registry_host| !is_same_registry_host(&resolved_host, &registry_host)) {
            self.foreign_registries.entry(resolved_host)
                .or_insert_with(|| registry.to_string());
        }

        Ok(())
    }

    pub(crate) fn finish(self) -> LockfileImport {
        let LockfileImporter {mut pinned, pinned_by_alias, preferred_versions, foreign_registries, mut warnings, ..} = self;

        for (descriptor, version) in pinned_by_alias {
            pinned.entry(descriptor)
                .or_insert(version);
        }

        for (host, registry) in foreign_registries {
            warnings.push(format!(
                "Some packages were locked from {}, which isn't the registry Yarn is configured to use for them ({}); they'll be fetched from the configured registry (see the npmRegistryServer and npmScopes settings)",
                host.to_print_string(),
                registry.to_print_string(),
            ));
        }

        let pins = pinned.into_iter()
            .map(|(descriptor, version)| {
                let locator
                    = Locator::new(descriptor.ident.clone(), ShorthandReference {version}.into());

                (descriptor, locator)
            })
            .collect();

        LockfileImport {
            pins,
            preferred_versions,
            warnings,
        }
    }
}

/// The registry the tests fetch every package from (the default one).
#[cfg(test)]
pub(crate) fn test_registry_for(_: &Ident) -> Result<&'static str, std::convert::Infallible> {
    Ok("https://registry.npmjs.org")
}

#[cfg(test)]
mod tests {
    use zpm_primitives::Ident;

    use super::{is_npm_tarball_url, normalize_workspace_path};

    #[test]
    fn matches_npm_tarball_urls() {
        // Ported from Berry's LegacyMigrationResolver tests
        let tests = [
            ("lodash", "http://registry.npmjs.org/lodash/-/lodash-4.17.21.tgz"),
            ("@types/no-deps", "https://foo.bar/@types%2fno-deps/-/no-deps-1.0.0.tgz"),
            ("@scope/package-name", "https://company.jfrog.io/company/api/npm/registry-name/@scope/package-name/-/@scope/package-name-1.0.0.tgz#eeeec1e4e8850bed0468f938292b06cda793bf34"),
            ("@scope/package-name", "https://packages.example.com/artifactory/api/npm/registry-name/@scope/package-name/-/@scope/package-name-1.0.0.tgz#eeeec1e4e8850bed0468f938292b06cda793bf34"),
            ("@fortawesome/vue-fontawesome", "https://npm.fontawesome.com/@fortawesome/vue-fontawesome/-/0.1.10/vue-fontawesome-0.1.10.tgz#eeeec1e4e8850bed0468f938292b06cda793bf34"),
            ("yargs", "https://registry.npm.taobao.org/yargs/download/yargs-12.0.5.tgz?cache=0&other_urls=https%3A%2F%2Fregistry.npm.taobao.org%2Fyargs%2Fdownload%2Fyargs-12.0.5.tgz#05f5997b609647b64f66b81e3b4b10a368e7ad13"),
            ("yn", "https://nexusrepomgr.$CORPORATION.com/repository/npm-proxy/yn/-/yn-3.1.1.tgz#1e87401a09d767c1d5eab26a6e4c185182d2eb50"),
            ("@datadog/build-plugin", "https://npm.pkg.github.com/download/@datadog/build-plugin/0.3.2/92bb5d31f0463b9c175da48fcdbc5a6743ba65d9b337383c4a2deae2ad7dd531"),
            ("@foo/bar", "https://npm.pkg.github.com/download/@foo/bar/1.0.0/45936cf20c2c6a884858e18ee56d7c8db9ca080e47929e1691bef048ee2802cf#1c16d31238ac5f93e311b44b0eced1f8251d44d4"),
            ("no-deps", "no-deps-1.0.0.tgz#8d556c1e3e6c953ea16689c506073d5fa26b957f"),
        ];

        for (ident, resolved) in tests {
            assert!(is_npm_tarball_url(resolved, &Ident::new(ident)), "{resolved}");
        }

        let negative_tests = [
            ("react-input-range", "git://github.com/nash-io/react-input-range#7895c98aaadb0f115557efd17330e10da8b785c7"),
            ("left-pad", "https://codeload.github.com/stevemao/left-pad/tar.gz/5fa9b3e5d1e5e1e3fef1ba3c5f6e8c1b3a1e1e1e"),
            ("left-pad", "https://example.com/left-pad-1.3.0.tgz"),
            // The tarball of another package (for example because of an override)
            ("lodash", "https://registry.yarnpkg.com/underscore/-/underscore-1.13.0.tgz"),
        ];

        for (ident, resolved) in negative_tests {
            assert!(!is_npm_tarball_url(resolved, &Ident::new(ident)), "{resolved}");
        }
    }

    #[test]
    fn matches_npm_tarball_urls_with_query_strings() {
        let tests = [
            // Taobao / npmmirror, with and without a second tarball url in `other_urls`
            ("yargs", "https://registry.npm.taobao.org/yargs/download/yargs-12.0.5.tgz?cache=0&sync_timestamp=1600000000000&other_urls=https%3A%2F%2Fregistry.npm.taobao.org%2Fyargs%2Fdownload%2Fyargs-12.0.5.tgz#05f5997b609647b64f66b81e3b4b10a368e7ad13"),
            ("yargs", "https://registry.npm.taobao.org/yargs/download/yargs-12.0.5.tgz?cache=0&sync_timestamp=1600000000000#05f5997b609647b64f66b81e3b4b10a368e7ad13"),
            ("lodash", "https://registry.npmmirror.com/lodash/-/lodash-4.17.21.tgz?cache=0#c2e54ad5fd1a7da46f4cdaa9a8f1df1cf1ab7a6c"),
            ("lodash", "https://registry.npmmirror.com/lodash/-/lodash-4.17.21.tgz?cache=0"),
            ("@scope/package-name", "https://company.jfrog.io/company/api/npm/registry-name/@scope/package-name/-/@scope/package-name-1.0.0.tgz?foo=bar#eeeec1e4e8850bed0468f938292b06cda793bf34"),
        ];

        for (ident, resolved) in tests {
            assert!(is_npm_tarball_url(resolved, &Ident::new(ident)), "{resolved}");
        }

        let negative_tests = [
            // Still not a registry tarball path
            ("left-pad", "https://example.com/left-pad-1.3.0.tgz?cache=0#5fa9b3e5d1e5e1e3fef1ba3c5f6e8c1b3a1e1e1e"),
            // The query string mentions our package, but the tarball is another one
            ("lodash", "https://registry.yarnpkg.com/underscore/-/underscore-1.13.0.tgz?other_urls=https%3A%2F%2Fregistry.yarnpkg.com%2Flodash%2F-%2Flodash-1.0.0.tgz"),
        ];

        for (ident, resolved) in negative_tests {
            assert!(!is_npm_tarball_url(resolved, &Ident::new(ident)), "{resolved}");
        }
    }

    #[test]
    fn normalizes_workspace_paths() {
        assert_eq!(normalize_workspace_path("."), "");
        assert_eq!(normalize_workspace_path(""), "");
        assert_eq!(normalize_workspace_path("./packages/a"), "packages/a");
        assert_eq!(normalize_workspace_path("packages/a/"), "packages/a");
    }
}
