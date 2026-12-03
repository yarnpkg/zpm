//! Import of npm lockfiles (`package-lock.json` and `npm-shrinkwrap.json`).
//!
//! Since lockfile version 2 (npm 7), npm lists every package of the tree in
//! the `packages` field, keyed by the folder it's installed in
//! (`node_modules/foo/node_modules/bar`), along with the ranges it depends
//! on. Applying Node's resolution algorithm within that tree tells us which
//! version each descriptor was locked to. Version 1 lockfiles (npm 5 and 6)
//! nest the packages in their `dependencies` field instead; we flatten them
//! into the same structure, but they don't record the ranges the project
//! itself depends on.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_with::{serde_as, DefaultOnError};
use zpm_parsers::JsonDocument;
use zpm_primitives::{split_ident_and_selector, Descriptor, Ident};
use zpm_utils::{DataType, FromFileString, ToHumanString};

use crate::{
    error::Error,
    lockfile_import::{is_npm_tarball_url, normalize_registry_range, registry_package_ident, ForeignLockfileContext, ForeignLockfileImport, LockfileImporter},
};

/// The highest lockfile version we know about; npm 11 writes version 4 when
/// the tree contains patched packages, but doesn't change the format.
const MAX_LOCKFILE_VERSION: u64 = 4;

#[serde_as]
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackageLockEntry {
    /// Only set when the package isn't installed under its own name (aliases).
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    name: Option<String>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    version: Option<String>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    resolved: Option<String>,

    /// Symlinks to a folder of the project (workspaces, `file:` folders);
    /// `resolved` is then the path of the folder.
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    link: bool,

    /// Packages shipped within the tarball of one of their dependents.
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    in_bundle: bool,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    dependencies: BTreeMap<String, String>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    optional_dependencies: BTreeMap<String, String>,

    /// Only recorded for the root and the workspaces.
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    dev_dependencies: BTreeMap<String, String>,
}

#[serde_as]
#[derive(Debug, Default, Deserialize)]
struct PackageLockV1Entry {
    /// The version, or the specifier of the package for aliases
    /// (`npm:foo@1.0.0`), local folders and git repositories.
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    version: Option<String>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    resolved: Option<String>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    bundled: bool,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    requires: BTreeMap<String, String>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    dependencies: BTreeMap<String, PackageLockV1Entry>,
}

#[serde_as]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackageLock {
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    lockfile_version: Option<u64>,

    #[serde(default)]
    packages: Option<BTreeMap<String, PackageLockEntry>>,

    #[serde(default)]
    dependencies: Option<BTreeMap<String, PackageLockV1Entry>>,
}

/// The location of a package installed in the `node_modules` folder of
/// another location (the root being the empty string).
fn node_modules_location(parent: &str, name: &str) -> String {
    match parent.is_empty() {
        true => format!("node_modules/{}", name),
        false => format!("{}/node_modules/{}", parent, name),
    }
}

/// The name a package is installed under, from its location.
fn name_from_location(location: &str) -> Option<&str> {
    location.rsplit_once("node_modules/")
        .map(|(_, name)| name)
        .filter(|name| !name.is_empty())
}

/// Flattens the nested `dependencies` of a version 1 lockfile into the
/// structure of the `packages` field of the newer versions.
fn flatten_v1_dependencies(parent: &str, dependencies: BTreeMap<String, PackageLockV1Entry>, packages: &mut BTreeMap<String, PackageLockEntry>) {
    for (name, entry) in dependencies {
        let location
            = node_modules_location(parent, &name);

        // Aliases store their target in the version field
        let (alias_name, version) = match entry.version.as_deref().and_then(|version| version.strip_prefix("npm:")) {
            Some(specifier) => {
                let (alias_name, version) = split_ident_and_selector(specifier);
                (Some(alias_name.to_string()), version.map(|version| version.to_string()))
            },

            None => (None, entry.version.clone()),
        };

        // Local folders and git repositories store their source in the version
        // field rather than in the resolved one
        let is_version = version.as_deref()
            .is_some_and(|version| zpm_semver::Version::from_file_string(version).is_ok());

        let resolved = match (entry.resolved, is_version) {
            (Some(resolved), _) => Some(resolved),
            (None, true) => None,
            (None, false) => version.clone(),
        };

        flatten_v1_dependencies(&location, entry.dependencies, packages);

        packages.insert(location, PackageLockEntry {
            name: alias_name,
            version,
            resolved,
            in_bundle: entry.bundled,
            dependencies: entry.requires,
            ..Default::default()
        });
    }
}

fn parse_package_lock(data: &str) -> Result<BTreeMap<String, PackageLockEntry>, String> {
    let package_lock: PackageLock
        = JsonDocument::hydrate_from_str(data)
            .map_err(|error| error.to_string())?;

    match package_lock.lockfile_version {
        Some(version) if (1..=MAX_LOCKFILE_VERSION).contains(&version) => {},
        Some(version) => return Err(format!("lockfile version {} isn't supported", version)),
        None => return Err("the lockfile version is missing".to_string()),
    }

    if let Some(packages) = package_lock.packages {
        return Ok(packages);
    }

    let mut packages
        = BTreeMap::new();

    if let Some(dependencies) = package_lock.dependencies {
        flatten_v1_dependencies("", dependencies, &mut packages);
    }

    Ok(packages)
}

/// Finds the package a dependency of the package at the given location
/// resolves to, the way Node does: by looking for it in the `node_modules`
/// folder of each of its ancestors.
fn resolve_dependency<'a>(packages: &'a BTreeMap<String, PackageLockEntry>, location: &str, name: &str) -> Option<(&'a str, &'a PackageLockEntry)> {
    let mut parent
        = location;

    loop {
        let candidate
            = node_modules_location(parent, name);

        if let Some((location, entry)) = packages.get_key_value(&candidate) {
            return Some((location.as_str(), entry));
        }

        if parent.is_empty() {
            return None;
        }

        parent = parent.rfind('/')
            .map_or("", |index| &parent[..index]);
    }
}

/// Where a package of the lockfile comes from.
#[derive(Debug, PartialEq, Eq)]
enum PackageSource {
    /// A package from an npm registry.
    Registry {
        ident: Ident,
        version: zpm_semver::Version,
        resolved: Option<String>,
    },

    /// A folder or a tarball of the project, which Yarn never locks.
    Local,

    /// Anything else (git repositories, arbitrary tarballs, ...); it'll be
    /// resolved again.
    Other {
        name: String,
        source: String,
    },
}

fn package_source(location: &str, entry: &PackageLockEntry) -> PackageSource {
    if entry.link {
        return PackageSource::Local;
    }

    // Entries outside of node_modules folders are the project itself, its
    // workspaces, and the folders its `file:` dependencies link to
    let Some(location_name) = name_from_location(location) else {
        return PackageSource::Local;
    };

    // Aliases are installed under their alias, and record the name of the
    // package they point to
    let name = entry.name.as_deref()
        .unwrap_or(location_name);

    let other = |source: &str| PackageSource::Other {
        name: name.to_string(),
        source: source.to_string(),
    };

    let (Ok(ident), Some(version)) = (Ident::from_file_string(name), entry.version.as_deref()) else {
        return other(entry.resolved.as_deref().unwrap_or("an unknown location"));
    };

    let version
        = zpm_semver::Version::from_file_string(version);

    match (&entry.resolved, version) {
        (Some(resolved), _) if resolved.starts_with("file:")
            => PackageSource::Local,

        (Some(resolved), Ok(version)) if is_npm_tarball_url(resolved, &ident)
            => PackageSource::Registry {ident, version, resolved: Some(resolved.clone())},

        (Some(resolved), _)
            => other(resolved),

        // npm can be configured not to write the urls of registry packages
        // (`omit-lockfile-registry-resolved`)
        (None, Ok(version))
            => PackageSource::Registry {ident, version, resolved: None},

        (None, Err(_))
            => other(entry.version.as_deref().unwrap_or("an unknown location")),
    }
}

/// Builds a lockfile that pins the npm descriptors of an npm lockfile to the
/// versions they were locked to. Other entries (git dependencies, arbitrary
/// tarballs, ...) aren't recorded and will be resolved again by the install.
pub fn from_npm_lockfile(data: &str, lockfile_name: &str, context: &ForeignLockfileContext) -> Result<ForeignLockfileImport, Error> {
    let packages = match parse_package_lock(data) {
        Ok(packages) => packages,
        Err(reason) => return Ok(ForeignLockfileImport::Unreadable(reason)),
    };

    let mut importer
        = LockfileImporter::new(context.config);

    let sources = packages.iter()
        .map(|(location, entry)| (location.as_str(), package_source(location, entry)))
        .collect::<BTreeMap<_, _>>();

    for (location, source) in &sources {
        match source {
            PackageSource::Registry {ident, version, resolved} => {
                if packages[*location].in_bundle {
                    continue;
                }

                if let Some(resolved) = resolved {
                    importer.check_registry(ident, resolved)?;
                }

                importer.prefer(ident.clone(), version.clone());
            },

            PackageSource::Other {name, source} => {
                importer.warn(format!(
                    "{} ({}): Can't import this entry from {}; it'll be resolved again",
                    DataType::Ident.colorize(name),
                    source.as_str().to_print_string(),
                    DataType::Path.colorize(lockfile_name),
                ));
            },

            PackageSource::Local => {},
        }
    }

    let mut locked_versions
        = BTreeMap::<Descriptor, BTreeSet<zpm_semver::Version>>::new();

    // Descriptors that resolve to a folder of the project somewhere in the
    // tree (typically workspaces) must keep resolving to it
    let mut local_descriptors
        = BTreeSet::<Descriptor>::new();

    for (location, entry) in &packages {
        if entry.link || entry.in_bundle {
            continue;
        }

        let dependencies = entry.dependencies.iter()
            .chain(entry.optional_dependencies.iter())
            .chain(entry.dev_dependencies.iter());

        for (name, range) in dependencies {
            let Ok(ident) = Ident::from_file_string(name) else {
                continue;
            };

            // Local dependencies are never locked, and the other ones are
            // resolved again
            let Some(range) = normalize_registry_range(range) else {
                continue;
            };

            let descriptor
                = Descriptor::new(ident, range);

            let Some((target_location, target)) = resolve_dependency(&packages, location, name) else {
                continue;
            };

            // Yarn doesn't install the packages from the bundles
            if target.in_bundle {
                continue;
            }

            match &sources[target_location] {
                PackageSource::Registry {ident: package_ident, version, ..} => {
                    // Overrides can replace a package by another one
                    if registry_package_ident(&descriptor) != Some(package_ident) {
                        importer.warn(format!(
                            "{}: Can't import this entry from {} (locked to {}@{}); it'll be resolved again",
                            descriptor.to_print_string(),
                            DataType::Path.colorize(lockfile_name),
                            package_ident.to_print_string(),
                            version.to_print_string(),
                        ));

                        continue;
                    }

                    locked_versions.entry(descriptor)
                        .or_default()
                        .insert(version.clone());
                },

                PackageSource::Local => {
                    local_descriptors.insert(descriptor);
                },

                PackageSource::Other {..} => {},
            }
        }
    }

    for (descriptor, versions) in locked_versions {
        if local_descriptors.contains(&descriptor) {
            continue;
        }

        for version in versions {
            if !importer.pin(&descriptor, &version) {
                importer.warn(format!(
                    "{}: Can't import this entry from {} (locked to {}, which doesn't satisfy the range); it'll be resolved again",
                    descriptor.to_print_string(),
                    DataType::Path.colorize(lockfile_name),
                    version.to_print_string(),
                ));
            }
        }
    }

    Ok(ForeignLockfileImport::Imported(importer.finish()))
}

#[cfg(test)]
mod tests {
    use zpm_primitives::{Descriptor, Ident, Locator};
    use zpm_utils::{FromFileString, ToFileString};

    use crate::lockfile_import::{test_config, ForeignLockfileContext, ForeignLockfileImport, LockfileImport};

    use super::{package_source, parse_package_lock, resolve_dependency, PackageLockEntry, PackageSource};

    fn import(data: &str) -> LockfileImport {
        let context = ForeignLockfileContext {
            config: &test_config(),
            workspace_paths: Default::default(),
        };

        match super::from_npm_lockfile(data, "package-lock.json", &context).unwrap() {
            ForeignLockfileImport::Imported(import) => import,
            ForeignLockfileImport::Unreadable(reason) => panic!("Unexpected unreadable lockfile: {reason}"),
        }
    }

    fn resolutions(import: &LockfileImport) -> Vec<(String, String)> {
        import.lockfile.resolutions.iter()
            .map(|(descriptor, locator)| (descriptor.to_file_string(), locator.to_file_string()))
            .collect()
    }

    fn pair(descriptor: &str, locator: &str) -> (String, String) {
        (descriptor.to_string(), locator.to_string())
    }

    const LOCKFILE: &str = r#"{
  "name": "my-project",
  "version": "1.0.0",
  "lockfileVersion": 3,
  "requires": true,
  "packages": {
    "": {
      "name": "my-project",
      "version": "1.0.0",
      "workspaces": ["packages/*"],
      "dependencies": {
        "@scoped/no-deps": "^1.0.0",
        "my-no-deps": "npm:no-deps@^1.0.0",
        "one-range-dep": "^1.0.0",
        "left-pad": "github:stevemao/left-pad",
        "local": "file:./local"
      },
      "devDependencies": {
        "one-fixed-dep": "1.0.0"
      }
    },
    "node_modules/@scoped/no-deps": {
      "version": "1.0.0",
      "resolved": "https://registry.npmjs.org/@scoped/no-deps/-/no-deps-1.0.0.tgz",
      "integrity": "sha512-0000"
    },
    "node_modules/a": {
      "resolved": "packages/a",
      "link": true
    },
    "node_modules/b": {
      "resolved": "packages/b",
      "link": true
    },
    "node_modules/left-pad": {
      "version": "1.3.0",
      "resolved": "git+ssh://git@github.com/stevemao/left-pad.git#5fa9b3e5d1e5e1e3fef1ba3c5f6e8c1b3a1e1e1e"
    },
    "node_modules/local": {
      "resolved": "local",
      "link": true
    },
    "node_modules/my-no-deps": {
      "name": "no-deps",
      "version": "1.0.0",
      "resolved": "https://registry.npmjs.org/no-deps/-/no-deps-1.0.0.tgz"
    },
    "node_modules/no-deps": {
      "version": "1.0.0",
      "resolved": "https://registry.npmjs.org/no-deps/-/no-deps-1.0.0.tgz"
    },
    "node_modules/one-fixed-dep": {
      "version": "1.0.0",
      "resolved": "https://registry.npmjs.org/one-fixed-dep/-/one-fixed-dep-1.0.0.tgz",
      "dev": true,
      "dependencies": {
        "no-deps": "1.0.0"
      }
    },
    "node_modules/one-range-dep": {
      "version": "1.0.0",
      "resolved": "https://registry.npmjs.org/one-range-dep/-/one-range-dep-1.0.0.tgz",
      "dependencies": {
        "no-deps": "^1.0.0"
      }
    },
    "local": {
      "version": "1.0.0"
    },
    "packages/a": {
      "version": "1.0.0",
      "dependencies": {
        "b": "^1.0.0",
        "no-deps": "^1.0.0"
      }
    },
    "packages/b": {
      "version": "1.0.0",
      "dependencies": {
        "no-deps": "^2.0.0"
      }
    },
    "packages/b/node_modules/no-deps": {
      "version": "2.0.0",
      "resolved": "https://registry.npmjs.org/no-deps/-/no-deps-2.0.0.tgz"
    }
  }
}"#;

    #[test]
    fn resolves_dependencies_like_node() {
        let packages
            = parse_package_lock(LOCKFILE).unwrap();

        let resolve = |location: &str, name: &str| resolve_dependency(&packages, location, name)
            .map(|(location, _)| location.to_string());

        assert_eq!(resolve("", "no-deps"), Some("node_modules/no-deps".to_string()));
        assert_eq!(resolve("node_modules/one-range-dep", "no-deps"), Some("node_modules/no-deps".to_string()));
        assert_eq!(resolve("packages/a", "no-deps"), Some("node_modules/no-deps".to_string()));
        assert_eq!(resolve("packages/b", "no-deps"), Some("packages/b/node_modules/no-deps".to_string()));
        assert_eq!(resolve("packages/a", "b"), Some("node_modules/b".to_string()));
        assert_eq!(resolve("node_modules/@scoped/no-deps", "no-deps"), Some("node_modules/no-deps".to_string()));
        assert_eq!(resolve("packages/a", "missing"), None);
    }

    #[test]
    fn pins_registry_descriptors() {
        let result
            = import(LOCKFILE);

        assert_eq!(resolutions(&result), vec![
            pair("@scoped/no-deps@npm:^1.0.0", "@scoped/no-deps@npm:1.0.0"),
            pair("no-deps@npm:1.0.0", "no-deps@npm:1.0.0"),
            pair("no-deps@npm:^1.0.0", "no-deps@npm:1.0.0"),
            pair("no-deps@npm:^2.0.0", "no-deps@npm:2.0.0"),
            pair("one-fixed-dep@npm:1.0.0", "one-fixed-dep@npm:1.0.0"),
            pair("one-range-dep@npm:^1.0.0", "one-range-dep@npm:1.0.0"),
        ]);

        assert_eq!(result.pinned_count, 6);

        let no_deps_versions = result.lockfile.preferred_versions[&Ident::new("no-deps")].iter()
            .map(|version| version.to_file_string())
            .collect::<Vec<_>>();

        assert_eq!(no_deps_versions, vec!["1.0.0", "2.0.0"]);

        // The project and the folders it links to aren't packages to import
        assert_eq!(result.lockfile.preferred_versions.keys().map(|ident| ident.as_str()).collect::<Vec<_>>(), vec![
            "@scoped/no-deps",
            "no-deps",
            "one-fixed-dep",
            "one-range-dep",
        ]);

        // The git dependency is reported; the registry host doesn't match the
        // default one, but both serve the public npm registry
        assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
        assert!(result.warnings[0].contains("left-pad"));
    }

    #[test]
    fn doesnt_pin_descriptors_resolving_to_workspaces() {
        let result
            = import(LOCKFILE);

        assert!(!result.lockfile.resolutions.keys().any(|descriptor| descriptor.ident.as_str() == "b"));
    }

    #[test]
    fn picks_the_highest_version_locked_for_a_descriptor() {
        let result = import(r#"{
            "lockfileVersion": 3,
            "packages": {
                "": {"dependencies": {"no-deps": "^1.0.0", "one-range-dep": "1.0.0"}},
                "node_modules/no-deps": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/no-deps/-/no-deps-1.0.0.tgz"},
                "node_modules/one-range-dep": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/one-range-dep/-/one-range-dep-1.0.0.tgz", "dependencies": {"no-deps": "^1.0.0"}},
                "node_modules/one-range-dep/node_modules/no-deps": {"version": "1.1.0", "resolved": "https://registry.npmjs.org/no-deps/-/no-deps-1.1.0.tgz"}
            }
        }"#);

        assert_eq!(result.lockfile.resolutions.get(&Descriptor::from_file_string("no-deps@npm:^1.0.0").unwrap()), Some(&Locator::from_file_string("no-deps@npm:1.1.0").unwrap()));
    }

    #[test]
    fn reports_versions_outside_of_their_range() {
        // As written when an override applies
        let result = import(r#"{
            "lockfileVersion": 3,
            "packages": {
                "": {"dependencies": {"one-range-dep": "1.0.0"}},
                "node_modules/one-range-dep": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/one-range-dep/-/one-range-dep-1.0.0.tgz", "dependencies": {"no-deps": "^1.0.0"}},
                "node_modules/no-deps": {"version": "2.0.0", "resolved": "https://registry.npmjs.org/no-deps/-/no-deps-2.0.0.tgz"}
            }
        }"#);

        assert_eq!(resolutions(&result), vec![
            pair("one-range-dep@npm:1.0.0", "one-range-dep@npm:1.0.0"),
        ]);

        assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
        assert!(result.warnings[0].contains("doesn't satisfy the range"));
    }

    #[test]
    fn reports_overrides_replacing_packages() {
        let result = import(r#"{
            "lockfileVersion": 3,
            "packages": {
                "": {"dependencies": {"no-deps": "^1.0.0"}},
                "node_modules/no-deps": {"name": "left-pad", "version": "1.0.0", "resolved": "https://registry.npmjs.org/left-pad/-/left-pad-1.0.0.tgz"}
            }
        }"#);

        assert!(result.lockfile.resolutions.is_empty());
        assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
    }

    #[test]
    fn pins_tags() {
        let result = import(r#"{
            "lockfileVersion": 3,
            "packages": {
                "": {"dependencies": {"no-deps": "latest", "my-no-deps": "npm:no-deps@next"}},
                "node_modules/no-deps": {"version": "1.1.0", "resolved": "https://registry.npmjs.org/no-deps/-/no-deps-1.1.0.tgz"},
                "node_modules/my-no-deps": {"name": "no-deps", "version": "2.0.0-rc.1", "resolved": "https://registry.npmjs.org/no-deps/-/no-deps-2.0.0-rc.1.tgz"}
            }
        }"#);

        assert_eq!(resolutions(&result), vec![
            pair("no-deps@npm:latest", "no-deps@npm:1.1.0"),
            pair("no-deps@npm:next", "no-deps@npm:2.0.0-rc.1"),
        ]);
    }

    #[test]
    fn reads_lockfiles_without_registry_urls() {
        let result = import(r#"{
            "lockfileVersion": 3,
            "packages": {
                "": {"dependencies": {"no-deps": "^1.0.0"}},
                "node_modules/no-deps": {"version": "1.0.0", "integrity": "sha512-0000"}
            }
        }"#);

        assert_eq!(resolutions(&result), vec![
            pair("no-deps@npm:^1.0.0", "no-deps@npm:1.0.0"),
        ]);
    }

    #[test]
    fn ignores_bundled_packages() {
        let result = import(r#"{
            "lockfileVersion": 3,
            "packages": {
                "": {"dependencies": {"one-range-dep": "^1.0.0"}},
                "node_modules/one-range-dep": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/one-range-dep/-/one-range-dep-1.0.0.tgz", "dependencies": {"no-deps": "^1.0.0"}, "bundleDependencies": ["no-deps"]},
                "node_modules/one-range-dep/node_modules/no-deps": {"version": "1.0.0", "inBundle": true, "dependencies": {"left-pad": "^1.0.0"}}
            }
        }"#);

        assert_eq!(resolutions(&result), vec![
            pair("one-range-dep@npm:^1.0.0", "one-range-dep@npm:1.0.0"),
        ]);

        assert!(!result.lockfile.preferred_versions.contains_key(&Ident::new("no-deps")));
    }

    #[test]
    fn reports_foreign_registries() {
        let result = import(r#"{
            "lockfileVersion": 2,
            "packages": {
                "": {"dependencies": {"no-deps": "^1.0.0", "left-pad": "^1.0.0"}},
                "node_modules/no-deps": {"version": "1.0.0", "resolved": "https://npm.example.com/no-deps/-/no-deps-1.0.0.tgz"},
                "node_modules/left-pad": {"version": "1.0.0", "resolved": "https://npm.example.com/left-pad/-/left-pad-1.0.0.tgz"}
            },
            "dependencies": {}
        }"#);

        assert_eq!(result.pinned_count, 2);
        assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
        assert!(result.warnings[0].contains("npm.example.com"));
    }

    #[test]
    fn imports_version_1_lockfiles() {
        let result = import(r#"{
            "name": "my-project",
            "version": "1.0.0",
            "lockfileVersion": 1,
            "requires": true,
            "dependencies": {
                "my-no-deps": {
                    "version": "npm:no-deps@1.0.0",
                    "resolved": "https://registry.npmjs.org/no-deps/-/no-deps-1.0.0.tgz"
                },
                "left-pad": {
                    "version": "git+https://github.com/stevemao/left-pad.git#5fa9b3e5d1e5e1e3fef1ba3c5f6e8c1b3a1e1e1e",
                    "from": "git+https://github.com/stevemao/left-pad.git"
                },
                "one-range-dep": {
                    "version": "1.0.0",
                    "resolved": "https://registry.npmjs.org/one-range-dep/-/one-range-dep-1.0.0.tgz",
                    "requires": {"no-deps": "^1.0.0"},
                    "dependencies": {
                        "no-deps": {
                            "version": "1.1.0",
                            "resolved": "https://registry.npmjs.org/no-deps/-/no-deps-1.1.0.tgz"
                        }
                    }
                },
                "no-deps": {
                    "version": "2.0.0",
                    "resolved": "https://registry.npmjs.org/no-deps/-/no-deps-2.0.0.tgz"
                }
            }
        }"#);

        // The ranges of the root aren't recorded; the install prefers the
        // versions the lockfile lists for them
        assert_eq!(resolutions(&result), vec![
            pair("no-deps@npm:^1.0.0", "no-deps@npm:1.1.0"),
        ]);

        let no_deps_versions = result.lockfile.preferred_versions[&Ident::new("no-deps")].iter()
            .map(|version| version.to_file_string())
            .collect::<Vec<_>>();

        assert_eq!(no_deps_versions, vec!["1.0.0", "1.1.0", "2.0.0"]);
        assert!(result.lockfile.preferred_versions.contains_key(&Ident::new("one-range-dep")));

        assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
        assert!(result.warnings[0].contains("left-pad"));
    }

    #[test]
    fn rejects_unsupported_lockfiles() {
        assert!(parse_package_lock("{").is_err());
        assert!(parse_package_lock(r#"{"lockfileVersion": 42, "packages": {}}"#).is_err());
        assert!(parse_package_lock(r#"{"name": "foo"}"#).is_err());
        assert!(parse_package_lock(r#"{"lockfileVersion": 3, "packages": {"": {"dependencies": 42}}}"#).is_ok());
    }

    #[test]
    fn classifies_packages() {
        let entry = |json: &str| -> PackageLockEntry {
            zpm_parsers::JsonDocument::hydrate_from_str(json).unwrap()
        };

        assert_eq!(package_source("node_modules/a", &entry(r#"{"resolved": "packages/a", "link": true}"#)), PackageSource::Local);
        assert_eq!(package_source("node_modules/a", &entry(r#"{"version": "1.0.0", "resolved": "file:a-1.0.0.tgz"}"#)), PackageSource::Local);
        assert_eq!(package_source("", &entry(r#"{"name": "my-project", "version": "1.0.0"}"#)), PackageSource::Local);
        assert_eq!(package_source("packages/a", &entry(r#"{"name": "a", "version": "1.0.0"}"#)), PackageSource::Local);

        assert_eq!(package_source("node_modules/@scope/a", &entry(r#"{"version": "1.0.0", "resolved": "https://registry.npmjs.org/@scope/a/-/a-1.0.0.tgz"}"#)), PackageSource::Registry {
            ident: Ident::new("@scope/a"),
            version: zpm_semver::Version::from_file_string("1.0.0").unwrap(),
            resolved: Some("https://registry.npmjs.org/@scope/a/-/a-1.0.0.tgz".to_string()),
        });

        assert!(matches!(package_source("node_modules/a", &entry(r#"{"version": "1.0.0", "resolved": "https://example.com/a.tgz"}"#)), PackageSource::Other {..}));
        assert!(matches!(package_source("node_modules/a", &entry(r#"{"version": "1.0.0", "resolved": "git+ssh://git@github.com/user/a.git#0000"}"#)), PackageSource::Other {..}));
    }
}
