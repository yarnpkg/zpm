//! The packages a branch adds, removes, or updates, as told by its lockfile.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use zpm_primitives::{EcosystemName, Ident, Locator, Reference};
use zpm_semver::Version;
use zpm_utils::ToFileString;

use crate::{ecosystems::EcosystemExt, lockfile::Lockfile};

use super::{diff::PackageDiff, metadata::PackageInfo};

/// Where the code of a package is fetched from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    Npm,
    Pypi,
    Cargo,
    Git,
    Url,
    /// Files of the project itself (`file:`, `portal:`, `link:`, `exec:`)
    Local,
    Builtin,
}

/// How far the new version of a package is from the one it replaces. The
/// variants are ordered by how much attention they deserve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateKind {
    Major,
    Downgrade,
    Minor,
    Patch,
    Prerelease,

    /// Same version, fetched from somewhere else (another commit, another
    /// tarball, another patch)
    Changed,
}

impl UpdateKind {
    pub fn between(from: &Version, to: &Version) -> UpdateKind {
        if to < from {
            UpdateKind::Downgrade
        } else if to.major != from.major {
            UpdateKind::Major
        } else if to.minor != from.minor {
            UpdateKind::Minor
        } else if to.patch != from.patch {
            UpdateKind::Patch
        } else if to.rc != from.rc {
            UpdateKind::Prerelease
        } else {
            UpdateKind::Changed
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            UpdateKind::Major => "major",
            UpdateKind::Downgrade => "downgrade",
            UpdateKind::Minor => "minor",
            UpdateKind::Patch => "patch",
            UpdateKind::Prerelease => "prerelease",
            UpdateKind::Changed => "changed",
        }
    }
}

/// The reference a locator is fetched through, patches set aside.
pub fn physical_reference(reference: &Reference) -> &Reference {
    match reference {
        Reference::Patch(params) => physical_reference(&params.inner.0.reference),
        Reference::Virtual(params) => physical_reference(&params.inner),
        Reference::Qualified(params) => physical_reference(&params.inner),
        _ => reference,
    }
}

/// The name a package is published under, which isn't the one it's
/// installed as when it's aliased.
pub fn package_name(locator: &Locator) -> &Ident {
    match &locator.reference {
        Reference::Registry(params) => &params.ident,
        Reference::PypiRegistry(params) => &params.ident,
        Reference::CargoRegistry(params) => &params.ident,
        Reference::Patch(params) => package_name(&params.inner.0),
        _ => &locator.ident,
    }
}

/// The ecosystem a package is part of, patches set aside.
fn package_ecosystem(locator: &Locator) -> EcosystemName {
    match &locator.reference {
        Reference::Patch(params) => package_ecosystem(&params.inner.0),
        _ => EcosystemName::of_dependent(locator),
    }
}

/// What tells a package apart from the others. Its name isn't enough: the
/// npm package and the crate that share one have nothing else in common.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PackageKey {
    pub name: Ident,
    pub ecosystem: EcosystemName,
}

impl PackageKey {
    pub fn of(locator: &Locator) -> Self {
        Self {
            name: package_name(locator).clone(),
            ecosystem: package_ecosystem(locator),
        }
    }
}

pub fn origin_of(reference: &Reference) -> Origin {
    match physical_reference(reference) {
        Reference::Shorthand(_) | Reference::Registry(_)
            => Origin::Npm,

        Reference::PypiShorthand(_) | Reference::PypiRegistry(_)
            => Origin::Pypi,

        Reference::CargoShorthand(_) | Reference::CargoRegistry(_)
            => Origin::Cargo,

        Reference::Git(_) | Reference::CargoGit(_)
            => Origin::Git,

        Reference::Url(_)
            => Origin::Url,

        Reference::Builtin(_)
            => Origin::Builtin,

        _
            => Origin::Local,
    }
}

/// The ecosystem to name along with a package; none for the default one,
/// which goes without saying.
pub fn ecosystem_label(ecosystem: EcosystemName) -> Option<String> {
    (ecosystem != EcosystemName::DEFAULT)
        .then(|| ecosystem.to_file_string())
}

fn short_hash(hash: &str) -> &str {
    &hash[..hash.len().min(7)]
}

/// A reference as a reviewer would want to read it: what tells two
/// resolutions of the same version apart, without the noise.
pub fn describe_reference(reference: &Reference) -> String {
    match reference {
        Reference::Git(params) => {
            let urls
                = params.git.repo.to_urls();
            let url
                = urls.last().map(|url| url.as_str()).unwrap_or_default();

            format!("{}#{}", url, short_hash(&params.git.commit))
        },

        Reference::Tarball(params) => {
            match &params.hash {
                Some(hash) => format!("file:{}#{}", params.path, short_hash(&hash.to_file_string())),
                None => format!("file:{}", params.path),
            }
        },

        Reference::Folder(params) => {
            match &params.hash {
                Some(hash) => format!("file:{}#{}", params.path, short_hash(&hash.to_file_string())),
                None => format!("file:{}", params.path),
            }
        },

        Reference::Portal(params) => {
            match &params.hash {
                Some(hash) => format!("portal:{}#{}", params.path, short_hash(&hash.to_file_string())),
                None => format!("portal:{}", params.path),
            }
        },

        Reference::Exec(params) => {
            match &params.hash {
                Some(hash) => format!("exec:{}#{}", params.path, short_hash(&hash.to_file_string())),
                None => format!("exec:{}", params.path),
            }
        },

        Reference::Patch(params) => {
            let patch = match params.path.as_str() {
                "<builtin>" => "builtin patch".to_string(),
                path => format!("patch {}", path),
            };

            match &params.checksum {
                Some(checksum) => format!("{} ({})", patch, short_hash(&checksum.to_file_string())),
                None => patch,
            }
        },

        Reference::Virtual(params)
            => describe_reference(&params.inner),

        _
            => reference.to_file_string(),
    }
}

/// The packages of a lockfile, each with its versions. A version can be
/// locked by more than one locator (a package and its patched copy).
#[derive(Debug, Default)]
pub struct LockedPackages {
    packages: BTreeMap<PackageKey, BTreeMap<Version, BTreeSet<Locator>>>,
}

impl LockedPackages {
    pub fn from_lockfile(lockfile: &Lockfile) -> Self {
        let mut packages: BTreeMap<PackageKey, BTreeMap<Version, BTreeSet<Locator>>>
            = BTreeMap::new();

        let entries
            = lockfile.entries.iter()
                .chain(lockfile.transient_entries.iter());

        for (locator, entry) in entries {
            if locator.reference.is_workspace_reference() {
                continue;
            }

            packages.entry(PackageKey::of(locator))
                .or_default()
                .entry(entry.resolution.version.clone())
                .or_default()
                .insert(locator.clone());
        }

        Self {packages}
    }

    pub fn iter_locators(&self) -> impl Iterator<Item = &Locator> {
        self.packages.values()
            .flat_map(|versions| versions.values())
            .flat_map(|locators| locators.iter())
    }
}

/// The locator that stands for a version: the package itself rather than
/// its patched copy, when both are locked.
fn primary_locator(locators: &BTreeSet<Locator>) -> &Locator {
    locators.iter()
        .find(|locator| !matches!(locator.reference, Reference::Patch(_)))
        .or_else(|| locators.iter().next())
        .expect("A locked version always has at least one locator")
}

fn describe_locators(locators: &BTreeSet<Locator>) -> String {
    locators.iter()
        .map(|locator| describe_reference(&locator.reference))
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockedVersion {
    pub version: String,

    /// What the version is fetched through, for the packages that don't
    /// come from a registry
    pub reference: String,

    #[serde(skip)]
    pub locator: Locator,
}

impl LockedVersion {
    fn new(version: &Version, locators: &BTreeSet<Locator>) -> Self {
        Self {
            version: version.to_file_string(),
            reference: describe_locators(locators),
            locator: primary_locator(locators).clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageUpdate {
    pub name: String,
    pub ecosystem: EcosystemName,
    pub origin: Origin,
    pub kind: UpdateKind,
    pub from: LockedVersion,
    pub to: LockedVersion,

    /// Whether the previous version is still installed, for other dependents
    pub from_kept: bool,

    /// The workspaces that depend on the new version themselves
    pub dependents: Vec<String>,

    /// The workspaces that install the new version, directly or through
    /// other packages
    pub workspaces: Vec<String>,

    pub info: Option<PackageInfo>,

    /// The license of the previous version, when the new one changed it
    pub previous_license: Option<String>,

    pub diff: Option<PackageDiff>,

    /// Where to read about the new version
    pub url: Option<String>,

    /// Where to compare the two versions
    pub compare_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageAddition {
    pub name: String,
    pub ecosystem: EcosystemName,
    pub origin: Origin,
    #[serde(flatten)]
    pub locked: LockedVersion,
    pub dependents: Vec<String>,

    /// The workspaces that install the package, directly or through other
    /// packages
    pub workspaces: Vec<String>,

    pub info: Option<PackageInfo>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageRemoval {
    pub name: String,
    pub ecosystem: EcosystemName,
    pub origin: Origin,
    pub version: String,

    /// Whether other versions of the package are still installed
    pub others_remain: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageChanges {
    pub updated: Vec<PackageUpdate>,
    pub added: Vec<PackageAddition>,
    pub removed: Vec<PackageRemoval>,
}

impl PackageChanges {
    pub fn is_empty(&self) -> bool {
        self.updated.is_empty() && self.added.is_empty() && self.removed.is_empty()
    }
}

/// Compares the packages of two lockfiles.
///
/// A lockfile doesn't say which version replaced which, and a package can be
/// locked to several versions at once, so the versions that appeared are
/// each paired with the closest version that the base had: preferably one
/// that went away, and preferably a lower one.
pub fn diff_packages(base: &LockedPackages, head: &LockedPackages) -> PackageChanges {
    let mut changes
        = PackageChanges::default();

    let keys
        = base.packages.keys()
            .chain(head.packages.keys())
            .collect::<BTreeSet<_>>();

    for key in keys {
        let base_versions
            = base.packages.get(key);
        let head_versions
            = head.packages.get(key);

        match (base_versions, head_versions) {
            (None, Some(head_versions)) => {
                for (version, locators) in head_versions {
                    changes.added.push(PackageAddition {
                        name: key.name.as_str().to_string(),
                        ecosystem: key.ecosystem,
                        origin: origin_of(&primary_locator(locators).reference),
                        locked: LockedVersion::new(version, locators),
                        dependents: Vec::new(),
                        workspaces: Vec::new(),
                        info: None,
                        url: None,
                    });
                }
            },

            (Some(base_versions), None) => {
                for (version, locators) in base_versions {
                    changes.removed.push(PackageRemoval {
                        name: key.name.as_str().to_string(),
                        ecosystem: key.ecosystem,
                        origin: origin_of(&primary_locator(locators).reference),
                        version: version.to_file_string(),
                        others_remain: false,
                    });
                }
            },

            (Some(base_versions), Some(head_versions)) => {
                diff_versions(&mut changes, key, base_versions, head_versions);
            },

            (None, None) => {
                unreachable!("The key comes from one of the two lockfiles");
            },
        }
    }

    changes.updated.sort_by(|a, b| {
        a.kind.cmp(&b.kind)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.to.version.cmp(&b.to.version))
    });

    changes
}

fn diff_versions(changes: &mut PackageChanges, key: &PackageKey, base_versions: &BTreeMap<Version, BTreeSet<Locator>>, head_versions: &BTreeMap<Version, BTreeSet<Locator>>) {
    let removed_versions
        = base_versions.keys()
            .filter(|version| !head_versions.contains_key(version))
            .collect::<BTreeSet<_>>();

    let mut replaced_versions
        = BTreeSet::new();

    let make_update = |from: &Version, to: &Version, kind: UpdateKind| {
        let to_locators
            = &head_versions[to];

        PackageUpdate {
            name: key.name.as_str().to_string(),
            ecosystem: key.ecosystem,
            origin: origin_of(&primary_locator(to_locators).reference),
            kind,
            from: LockedVersion::new(from, &base_versions[from]),
            to: LockedVersion::new(to, to_locators),
            from_kept: head_versions.contains_key(from),
            dependents: Vec::new(),
            workspaces: Vec::new(),
            info: None,
            previous_license: None,
            diff: None,
            url: None,
            compare_url: None,
        }
    };

    for (to, to_locators) in head_versions {
        let Some(base_locators) = base_versions.get(to) else {
            let from
                = removed_versions.range::<Version, _>(..to).next_back().copied()
                    .or_else(|| base_versions.range::<Version, _>(..to).next_back().map(|(version, _)| version))
                    .or_else(|| removed_versions.iter().next().copied())
                    .or_else(|| base_versions.keys().next())
                    .expect("The base has at least one version of the package");

            replaced_versions.insert(from);
            changes.updated.push(make_update(from, to, UpdateKind::between(from, to)));

            continue;
        };

        if base_locators != to_locators {
            changes.updated.push(make_update(to, to, UpdateKind::Changed));
        }
    }

    for version in removed_versions {
        if replaced_versions.contains(version) {
            continue;
        }

        changes.removed.push(PackageRemoval {
            name: key.name.as_str().to_string(),
            ecosystem: key.ecosystem,
            origin: origin_of(&primary_locator(&base_versions[version]).reference),
            version: version.to_file_string(),
            others_remain: true,
        });
    }
}

#[cfg(test)]
mod tests {
    use zpm_utils::FromFileString;

    use crate::{lockfile::LockfileEntry, resolvers::Resolution};

    use super::*;

    fn lockfile(locators: &[&str]) -> Lockfile {
        let mut lockfile
            = Lockfile::new();

        for locator in locators {
            let locator
                = Locator::from_file_string(locator).unwrap();

            // The version of a package comes from its manifest; the tests
            // write it right after the last `@` or `:` of the locator
            let version = match physical_reference(&locator.reference) {
                Reference::Shorthand(params) => params.version.clone(),
                Reference::Registry(params) => params.version.clone(),
                Reference::PypiShorthand(params) => Version::from_file_string(&params.version.to_file_string()).unwrap(),
                Reference::CargoShorthand(params) => Version::from_file_string(&params.version.to_file_string()).unwrap(),
                Reference::CargoRegistry(params) => Version::from_file_string(&params.version.to_file_string()).unwrap(),
                _ => Version::from_file_string("1.0.0").unwrap(),
            };

            lockfile.entries.insert(locator.clone(), LockfileEntry {
                checksum: None,
                resolution: Resolution::new_empty(locator, version),
            });
        }

        lockfile
    }

    fn diff(base: &[&str], head: &[&str]) -> PackageChanges {
        diff_packages(
            &LockedPackages::from_lockfile(&lockfile(base)),
            &LockedPackages::from_lockfile(&lockfile(head)),
        )
    }

    fn updates(changes: &PackageChanges) -> Vec<String> {
        changes.updated.iter()
            .map(|update| format!("{} {} -> {} ({})", update.name, update.from.version, update.to.version, update.kind.label()))
            .collect()
    }

    fn removals(changes: &PackageChanges) -> Vec<String> {
        changes.removed.iter()
            .map(|removal| format!("{} {}", removal.name, removal.version))
            .collect()
    }

    #[test]
    fn classifies_updates_by_the_first_component_that_changed() {
        let version
            = |version: &str| Version::from_file_string(version).unwrap();

        assert_eq!(UpdateKind::between(&version("1.2.3"), &version("2.0.0")), UpdateKind::Major);
        assert_eq!(UpdateKind::between(&version("1.2.3"), &version("1.3.0")), UpdateKind::Minor);
        assert_eq!(UpdateKind::between(&version("1.2.3"), &version("1.2.4")), UpdateKind::Patch);
        assert_eq!(UpdateKind::between(&version("1.2.3-rc.1"), &version("1.2.3-rc.2")), UpdateKind::Prerelease);
        assert_eq!(UpdateKind::between(&version("1.2.3-rc.1"), &version("1.2.3")), UpdateKind::Prerelease);
        assert_eq!(UpdateKind::between(&version("2.0.0-rc.1"), &version("1.9.0")), UpdateKind::Downgrade);
        assert_eq!(UpdateKind::between(&version("1.2.3"), &version("1.2.2")), UpdateKind::Downgrade);
    }

    #[test]
    fn reports_nothing_for_identical_lockfiles() {
        let changes
            = diff(&["foo@npm:1.0.0", "bar@npm:2.0.0"], &["foo@npm:1.0.0", "bar@npm:2.0.0"]);

        assert!(changes.is_empty());
    }

    #[test]
    fn tells_added_updated_and_removed_packages_apart() {
        let changes
            = diff(&["foo@npm:1.0.0", "gone@npm:3.0.0"], &["foo@npm:1.1.0", "new@npm:0.1.0"]);

        assert_eq!(updates(&changes), vec!["foo 1.0.0 -> 1.1.0 (minor)"]);
        assert_eq!(changes.added.iter().map(|addition| addition.name.as_str()).collect::<Vec<_>>(), vec!["new"]);
        assert_eq!(removals(&changes), vec!["gone 3.0.0"]);
        assert!(!changes.removed[0].others_remain);
    }

    #[test]
    fn pairs_each_new_version_with_the_closest_one_that_went_away() {
        let changes
            = diff(&["foo@npm:1.0.0", "foo@npm:2.0.0"], &["foo@npm:1.1.0", "foo@npm:2.1.0"]);

        assert_eq!(updates(&changes), vec!["foo 1.0.0 -> 1.1.0 (minor)", "foo 2.0.0 -> 2.1.0 (minor)"]);
        assert!(changes.removed.is_empty());
    }

    #[test]
    fn lists_the_versions_that_nothing_replaced_as_removed() {
        let changes
            = diff(&["foo@npm:1.0.0", "foo@npm:1.5.0"], &["foo@npm:1.6.0"]);

        assert_eq!(updates(&changes), vec!["foo 1.5.0 -> 1.6.0 (minor)"]);
        assert_eq!(removals(&changes), vec!["foo 1.0.0"]);
        assert!(changes.removed[0].others_remain);
    }

    #[test]
    fn compares_additional_copies_with_the_version_that_stays() {
        let changes
            = diff(&["foo@npm:1.0.0"], &["foo@npm:1.0.0", "foo@npm:2.0.0"]);

        assert_eq!(updates(&changes), vec!["foo 1.0.0 -> 2.0.0 (major)"]);
        assert!(changes.updated[0].from_kept);
        assert!(changes.removed.is_empty());
    }

    #[test]
    fn reports_downgrades() {
        let changes
            = diff(&["foo@npm:2.0.0"], &["foo@npm:1.4.0"]);

        assert_eq!(updates(&changes), vec!["foo 2.0.0 -> 1.4.0 (downgrade)"]);
    }

    #[test]
    fn names_aliased_packages_after_what_they_install() {
        let changes
            = diff(&["esbuild@npm:esbuild-wasm@0.23.0"], &["esbuild@npm:esbuild-wasm@0.23.1"]);

        assert_eq!(updates(&changes), vec!["esbuild-wasm 0.23.0 -> 0.23.1 (patch)"]);
    }

    #[test]
    fn doesnt_compare_the_packages_of_different_ecosystems() {
        let changes = diff(
            &["foo@npm:2.0.0"],
            &["foo@npm:2.0.0", "foo@pypi:1.5.0", "foo@cargo:1.0.0"],
        );

        assert!(changes.updated.is_empty());
        assert!(changes.removed.is_empty());

        let added = changes.added.iter()
            .map(|addition| (addition.name.as_str(), addition.ecosystem, addition.origin, addition.locked.version.as_str()))
            .collect::<Vec<_>>();

        assert_eq!(added, vec![
            ("foo", EcosystemName::Pypi, Origin::Pypi, "1.5.0"),
            ("foo", EcosystemName::Cargo, Origin::Cargo, "1.0.0"),
        ]);
    }

    #[test]
    fn tells_a_package_from_its_namesake_even_at_the_same_version() {
        let changes
            = diff(&["foo@npm:1.0.0"], &["foo@cargo:1.0.0"]);

        assert!(changes.updated.is_empty());

        assert_eq!(removals(&changes), vec!["foo 1.0.0"]);
        assert_eq!(changes.removed[0].ecosystem, EcosystemName::Npm);
        assert!(!changes.removed[0].others_remain);

        assert_eq!(changes.added.len(), 1);
        assert_eq!(changes.added[0].ecosystem, EcosystemName::Cargo);
    }

    #[test]
    fn names_aliased_crates_after_what_they_install() {
        let changes
            = diff(&["foo@cargo:1.0.0"], &["foo@cargo:1.0.0", "foo-next@cargo:foo@1.1.0"]);

        assert_eq!(updates(&changes), vec!["foo 1.0.0 -> 1.1.0 (minor)"]);
    }

    #[test]
    fn finds_the_ecosystem_of_the_packages_that_dont_come_from_a_registry() {
        let key_of
            = |locator: &str| PackageKey::of(&Locator::from_file_string(locator).unwrap());

        assert_eq!(key_of("foo@git:https://github.com/yarnpkg/foo.git#commit=1111111111111111111111111111111111111111").ecosystem, EcosystemName::Npm);
        assert_eq!(key_of("foo@ecosystem:pypi/git:https://github.com/yarnpkg/foo.git#commit=1111111111111111111111111111111111111111").ecosystem, EcosystemName::Pypi);
        assert_eq!(key_of("foo@cargo:git+https://github.com/yarnpkg/foo.git#commit=1111111111111111111111111111111111111111&version=1.0.0").ecosystem, EcosystemName::Cargo);
        assert_eq!(key_of("foo@patch:foo%40pypi%3A1.0.0#./foo.patch").ecosystem, EcosystemName::Pypi);
    }

    #[test]
    fn reports_the_versions_resolved_through_another_reference() {
        let changes = diff(
            &["foo@git:https://github.com/yarnpkg/foo.git#commit=1111111111111111111111111111111111111111"],
            &["foo@git:https://github.com/yarnpkg/foo.git#commit=2222222222222222222222222222222222222222"],
        );

        assert_eq!(updates(&changes), vec!["foo 1.0.0 -> 1.0.0 (changed)"]);
        assert_eq!(changes.updated[0].origin, Origin::Git);
        assert_eq!(changes.updated[0].from.reference, "https://github.com/yarnpkg/foo.git#1111111");
        assert_eq!(changes.updated[0].to.reference, "https://github.com/yarnpkg/foo.git#2222222");
    }

    #[test]
    fn sorts_the_updates_by_how_much_they_change() {
        let changes = diff(
            &["a@npm:1.0.0", "b@npm:1.0.0", "c@npm:1.0.0", "d@npm:2.0.0"],
            &["a@npm:1.0.1", "b@npm:2.0.0", "c@npm:1.1.0", "d@npm:1.0.0"],
        );

        assert_eq!(updates(&changes), vec![
            "b 1.0.0 -> 2.0.0 (major)",
            "d 2.0.0 -> 1.0.0 (downgrade)",
            "c 1.0.0 -> 1.1.0 (minor)",
            "a 1.0.0 -> 1.0.1 (patch)",
        ]);
    }
}
