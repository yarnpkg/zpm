//! Shared logic of the imports of lockfiles written by other package managers
//! (Yarn Classic, npm, pnpm).
//!
//! Those lockfiles can't be reused as-is, but they tell us which version each
//! package was locked to. We record them as pinned resolutions (the lockfile
//! we build has an outdated version, so the install resolves each pinned
//! locator again instead of trusting its entry), so that the first install
//! keeps the versions the project was locked to instead of resolving
//! everything to the latest versions available.

use std::{collections::{BTreeMap, BTreeSet}, sync::LazyLock};

use regex::Regex;
use zpm_config::Configuration;
use zpm_primitives::{Descriptor, Ident, Locator, Range, RegistrySemverRange, RegistryTagRange, ShorthandReference};
use zpm_utils::{DataType, FromFileString, Path, ToHumanString};

use crate::{
    error::Error,
    http_npm,
    lockfile::{Lockfile, LockfileEntry},
    lockfile_npm, lockfile_pnpm,
    resolvers::Resolution,
};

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
pub fn is_npm_tarball_url(resolved: &str, ident: &Ident) -> bool {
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
pub fn normalize_registry_range(selector: &str) -> Option<Range> {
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
pub fn registry_package_ident(descriptor: &Descriptor) -> Option<&Ident> {
    match &descriptor.range {
        Range::RegistrySemver(params) => Some(params.ident.as_ref().unwrap_or(&descriptor.ident)),
        Range::RegistryTag(params) => Some(params.ident.as_ref().unwrap_or(&descriptor.ident)),
        _ => None,
    }
}

pub struct LockfileImport {
    pub lockfile: Lockfile,

    /// Number of descriptors that will keep the version they were locked to.
    pub pinned_count: usize,

    /// Messages to report to the user about the entries we couldn't import.
    pub warnings: Vec<String>,
}

/// Collects what a foreign lockfile says about the packages it locked, then
/// builds the lockfile the install will use to keep them.
pub struct LockfileImporter<'a> {
    config: &'a Configuration,

    pinned: BTreeMap<Descriptor, zpm_semver::Version>,

    // The inner descriptors of aliases can also be pinned on their own; in
    // case of conflict the regular descriptor wins
    pinned_by_alias: BTreeMap<Descriptor, zpm_semver::Version>,

    preferred_versions: BTreeMap<Ident, BTreeSet<zpm_semver::Version>>,

    foreign_registries: BTreeMap<String, String>,

    warnings: Vec<String>,
    reported_warnings: BTreeSet<String>,
}

impl<'a> LockfileImporter<'a> {
    pub fn new(config: &'a Configuration) -> Self {
        Self {
            config,
            pinned: BTreeMap::new(),
            pinned_by_alias: BTreeMap::new(),
            preferred_versions: BTreeMap::new(),
            foreign_registries: BTreeMap::new(),
            warnings: Vec::new(),
            reported_warnings: BTreeSet::new(),
        }
    }

    /// Queues a message for the user; the same message is only reported once.
    pub fn warn(&mut self, message: String) {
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
    pub fn pin(&mut self, descriptor: &Descriptor, version: &zpm_semver::Version) -> bool {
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
    pub fn prefer(&mut self, ident: Ident, version: zpm_semver::Version) {
        self.preferred_versions.entry(ident)
            .or_default()
            .insert(version);
    }

    /// Other package managers store the tarball urls in their lockfiles,
    /// whereas we always fetch the packages from the configured registry;
    /// we remember the hosts that don't match to warn about them.
    pub fn check_registry(&mut self, package_ident: &Ident, resolved: &str) -> Result<(), Error> {
        let Some(resolved_host) = url_host(resolved) else {
            return Ok(());
        };

        let registry
            = http_npm::get_registry_for_ident(self.config, Some(package_ident), false)?;

        if url_host(registry).map_or(true, |registry_host| !is_same_registry_host(&resolved_host, &registry_host)) {
            self.foreign_registries.entry(resolved_host)
                .or_insert_with(|| registry.to_string());
        }

        Ok(())
    }

    pub fn finish(self) -> LockfileImport {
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

        let mut lockfile
            = Lockfile::new();

        lockfile.metadata.version = 1;

        let pinned_count
            = pinned.len();

        for (descriptor, version) in pinned {
            let locator
                = Locator::new(descriptor.ident.clone(), ShorthandReference {version}.into());

            lockfile.entries.insert(locator.clone(), LockfileEntry {
                checksum: None,
                resolution: Resolution::new_empty(locator.clone(), Default::default()),
            });

            lockfile.resolutions.insert(descriptor, locator);
        }

        lockfile.preferred_versions
            = preferred_versions;

        LockfileImport {
            lockfile,
            pinned_count,
            warnings,
        }
    }
}

/// The package managers whose lockfiles we can import when the project
/// doesn't have a Yarn lockfile yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignLockfileFormat {
    Npm,
    Pnpm,
}

impl ForeignLockfileFormat {
    pub fn tool_name(&self) -> &'static str {
        match self {
            ForeignLockfileFormat::Npm => "npm",
            ForeignLockfileFormat::Pnpm => "pnpm",
        }
    }
}

pub struct ForeignLockfile {
    pub format: ForeignLockfileFormat,

    /// Location of the lockfile, relative to the project root.
    pub rel_path: &'static str,

    /// Whether the file is only a copy of the lockfile that the package
    /// manager keeps for itself; it's only used when no other lockfile is
    /// around.
    pub is_fallback: bool,
}

/// The lockfiles we can import, in order of precedence. A shrinkwrap takes
/// precedence over a `package-lock.json` (as it does for npm); a project
/// that has both a pnpm and an npm lockfile most likely moved from the
/// latter to the former (`pnpm import`), leaving it behind.
pub const FOREIGN_LOCKFILES: &[ForeignLockfile] = &[
    ForeignLockfile {format: ForeignLockfileFormat::Pnpm, rel_path: "pnpm-lock.yaml", is_fallback: false},
    ForeignLockfile {format: ForeignLockfileFormat::Npm, rel_path: "npm-shrinkwrap.json", is_fallback: false},
    ForeignLockfile {format: ForeignLockfileFormat::Npm, rel_path: "package-lock.json", is_fallback: false},

    // pnpm keeps a copy of the lockfile of the last install in its virtual
    // store, which is all we have when the project doesn't commit its own
    ForeignLockfile {format: ForeignLockfileFormat::Pnpm, rel_path: "node_modules/.pnpm/lock.yaml", is_fallback: true},
];

/// Returns the foreign lockfile to import from the given folder, along with
/// the other lockfiles that are ignored because of it.
pub fn find_foreign_lockfile(project_cwd: &Path) -> Option<(&'static ForeignLockfile, Vec<&'static ForeignLockfile>)> {
    let mut found = FOREIGN_LOCKFILES.iter()
        .filter(|candidate| project_cwd.with_join_str(candidate.rel_path).fs_is_file());

    let selected
        = found.next()?;

    let ignored = found
        .filter(|candidate| !candidate.is_fallback)
        .collect();

    Some((selected, ignored))
}

/// What the import of a foreign lockfile needs to know about the project.
pub struct ForeignLockfileContext<'a> {
    pub config: &'a Configuration,

    /// The paths of the workspaces, relative to the project root (the root
    /// workspace being the empty string).
    pub workspace_paths: BTreeSet<String>,
}

impl ForeignLockfileContext<'_> {
    /// Foreign lockfiles list their workspaces by path; we warn about those
    /// Yarn doesn't know about, since their dependencies won't be installed.
    pub fn check_workspace(&self, importer: &mut LockfileImporter, lockfile_name: &str, rel_path: &str) {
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

pub fn normalize_workspace_path(rel_path: &str) -> String {
    let rel_path = rel_path.trim_start_matches("./")
        .trim_end_matches('/');

    match rel_path {
        "." => String::new(),
        rel_path => rel_path.to_string(),
    }
}

/// The outcome of reading a foreign lockfile.
pub enum ForeignLockfileImport {
    Imported(LockfileImport),

    /// The lockfile couldn't be read (syntax error, unsupported version,
    /// ...); dependencies will be resolved again.
    Unreadable(String),
}

pub fn import_foreign_lockfile(lockfile: &ForeignLockfile, data: &str, context: &ForeignLockfileContext) -> Result<ForeignLockfileImport, Error> {
    match lockfile.format {
        ForeignLockfileFormat::Npm => lockfile_npm::from_npm_lockfile(data, lockfile.rel_path, context),
        ForeignLockfileFormat::Pnpm => lockfile_pnpm::from_pnpm_lockfile(data, lockfile.rel_path, context),
    }
}

#[cfg(test)]
pub(crate) fn test_config() -> Configuration {
    use zpm_utils::ToFileString;

    let context = zpm_config::ConfigurationContext {
        env: [("YARN_GLOBAL_FOLDER".to_string(), Path::temp_root_dir().unwrap().with_join_str("zpm-test").to_file_string())].into(),
        user_cwd: None,
        project_cwd: None,
        package_cwd: None,
    };

    Configuration::load(&context, &mut zpm_utils::LastModifiedAt::new()).unwrap()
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
