//! Import of pnpm lockfiles (`pnpm-lock.yaml`, lockfile versions 6 and 9).
//!
//! The importers (the root and the workspaces) list their dependencies with
//! both the range they request and the version it was locked to, which we
//! pin. The other packages are only listed by version (`foo@1.0.0`), without
//! the ranges they were requested with: we record those versions as
//! preferred ones, and the install resolves each other descriptor to the
//! highest of them that satisfies its range, just like pnpm resolved them
//! when the lockfile was generated.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_with::{serde_as, DefaultOnError};
use zpm_primitives::{Descriptor, Ident};
use zpm_utils::{DataType, FromFileString, ToHumanString};

use crate::{
    error::Error,
    foreign::ForeignLockfileImport,
    importer::{normalize_registry_range, registry_package_ident, ImportContext, LockfileImporter},
};

#[derive(Debug, Deserialize)]
struct PnpmImporterDependency {
    specifier: String,
    version: String,
}

#[serde_as]
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PnpmImporter {
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    dependencies: BTreeMap<String, PnpmImporterDependency>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    optional_dependencies: BTreeMap<String, PnpmImporterDependency>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    dev_dependencies: BTreeMap<String, PnpmImporterDependency>,
}

#[serde_as]
#[derive(Debug, Default, Deserialize)]
struct PnpmResolution {
    /// Set for git repositories (`git`), local folders (`directory`), and
    /// runtimes (`variations`); registry packages and tarballs don't have
    /// one.
    #[serde(default, rename = "type")]
    #[serde_as(deserialize_as = "DefaultOnError")]
    kind: Option<String>,

    /// Only set for registry packages when their tarball isn't at the usual
    /// location.
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    tarball: Option<String>,
}

#[serde_as]
#[derive(Debug, Default, Deserialize)]
struct PnpmPackage {
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    resolution: PnpmResolution,
}

#[derive(Debug, Deserialize)]
struct PnpmCatalogEntry {
    specifier: String,
}

#[serde_as]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PnpmLockfile {
    /// The projects of the workspace, keyed by their path.
    #[serde(default)]
    importers: Option<BTreeMap<String, PnpmImporter>>,

    // Version 6 lockfiles of projects without workspaces list the
    // dependencies of the root at the top level
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    dependencies: BTreeMap<String, PnpmImporterDependency>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    optional_dependencies: BTreeMap<String, PnpmImporterDependency>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    dev_dependencies: BTreeMap<String, PnpmImporterDependency>,

    /// The packages, keyed by `name@version` (`/name@version` in version 6,
    /// along with the peer dependencies they were resolved with).
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    packages: BTreeMap<String, PnpmPackage>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    catalogs: BTreeMap<String, BTreeMap<String, PnpmCatalogEntry>>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    overrides: BTreeMap<String, serde_yaml::Value>,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    patched_dependencies: BTreeMap<String, serde_yaml::Value>,
}

/// Since pnpm 11 the lockfile can start with a separate YAML document that
/// locks pnpm's own dependencies; we only care about the second one.
fn extract_main_document(data: &str) -> &str {
    let Some(rest) = data.strip_prefix("---\n").or_else(|| data.strip_prefix("---\r\n")) else {
        return data;
    };

    for separator in ["\n---\n", "\n---\r\n"] {
        if let Some(index) = rest.find(separator) {
            return &rest[index + separator.len()..];
        }
    }

    ""
}

/// The major version of the lockfile format; written as a string (`'9.0'`)
/// since version 6, and as a number before.
fn lockfile_major_version(value: &serde_yaml::Value) -> Option<u64> {
    let version = match value {
        serde_yaml::Value::String(version) => version.clone(),
        serde_yaml::Value::Number(version) => version.to_string(),
        _ => return None,
    };

    version.split(['.', '-']).next()?.parse().ok()
}

fn parse_pnpm_lockfile(data: &str) -> Result<PnpmLockfile, Error> {
    let document: serde_yaml::Value
        = serde_yaml::from_str(extract_main_document(data))
            .map_err(|error| Error::SyntaxError(error.to_string()))?;

    let version = document.get("lockfileVersion")
        .ok_or(Error::MissingLockfileVersion)?;

    match lockfile_major_version(version) {
        Some(6 | 9) => {},
        _ => return Err(Error::UnsupportedLockfileVersion(serde_yaml::to_string(version).unwrap_or_default().trim().to_string())),
    }

    serde_yaml::from_value(document)
        .map_err(|error| Error::SyntaxError(error.to_string()))
}

/// Removes the suffix of a package path (the peer dependencies the package
/// was resolved with, and the hash of its patch): `foo@1.0.0(bar@1.0.0)`
/// becomes `foo@1.0.0`. Mirrors `removeSuffix` from pnpm.
fn remove_suffix(dep_path: &str) -> &str {
    if !dep_path.ends_with(')') {
        return dep_path;
    }

    let bytes
        = dep_path.as_bytes();

    let mut open
        = 1;

    for index in (0..bytes.len() - 1).rev() {
        match bytes[index] {
            b'(' => open -= 1,
            b')' => open += 1,
            _ if open == 0 => return &dep_path[..index + 1],
            _ => {},
        }
    }

    dep_path
}

/// Splits a package path (`foo@1.0.0`, `@scope/foo@1.0.0(peer@1.0.0)`, or
/// `/foo@1.0.0` in version 6 lockfiles) into the name of the package and its
/// version.
fn parse_dep_path(dep_path: &str) -> Option<(&str, &str)> {
    let dep_path
        = remove_suffix(dep_path.strip_prefix('/').unwrap_or(dep_path));

    let separator
        = dep_path.get(1..)?.find('@')? + 1;

    Some((&dep_path[..separator], &dep_path[separator + 1..]))
}

/// The package a dependency of an importer was locked to. The version is
/// either the version of the package of the same name, or the path of
/// another package for aliases (`bar@1.0.0`, `/bar@1.0.0` in version 6),
/// along with the suffix of its peer dependencies. Mirrors `refToRelative`
/// from pnpm.
fn parse_importer_version<'a>(name: &'a str, version: &'a str) -> (&'a str, &'a str) {
    if version.starts_with('/') || version.starts_with('@') {
        if let Some(parsed) = parse_dep_path(version) {
            return parsed;
        }
    }

    let reference
        = remove_suffix(version);

    if let Some(at_index) = reference.find('@') {
        let is_dep_path = reference.find(':').is_none_or(|colon_index| at_index < colon_index);

        if is_dep_path {
            if let Some(parsed) = parse_dep_path(reference) {
                return parsed;
            }
        }
    }

    (name, reference)
}

/// Pins the direct npm dependencies of a pnpm lockfile to the versions they
/// were locked to, and prefers the versions it lists for the other ones.
/// Other entries (git dependencies, arbitrary tarballs, ...) aren't recorded
/// and will be resolved again by the install.
pub(crate) fn import_pnpm_lockfile<E>(data: &str, lockfile_name: &str, context: &ImportContext<'_, E>) -> Result<ForeignLockfileImport, E> {
    let mut lockfile = match parse_pnpm_lockfile(data) {
        Ok(lockfile) => lockfile,
        Err(error) => return Ok(ForeignLockfileImport::Unreadable(error)),
    };

    let mut importer
        = LockfileImporter::new(context.registry_for);

    let importers = lockfile.importers.take().unwrap_or_else(|| BTreeMap::from([(".".to_string(), PnpmImporter {
        dependencies: std::mem::take(&mut lockfile.dependencies),
        optional_dependencies: std::mem::take(&mut lockfile.optional_dependencies),
        dev_dependencies: std::mem::take(&mut lockfile.dev_dependencies),
    })]));

    for (dep_path, package) in &lockfile.packages {
        let parsed = parse_dep_path(dep_path)
            .and_then(|(name, version)| Some((Ident::from_file_string(name).ok()?, version)));

        let registry_package = parsed.as_ref()
            .filter(|_| package.resolution.kind.is_none())
            .and_then(|(ident, version)| Some((ident, zpm_semver::Version::from_file_string(version).ok()?)));

        if let Some((ident, version)) = registry_package {
            if let Some(tarball) = &package.resolution.tarball {
                importer.check_registry(ident, tarball)?;
            }

            importer.prefer(ident.clone(), version);
            continue;
        }

        // Local folders and tarballs are never locked
        let is_local = package.resolution.kind.as_deref() == Some("directory")
            || parsed.as_ref().is_some_and(|(_, version)| version.starts_with("file:"));

        if !is_local {
            importer.warn(format!(
                "{}: Can't import this entry from {}; it'll be resolved again",
                DataType::Ident.colorize(remove_suffix(dep_path.strip_prefix('/').unwrap_or(dep_path))),
                DataType::Path.colorize(lockfile_name),
            ));
        }
    }

    for (rel_path, project) in &importers {
        context.check_workspace(&mut importer, lockfile_name, rel_path);

        let dependencies = project.dependencies.iter()
            .chain(project.optional_dependencies.iter())
            .chain(project.dev_dependencies.iter());

        for (name, dependency) in dependencies {
            let Ok(ident) = Ident::from_file_string(name) else {
                continue;
            };

            // Workspaces and folders (`link:`), local packages (`file:`)
            if dependency.version.starts_with("link:") || dependency.version.starts_with("file:") {
                continue;
            }

            // Catalogs are migrated to Yarn's `catalogs` setting, which
            // replaces the `catalog:` ranges by the ranges they reference
            let specifier = match dependency.specifier.strip_prefix("catalog:") {
                Some(catalog) => {
                    let catalog = match catalog {
                        "" => "default",
                        catalog => catalog,
                    };

                    let entry = lockfile.catalogs.get(catalog)
                        .and_then(|catalog| catalog.get(name));

                    let Some(entry) = entry else {
                        continue;
                    };

                    entry.specifier.as_str()
                },

                None => dependency.specifier.as_str(),
            };

            // Other dependencies than the registry ones are resolved again
            let Some(range) = normalize_registry_range(specifier) else {
                continue;
            };

            let descriptor
                = Descriptor::new(ident, range);

            let (package_name, version)
                = parse_importer_version(name, &dependency.version);

            let Ok(version) = zpm_semver::Version::from_file_string(version) else {
                continue;
            };

            if registry_package_ident(&descriptor).map(|ident| ident.as_str()) != Some(package_name) {
                importer.warn(format!(
                    "{}: Can't import this entry from {} (locked to {}@{}); it'll be resolved again",
                    descriptor.to_print_string(),
                    DataType::Path.colorize(lockfile_name),
                    DataType::Ident.colorize(package_name),
                    version.to_print_string(),
                ));

                continue;
            }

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

    if !lockfile.overrides.is_empty() {
        importer.warn(format!(
            "{} was generated with overrides, which Yarn doesn't read from the pnpm settings; move them to the resolutions field of package.json",
            DataType::Path.colorize(lockfile_name),
        ));
    }

    if !lockfile.patched_dependencies.is_empty() {
        importer.warn(format!(
            "{} lists patched dependencies, which Yarn doesn't read from the pnpm settings; use the patch: protocol to apply them",
            DataType::Path.colorize(lockfile_name),
        ));
    }

    Ok(ForeignLockfileImport::Imported(importer.finish()))
}

#[cfg(test)]
mod tests {
    use zpm_primitives::{Descriptor, Locator};
    use zpm_utils::{FromFileString, ToFileString};

    use crate::{foreign::ForeignLockfileImport, importer::{test_registry_for, ImportContext, LockfileImport}};

    use super::{extract_main_document, parse_dep_path, parse_importer_version, parse_pnpm_lockfile, remove_suffix, Error};

    fn import_with_workspaces(data: &str, workspace_paths: &[&str]) -> LockfileImport {
        let context
            = ImportContext::new(workspace_paths, &test_registry_for);

        match super::import_pnpm_lockfile(data, "pnpm-lock.yaml", &context).unwrap() {
            ForeignLockfileImport::Imported(import) => import,
            ForeignLockfileImport::Unreadable(error) => panic!("Unexpected unreadable lockfile: {error}"),
        }
    }

    fn import(data: &str) -> LockfileImport {
        import_with_workspaces(data, &[""])
    }

    fn resolutions(import: &LockfileImport) -> Vec<(String, String)> {
        import.pins.iter()
            .map(|(descriptor, locator)| (descriptor.to_file_string(), locator.to_file_string()))
            .collect()
    }

    fn preferred_versions(import: &LockfileImport) -> Vec<String> {
        import.preferred_versions.iter()
            .flat_map(|(ident, versions)| versions.iter().map(move |version| format!("{}@{}", ident.to_file_string(), version.to_file_string())))
            .collect()
    }

    fn pair(descriptor: &str, locator: &str) -> (String, String) {
        (descriptor.to_string(), locator.to_string())
    }

    // As generated by pnpm 10
    const LOCKFILE: &str = r#"lockfileVersion: '9.0'

settings:
  autoInstallPeers: true
  excludeLinksFromLockfile: false

catalogs:
  default:
    one-fixed-dep:
      specifier: 1.0.0
      version: 1.0.0

importers:

  .:
    dependencies:
      '@scoped/no-deps':
        specifier: ^1.0.0
        version: 1.0.0
      my-no-deps:
        specifier: npm:no-deps@^1.0.0
        version: no-deps@1.0.0
      one-range-dep:
        specifier: ^1.0.0
        version: 1.0.0
      left-pad:
        specifier: github:stevemao/left-pad
        version: https://codeload.github.com/stevemao/left-pad/tar.gz/5fa9b3e5d1e5e1e3fef1ba3c5f6e8c1b3a1e1e1e
      local:
        specifier: file:./local
        version: file:local
    devDependencies:
      one-fixed-dep:
        specifier: 'catalog:'
        version: 1.0.0

  packages/a:
    dependencies:
      b:
        specifier: workspace:*
        version: link:../b
      no-deps:
        specifier: ^1.0.0
        version: 1.0.0
      peer-deps:
        specifier: 1.0.0
        version: 1.0.0(no-deps@1.0.0)

  packages/b:
    dependencies:
      no-deps:
        specifier: ^2.0.0
        version: 2.0.0

packages:

  '@scoped/no-deps@1.0.0':
    resolution: {integrity: sha1-/wMup4dV55wgKYKT6vBSRs0mWJI=}

  left-pad@https://codeload.github.com/stevemao/left-pad/tar.gz/5fa9b3e5d1e5e1e3fef1ba3c5f6e8c1b3a1e1e1e:
    resolution: {tarball: https://codeload.github.com/stevemao/left-pad/tar.gz/5fa9b3e5d1e5e1e3fef1ba3c5f6e8c1b3a1e1e1e}
    version: 1.3.0

  local@file:local:
    resolution: {directory: local, type: directory}

  no-deps@1.0.0:
    resolution: {integrity: sha1-wF1j2cqzL1vayXreWYfapd7AwuA=}

  no-deps@2.0.0:
    resolution: {integrity: sha1-i5CZOxezH+pVNbTpayfOIptL/VM=}

  one-fixed-dep@1.0.0:
    resolution: {integrity: sha1-xMoGLL8hDmmTmL+aVC+YQwzvwZM=}

  one-range-dep@1.0.0:
    resolution: {integrity: sha1-ZrO3Uv2Oeg7SzRUphQppBlmB+SQ=}

  peer-deps@1.0.0:
    resolution: {integrity: sha1-YR0HysEA3hDLlM1fdlQvggr9+r8=}
    peerDependencies:
      no-deps: '*'

snapshots:

  '@scoped/no-deps@1.0.0': {}

  left-pad@https://codeload.github.com/stevemao/left-pad/tar.gz/5fa9b3e5d1e5e1e3fef1ba3c5f6e8c1b3a1e1e1e: {}

  local@file:local: {}

  no-deps@1.0.0: {}

  no-deps@2.0.0: {}

  one-fixed-dep@1.0.0:
    dependencies:
      no-deps: 1.0.0

  one-range-dep@1.0.0:
    dependencies:
      no-deps: 1.0.0

  peer-deps@1.0.0(no-deps@1.0.0):
    dependencies:
      no-deps: 1.0.0
"#;

    #[test]
    fn parses_dep_paths() {
        assert_eq!(parse_dep_path("foo@1.0.0"), Some(("foo", "1.0.0")));
        assert_eq!(parse_dep_path("@scope/foo@1.0.0"), Some(("@scope/foo", "1.0.0")));
        assert_eq!(parse_dep_path("/@scope/foo@1.0.0(bar@2.0.0)"), Some(("@scope/foo", "1.0.0")));
        assert_eq!(parse_dep_path("foo@1.0.0(bar@2.0.0(baz@3.0.0))(qux@1.0.0)"), Some(("foo", "1.0.0")));
        assert_eq!(parse_dep_path("foo@1.0.0(patch_hash=abcdef)(bar@2.0.0)"), Some(("foo", "1.0.0")));
        assert_eq!(parse_dep_path("foo@file:../foo"), Some(("foo", "file:../foo")));
        assert_eq!(parse_dep_path("foo"), None);

        assert_eq!(remove_suffix("foo@https://example.com/foo(1).tgz"), "foo@https://example.com/foo(1).tgz");
    }

    #[test]
    fn parses_importer_versions() {
        assert_eq!(parse_importer_version("foo", "1.0.0"), ("foo", "1.0.0"));
        assert_eq!(parse_importer_version("foo", "1.0.0(bar@2.0.0)"), ("foo", "1.0.0"));
        assert_eq!(parse_importer_version("foo", "bar@1.0.0"), ("bar", "1.0.0"));
        assert_eq!(parse_importer_version("foo", "@scope/bar@1.0.0(baz@1.0.0)"), ("@scope/bar", "1.0.0"));
        assert_eq!(parse_importer_version("foo", "/bar@1.0.0"), ("bar", "1.0.0"));
        assert_eq!(parse_importer_version("foo", "git+ssh://git@github.com/user/foo.git#0000"), ("foo", "git+ssh://git@github.com/user/foo.git#0000"));
    }

    #[test]
    fn extracts_the_main_document() {
        assert_eq!(extract_main_document("lockfileVersion: '9.0'\n"), "lockfileVersion: '9.0'\n");
        assert_eq!(extract_main_document("---\nlockfileVersion: '9.0'\nimporters:\n  .:\n    configDependencies: {}\n---\nlockfileVersion: '9.0'\n"), "lockfileVersion: '9.0'\n");
    }

    #[test]
    fn pins_the_dependencies_of_the_importers() {
        let result
            = import_with_workspaces(LOCKFILE, &["", "packages/a", "packages/b"]);

        assert_eq!(resolutions(&result), vec![
            pair("@scoped/no-deps@npm:^1.0.0", "@scoped/no-deps@npm:1.0.0"),
            pair("no-deps@npm:^1.0.0", "no-deps@npm:1.0.0"),
            pair("no-deps@npm:^2.0.0", "no-deps@npm:2.0.0"),
            pair("one-fixed-dep@npm:1.0.0", "one-fixed-dep@npm:1.0.0"),
            pair("one-range-dep@npm:^1.0.0", "one-range-dep@npm:1.0.0"),
            pair("peer-deps@npm:1.0.0", "peer-deps@npm:1.0.0"),
        ]);

        assert_eq!(result.pins.len(), 6);

        assert_eq!(preferred_versions(&result), vec![
            "@scoped/no-deps@1.0.0",
            "no-deps@1.0.0",
            "no-deps@2.0.0",
            "one-fixed-dep@1.0.0",
            "one-range-dep@1.0.0",
            "peer-deps@1.0.0",
        ]);

        // Only the git dependency is reported, not the local one
        assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
        assert!(result.warnings[0].contains("left-pad"));
    }

    #[test]
    fn reports_unknown_workspaces() {
        let result
            = import_with_workspaces(LOCKFILE, &["", "packages/a"]);

        assert!(result.warnings.iter().any(|warning| warning.contains("packages/b")), "{:?}", result.warnings);
    }

    #[test]
    fn imports_version_6_lockfiles() {
        let result = import(r#"lockfileVersion: '6.0'

settings:
  autoInstallPeers: true
  excludeLinksFromLockfile: false

dependencies:
  my-no-deps:
    specifier: npm:no-deps@^1.0.0
    version: /no-deps@1.0.0
  one-range-dep:
    specifier: ^1.0.0
    version: 1.0.0
  peer-deps:
    specifier: 1.0.0
    version: 1.0.0(no-deps@1.0.0)

packages:

  /no-deps@1.0.0:
    resolution: {integrity: sha1-wF1j2cqzL1vayXreWYfapd7AwuA=}
    dev: false

  /one-range-dep@1.0.0:
    resolution: {integrity: sha1-ZrO3Uv2Oeg7SzRUphQppBlmB+SQ=}
    dependencies:
      no-deps: 1.0.0
    dev: false

  /peer-deps@1.0.0(no-deps@1.0.0):
    resolution: {integrity: sha1-YR0HysEA3hDLlM1fdlQvggr9+r8=}
    peerDependencies:
      no-deps: '*'
    dependencies:
      no-deps: 1.0.0
    dev: false

  github.com/stevemao/left-pad/5fa9b3e5d1e5e1e3fef1ba3c5f6e8c1b3a1e1e1e:
    resolution: {tarball: https://codeload.github.com/stevemao/left-pad/tar.gz/5fa9b3e5d1e5e1e3fef1ba3c5f6e8c1b3a1e1e1e}
    name: left-pad
    version: 1.3.0
    dev: false
"#);

        assert_eq!(resolutions(&result), vec![
            pair("no-deps@npm:^1.0.0", "no-deps@npm:1.0.0"),
            pair("one-range-dep@npm:^1.0.0", "one-range-dep@npm:1.0.0"),
            pair("peer-deps@npm:1.0.0", "peer-deps@npm:1.0.0"),
        ]);

        assert_eq!(preferred_versions(&result), vec![
            "no-deps@1.0.0",
            "one-range-dep@1.0.0",
            "peer-deps@1.0.0",
        ]);

        assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
        assert!(result.warnings[0].contains("left-pad"));
    }

    #[test]
    fn records_registry_packages_with_unusual_tarball_urls() {
        let result = import(r#"lockfileVersion: '9.0'

importers:
  .:
    dependencies:
      unconventional-tarball:
        specifier: '*'
        version: 1.0.0

packages:
  unconventional-tarball@1.0.0:
    resolution: {integrity: sha1-Ktc2y/z7NTTxNB6xcpGjnfFaKso=, tarball: https://npm.example.com/unconventional-tarball/tralala/unconventional-tarball-1.0.0.tgz}
"#);

        assert_eq!(result.pins.get(&Descriptor::from_file_string("unconventional-tarball@npm:*").unwrap()), Some(&Locator::from_file_string("unconventional-tarball@npm:1.0.0").unwrap()));
        assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
        assert!(result.warnings[0].contains("npm.example.com"));
    }

    #[test]
    fn reports_versions_outside_of_their_range() {
        let result = import(r#"lockfileVersion: '9.0'

overrides:
  no-deps: 2.0.0

importers:
  .:
    dependencies:
      no-deps:
        specifier: ^1.0.0
        version: 2.0.0

packages:
  no-deps@2.0.0:
    resolution: {integrity: sha1-i5CZOxezH+pVNbTpayfOIptL/VM=}
"#);

        assert!(result.pins.is_empty());
        assert_eq!(result.warnings.len(), 2, "{:?}", result.warnings);
        assert!(result.warnings[0].contains("doesn't satisfy the range"));
        assert!(result.warnings[1].contains("overrides"));
    }

    #[test]
    fn rejects_unsupported_lockfiles() {
        assert_eq!(parse_pnpm_lockfile("lockfileVersion: 5.4\n").unwrap_err().to_string(), "lockfile version 5.4 isn't supported");
        assert_eq!(parse_pnpm_lockfile("lockfileVersion: '5.4-inlineSpecifiers'\n").unwrap_err().to_string(), "lockfile version 5.4-inlineSpecifiers isn't supported");
        assert_eq!(parse_pnpm_lockfile("importers: {}\n").unwrap_err().to_string(), "the lockfile version is missing");
        assert!(matches!(parse_pnpm_lockfile("lockfileVersion: '9.0'\nimporters: [\n"), Err(Error::SyntaxError(_))));
        assert!(parse_pnpm_lockfile("lockfileVersion: '9.0'\n").is_ok());
        assert!(parse_pnpm_lockfile("lockfileVersion: '6.1'\n").is_ok());
    }
}
