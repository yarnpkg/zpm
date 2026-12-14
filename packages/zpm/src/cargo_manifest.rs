//! Reads the `Cargo.toml` files of a Cargo workspace, as Cargo would: the
//! members of the workspace, and for each of them its dependencies once
//! what it inherits from the workspace is applied.
//!
//! Only what resolving the crates depends on is read. The rest of the
//! manifests (targets, profiles, metadata, ...) is left to Cargo.

use std::collections::{BTreeMap, BTreeSet};

use globset::GlobBuilder;
use serde::Deserialize;
use zpm_primitives::{CargoRequirement, CargoVersion};
use zpm_utils::{FromFileString, Path, ToFileString};

use crate::error::Error;

pub const CARGO_MANIFEST_NAME: &str = "Cargo.toml";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CargoDependencyKind {
    Normal,
    Build,
    Dev,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CargoGitReference {
    DefaultBranch,
    Branch(String),
    Tag(String),
    Rev(String),
}

/// Where a dependency comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CargoDependencySource {
    /// A registry: crates.io, unless named otherwise (Cargo's `registry`
    /// key, which names a registry of its configuration).
    Registry {
        requirement: CargoRequirement,
        registry: Option<String>,
    },

    /// A crate of the filesystem, relative to the project root. Its
    /// requirement, if any, only matters once published.
    Path {
        path: Path,
        requirement: Option<CargoRequirement>,
    },

    Git {
        url: String,
        reference: CargoGitReference,
        requirement: Option<CargoRequirement>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoDependency {
    /// The name the crate refers to the dependency by.
    pub name: String,

    /// The name of the crate the dependency is on, when it's renamed.
    pub package: Option<String>,

    pub source: CargoDependencySource,
    pub kind: CargoDependencyKind,

    /// The `cfg(...)` expression or target triple of the
    /// `[target.<target>.dependencies]` table the dependency is in.
    pub target: Option<String>,

    pub optional: bool,
    pub default_features: bool,
    pub features: Vec<String>,
}

impl CargoDependency {
    pub fn crate_name(&self) -> &str {
        self.package.as_deref().unwrap_or(&self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoPackage {
    pub name: String,

    /// Cargo defaults it to `0.0.0` (for the crates that aren't published).
    pub version: CargoVersion,

    pub rust_version: Option<String>,
    pub links: Option<String>,
}

/// A manifest, with what it inherits from its workspace applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoManifest {
    pub package: Option<CargoPackage>,
    pub dependencies: Vec<CargoDependency>,
    pub features: BTreeMap<String, Vec<String>>,
}

/// A crate of the workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoMember {
    /// The folder of the crate, relative to the project root.
    pub rel_path: Path,

    pub package: CargoPackage,
    pub manifest: CargoManifest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoWorkspace {
    /// The folder of the root manifest, relative to the project root.
    pub rel_path: Path,

    /// Sorted by path.
    pub members: Vec<CargoMember>,

    /// The `[patch.<source>]` tables of the root manifest, by source.
    pub patches: BTreeMap<String, Vec<CargoDependency>>,

    /// Whether the root manifest has a `[replace]` table, which Cargo
    /// deprecated in favor of `[patch]` and which Yarn doesn't support.
    pub has_replace: bool,
}

// ---------------------------------------------------------------------------
// The manifest as written
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum MaybeInherited<T> {
    Inherited {
        workspace: bool,
    },

    Value(T),
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawPackage {
    name: String,
    version: Option<MaybeInherited<String>>,
    rust_version: Option<MaybeInherited<String>>,
    links: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawDetailedDependency {
    version: Option<String>,
    path: Option<String>,
    git: Option<String>,
    branch: Option<String>,
    tag: Option<String>,
    rev: Option<String>,
    registry: Option<String>,
    package: Option<String>,
    #[serde(default)]
    features: Vec<String>,
    optional: Option<bool>,
    #[serde(alias = "default_features")]
    default_features: Option<bool>,
    workspace: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum RawDependency {
    Simple(String),
    Detailed(RawDetailedDependency),
}

impl RawDependency {
    fn into_detailed(self) -> RawDetailedDependency {
        match self {
            RawDependency::Simple(version) => RawDetailedDependency {version: Some(version), ..Default::default()},
            RawDependency::Detailed(detailed) => detailed,
        }
    }
}

type RawDependencies = BTreeMap<String, RawDependency>;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawDependencyTables {
    dependencies: Option<RawDependencies>,
    #[serde(alias = "dev_dependencies")]
    dev_dependencies: Option<RawDependencies>,
    #[serde(alias = "build_dependencies")]
    build_dependencies: Option<RawDependencies>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawWorkspacePackage {
    version: Option<String>,
    rust_version: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawWorkspace {
    #[serde(default)]
    members: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    package: Option<RawWorkspacePackage>,
    #[serde(default)]
    dependencies: RawDependencies,
}

#[derive(Debug, Default, Deserialize)]
struct RawManifest {
    package: Option<RawPackage>,
    workspace: Option<RawWorkspace>,
    #[serde(flatten)]
    tables: RawDependencyTables,
    #[serde(default)]
    target: BTreeMap<String, RawDependencyTables>,
    #[serde(default)]
    features: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    patch: BTreeMap<String, RawDependencies>,
    replace: Option<serde::de::IgnoredAny>,
}

fn invalid(path: &Path, message: impl std::fmt::Display) -> Error {
    Error::InvalidCargoManifest(path.clone(), message.to_string())
}

fn parse_raw_manifest(manifest_path: &Path, text: &str) -> Result<RawManifest, Error> {
    toml_edit::de::from_str(text)
        .map_err(|err| invalid(manifest_path, err.message()))
}

// ---------------------------------------------------------------------------
// Inheritance
// ---------------------------------------------------------------------------

/// What members inherit from the root manifest of their workspace.
struct WorkspaceInheritance<'a> {
    /// The folder of the root manifest, relative to the project root.
    rel_path: &'a Path,

    package: Option<&'a RawWorkspacePackage>,
    dependencies: &'a RawDependencies,
}

impl WorkspaceInheritance<'_> {
    fn field<'b>(&'b self, manifest_path: &Path, name: &str, value: impl Fn(&'b RawWorkspacePackage) -> Option<&'b String>) -> Result<&'b String, Error> {
        self.package.and_then(value)
            .ok_or_else(|| invalid(manifest_path, format!("`{}` is inherited from the workspace, which doesn't set `workspace.package.{}`", name, name)))
    }
}

fn resolve_inherited(manifest_path: &Path, name: &str, value: Option<MaybeInherited<String>>, workspace: Option<&WorkspaceInheritance<'_>>, from_workspace: impl Fn(&RawWorkspacePackage) -> Option<&String>) -> Result<Option<String>, Error> {
    match value {
        None => Ok(None),
        Some(MaybeInherited::Value(value)) => Ok(Some(value)),
        Some(MaybeInherited::Inherited {workspace: false}) => Err(invalid(manifest_path, format!("`{}.workspace` can only be `true`", name))),

        Some(MaybeInherited::Inherited {workspace: true}) => {
            let workspace
                = workspace.ok_or_else(|| invalid(manifest_path, format!("`{}` is inherited from a workspace, but the crate isn't part of one", name)))?;

            Ok(Some(workspace.field(manifest_path, name, from_workspace)?.clone()))
        },
    }
}

/// A dependency declared with `workspace = true` gets the declaration of
/// the workspace, along with the features and the `optional` flag of its
/// own. Like Cargo, its `default-features` only counts when the workspace
/// disables them; it can't disable those the workspace enables.
fn inherit_dependency(manifest_path: &Path, name: &str, dependency: RawDetailedDependency, workspace: Option<&WorkspaceInheritance<'_>>) -> Result<(RawDetailedDependency, Path), Error> {
    let workspace
        = workspace.ok_or_else(|| invalid(manifest_path, format!("`{}` is inherited from a workspace, but the crate isn't part of one", name)))?;

    let inherited
        = workspace.dependencies.get(name)
            .ok_or_else(|| invalid(manifest_path, format!("`{}` is inherited from the workspace, which doesn't declare it in `workspace.dependencies`", name)))?
            .clone()
            .into_detailed();

    let default_features = match inherited.default_features {
        Some(false) => Some(dependency.default_features.unwrap_or(false)),
        _ => None,
    };

    let mut features
        = inherited.features.clone();

    features.extend(dependency.features);

    let merged = RawDetailedDependency {
        features,
        optional: dependency.optional,
        default_features,
        workspace: None,
        ..inherited
    };

    // Its paths are relative to the root manifest
    Ok((merged, workspace.rel_path.clone()))
}

fn convert_dependency(manifest_path: &Path, base_path: &Path, name: &str, dependency: RawDetailedDependency, kind: CargoDependencyKind, target: Option<&str>) -> Result<CargoDependency, Error> {
    let parse_requirement = |requirement: &Option<String>| requirement.as_deref()
        .map(CargoRequirement::from_file_string)
        .transpose()
        .map_err(|err| invalid(manifest_path, format!("`{}`: {}", name, err)));

    let requirement
        = parse_requirement(&dependency.version)?;

    let source = match (&dependency.path, &dependency.git) {
        (Some(_), Some(_)) => {
            return Err(invalid(manifest_path, format!("`{}` can't have both a `path` and a `git` source", name)));
        },

        (Some(path), None) => CargoDependencySource::Path {
            path: base_path.with_join_str(path),
            requirement,
        },

        (None, Some(url)) => {
            let reference = match (&dependency.branch, &dependency.tag, &dependency.rev) {
                (None, None, None) => CargoGitReference::DefaultBranch,
                (Some(branch), None, None) => CargoGitReference::Branch(branch.clone()),
                (None, Some(tag), None) => CargoGitReference::Tag(tag.clone()),
                (None, None, Some(rev)) => CargoGitReference::Rev(rev.clone()),
                _ => return Err(invalid(manifest_path, format!("`{}` can only have one of `branch`, `tag` and `rev`", name))),
            };

            CargoDependencySource::Git {
                url: url.clone(),
                reference,
                requirement,
            }
        },

        (None, None) => CargoDependencySource::Registry {
            requirement: requirement.unwrap_or_default(),
            registry: dependency.registry.clone(),
        },
    };

    Ok(CargoDependency {
        name: name.to_string(),
        package: dependency.package,
        source,
        kind,
        target: target.map(|target| target.to_string()),
        optional: dependency.optional.unwrap_or(false),
        default_features: dependency.default_features.unwrap_or(true),
        features: dependency.features,
    })
}

fn convert_dependency_table(manifest_path: &Path, base_path: &Path, table: Option<RawDependencies>, kind: CargoDependencyKind, target: Option<&str>, workspace: Option<&WorkspaceInheritance<'_>>, dependencies: &mut Vec<CargoDependency>) -> Result<(), Error> {
    for (name, dependency) in table.unwrap_or_default() {
        let dependency
            = dependency.into_detailed();

        let (dependency, base_path) = match dependency.workspace {
            Some(true) => inherit_dependency(manifest_path, &name, dependency, workspace)?,
            Some(false) => return Err(invalid(manifest_path, format!("`{}.workspace` can only be `true`", name))),
            None => (dependency, base_path.clone()),
        };

        dependencies.push(convert_dependency(manifest_path, &base_path, &name, dependency, kind, target)?);
    }

    Ok(())
}

fn convert_dependency_tables(manifest_path: &Path, base_path: &Path, tables: RawDependencyTables, target: Option<&str>, workspace: Option<&WorkspaceInheritance<'_>>, dependencies: &mut Vec<CargoDependency>) -> Result<(), Error> {
    convert_dependency_table(manifest_path, base_path, tables.dependencies, CargoDependencyKind::Normal, target, workspace, dependencies)?;
    convert_dependency_table(manifest_path, base_path, tables.build_dependencies, CargoDependencyKind::Build, target, workspace, dependencies)?;
    convert_dependency_table(manifest_path, base_path, tables.dev_dependencies, CargoDependencyKind::Dev, target, workspace, dependencies)?;

    Ok(())
}

/// Converts a manifest, `rel_path` being its folder relative to the
/// project root.
fn convert_manifest(manifest_path: &Path, rel_path: &Path, raw: RawManifest, workspace: Option<&WorkspaceInheritance<'_>>) -> Result<CargoManifest, Error> {
    let package = match raw.package {
        Some(package) => {
            let version
                = resolve_inherited(manifest_path, "version", package.version, workspace, |package| package.version.as_ref())?;
            let rust_version
                = resolve_inherited(manifest_path, "rust-version", package.rust_version, workspace, |package| package.rust_version.as_ref())?;

            let version = match version {
                Some(version) => CargoVersion::from_file_string(&version).map_err(|err| invalid(manifest_path, err))?,
                None => CargoVersion::from_file_string("0.0.0").unwrap(),
            };

            Some(CargoPackage {
                name: package.name,
                version,
                rust_version,
                links: package.links,
            })
        },

        None => None,
    };

    let mut dependencies
        = Vec::new();

    convert_dependency_tables(manifest_path, rel_path, raw.tables, None, workspace, &mut dependencies)?;

    for (target, tables) in raw.target {
        convert_dependency_tables(manifest_path, rel_path, tables, Some(&target), workspace, &mut dependencies)?;
    }

    Ok(CargoManifest {
        package,
        dependencies,
        features: raw.features,
    })
}

// ---------------------------------------------------------------------------
// Workspaces
// ---------------------------------------------------------------------------

/// The folders matching a pattern of `workspace.members`, relative to the
/// project root. Like for Cargo, a pattern only matches folders, and its
/// wildcards don't cross folder boundaries.
fn expand_member_pattern(project_root: &Path, workspace_rel_path: &Path, pattern: &str) -> Result<Vec<Path>, Error> {
    let pattern_path
        = workspace_rel_path.with_join_str(pattern);

    if !pattern.contains(['*', '?', '[']) {
        return Ok(vec![pattern_path]);
    }

    let glob = GlobBuilder::new(pattern_path.as_str())
        .literal_separator(true)
        .build()
        .map_err(|err| invalid(&project_root.with_join(workspace_rel_path).with_join_str(CARGO_MANIFEST_NAME), err))?
        .compile_matcher();

    // Only the folders under the part of the pattern without wildcards
    // can match
    let prefix = pattern_path.as_str()
        .split('/')
        .take_while(|segment| !segment.contains(['*', '?', '[']))
        .collect::<Vec<_>>()
        .join("/");

    let depth
        = pattern_path.as_str().split('/').count();

    let mut matches
        = Vec::new();
    let mut queue
        = vec![Path::new().with_join_str(&prefix)];

    while let Some(rel_dir) = queue.pop() {
        let Ok(entries) = project_root.with_join(&rel_dir).fs_read_dir() else {
            continue;
        };

        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|file_type| file_type.is_dir()) {
                continue;
            }

            let Some(name) = entry.file_name().to_str().map(|name| name.to_string()) else {
                continue;
            };

            let rel_path
                = rel_dir.with_join_str(&name);

            if glob.is_match(rel_path.as_str()) {
                matches.push(rel_path.clone());
            }

            if rel_path.as_str().split('/').count() < depth {
                queue.push(rel_path);
            }
        }
    }

    Ok(matches)
}

/// Reads the workspace whose root manifest is in the given folder
/// (relative to the project root). A manifest without `[workspace]` is
/// the root of a workspace of its own crate.
pub fn read_cargo_workspace(project_root: &Path, rel_path: &Path) -> Result<CargoWorkspace, Error> {
    let root_manifest_path
        = project_root.with_join(rel_path).with_join_str(CARGO_MANIFEST_NAME);

    let text
        = root_manifest_path.fs_read_text()
            .map_err(|err| invalid(&root_manifest_path, err))?;

    let mut raw
        = parse_raw_manifest(&root_manifest_path, &text)?;

    let raw_workspace
        = raw.workspace.take().unwrap_or_default();

    let inheritance = WorkspaceInheritance {
        rel_path,
        package: raw_workspace.package.as_ref(),
        dependencies: &raw_workspace.dependencies,
    };

    let excluded = raw_workspace.exclude.iter()
        .map(|exclude| rel_path.with_join_str(exclude))
        .collect::<Vec<_>>();

    let is_excluded = |member_path: &Path| {
        excluded.iter().any(|excluded| member_path == excluded || member_path.as_str().starts_with(&format!("{}/", excluded.as_str())))
    };

    let mut patches
        = BTreeMap::new();

    for (source, table) in std::mem::take(&mut raw.patch) {
        let mut dependencies
            = Vec::new();

        convert_dependency_table(&root_manifest_path, rel_path, Some(table), CargoDependencyKind::Normal, None, Some(&inheritance), &mut dependencies)?;

        patches.insert(source, dependencies);
    }

    let has_replace
        = raw.replace.is_some();

    let mut pending
        = Vec::new();

    if raw.package.is_some() {
        pending.push(rel_path.clone());
    }

    for pattern in &raw_workspace.members {
        pending.extend(expand_member_pattern(project_root, rel_path, pattern)?);
    }

    let mut members
        = BTreeMap::new();
    let mut seen
        = BTreeSet::new();

    while let Some(member_path) = pending.pop() {
        if !seen.insert(member_path.clone()) || is_excluded(&member_path) && &member_path != rel_path {
            continue;
        }

        let manifest_path
            = project_root.with_join(&member_path).with_join_str(CARGO_MANIFEST_NAME);

        let manifest = match &member_path == rel_path {
            true => convert_manifest(&manifest_path, &member_path, std::mem::take(&mut raw), Some(&inheritance))?,

            false => {
                let text
                    = manifest_path.fs_read_text()
                        .map_err(|err| invalid(&manifest_path, err))?;

                let member_raw
                    = parse_raw_manifest(&manifest_path, &text)?;

                if member_raw.workspace.is_some() {
                    return Err(invalid(&manifest_path, "a member of a workspace can't be the root of another one"));
                }

                convert_manifest(&manifest_path, &member_path, member_raw, Some(&inheritance))?
            },
        };

        let package
            = manifest.package.clone()
                .ok_or_else(|| invalid(&manifest_path, "a member of a workspace must have a `[package]` table"))?;

        // The crates of the filesystem that are inside the workspace are
        // members of it as well
        for dependency in &manifest.dependencies {
            if let CargoDependencySource::Path {path, ..} = &dependency.source {
                let is_inside
                    = rel_path.is_empty() && !path.as_str().starts_with("../") || path.as_str().starts_with(&format!("{}/", rel_path.as_str()));

                if is_inside {
                    pending.push(path.clone());
                }
            }
        }

        members.insert(member_path.clone(), CargoMember {
            rel_path: member_path,
            package,
            manifest,
        });
    }

    Ok(CargoWorkspace {
        rel_path: rel_path.clone(),
        members: members.into_values().collect(),
        patches,
        has_replace,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel_path: &str, text: &str) {
        let path
            = root.with_join_str(rel_path);

        path.fs_create_parent().unwrap();
        path.fs_write_text(text).unwrap();
    }

    fn temp_root() -> ((), Path) {
        ((), Path::temp_dir().unwrap())
    }

    fn path(path: &str) -> Path {
        Path::from_file_string(path).unwrap()
    }

    fn requirement(dependency: &CargoDependency) -> String {
        match &dependency.source {
            CargoDependencySource::Registry {requirement, ..} => requirement.to_file_string(),
            other => format!("{:?}", other),
        }
    }

    #[test]
    fn test_single_crate() {
        let (_dir, root) = temp_root();

        write(&root, "Cargo.toml", r#"
[package]
name = "app"
version = "0.1.0"

[dependencies]
serde = { version = "1", features = ["derive"] }
log = "0.4"
ssl = { package = "openssl", version = "0.10", optional = true }
local = { path = "crates/local" }

[target.'cfg(unix)'.dependencies]
libc = "0.2"

[dev-dependencies]
insta = "1"

[build-dependencies]
cc = { version = "1.0", default-features = false }

[features]
tls = ["dep:ssl"]
"#);

        write(&root, "crates/local/Cargo.toml", r#"
[package]
name = "local"
"#);

        let workspace
            = read_cargo_workspace(&root, &Path::new()).unwrap();

        assert_eq!(workspace.members.iter().map(|member| (member.rel_path.as_str().to_string(), member.package.name.clone(), member.package.version.to_file_string())).collect::<Vec<_>>(), vec![
            ("".to_string(), "app".to_string(), "0.1.0".to_string()),
            ("crates/local".to_string(), "local".to_string(), "0.0.0".to_string()),
        ]);

        let app
            = &workspace.members[0].manifest;

        let summary = app.dependencies.iter()
            .map(|dependency| (dependency.name.as_str(), dependency.kind, dependency.target.as_deref(), dependency.optional, dependency.default_features))
            .collect::<Vec<_>>();

        assert_eq!(summary, vec![
            ("local", CargoDependencyKind::Normal, None, false, true),
            ("log", CargoDependencyKind::Normal, None, false, true),
            ("serde", CargoDependencyKind::Normal, None, false, true),
            ("ssl", CargoDependencyKind::Normal, None, true, true),
            ("cc", CargoDependencyKind::Build, None, false, false),
            ("insta", CargoDependencyKind::Dev, None, false, true),
            ("libc", CargoDependencyKind::Normal, Some("cfg(unix)"), false, true),
        ]);

        assert_eq!(requirement(&app.dependencies[1]), "^0.4");
        assert_eq!(app.dependencies[2].features, vec!["derive"]);
        assert_eq!(app.dependencies[3].crate_name(), "openssl");
        assert_eq!(app.dependencies[0].source, CargoDependencySource::Path {path: path("crates/local"), requirement: None});
        assert_eq!(app.features.get("tls"), Some(&vec!["dep:ssl".to_string()]));
    }

    #[test]
    fn test_workspace_inheritance() {
        let (_dir, root) = temp_root();

        write(&root, "Cargo.toml", r#"
[workspace]
members = ["crates/*"]
exclude = ["crates/excluded"]

[workspace.package]
version = "1.2.3"
rust-version = "1.80"

[workspace.dependencies]
serde = { version = "1.0.200", features = ["std"] }
tokio = { version = "1", default-features = false }
shared = { path = "shared" }

[patch.crates-io]
serde = { path = "vendor/serde" }
"#);

        write(&root, "crates/a/Cargo.toml", r#"
[package]
name = "a"
version.workspace = true
rust-version = { workspace = true }

[dependencies]
serde = { workspace = true, features = ["derive"], optional = true, default-features = false }
tokio = { workspace = true, default-features = true }
shared.workspace = true
"#);

        write(&root, "crates/b/Cargo.toml", r#"
[package]
name = "b"
version = "2.0.0"
"#);

        write(&root, "crates/excluded/Cargo.toml", r#"
[package]
name = "excluded"
"#);

        write(&root, "shared/Cargo.toml", r#"
[package]
name = "shared"
"#);

        let workspace
            = read_cargo_workspace(&root, &Path::new()).unwrap();

        // The root manifest has no `[package]`, and `shared` is a member
        // for being a path dependency inside the workspace
        assert_eq!(workspace.members.iter().map(|member| member.rel_path.as_str().to_string()).collect::<Vec<_>>(), vec!["crates/a", "crates/b", "shared"]);

        let a
            = &workspace.members[0];

        assert_eq!(a.package.version.to_file_string(), "1.2.3");
        assert_eq!(a.package.rust_version.as_deref(), Some("1.80"));

        let serde
            = &a.manifest.dependencies[0];

        assert_eq!(requirement(serde), "^1.0.200");
        assert_eq!(serde.features, vec!["std", "derive"]);
        assert!(serde.optional);
        // The workspace enables the default features; a member can't
        // disable them
        assert!(serde.default_features);

        // ... but can enable those the workspace disables
        assert!(a.manifest.dependencies[2].default_features);

        // Paths inherited from the workspace are relative to its root
        assert_eq!(a.manifest.dependencies[1].source, CargoDependencySource::Path {path: path("shared"), requirement: None});

        assert_eq!(workspace.patches["crates-io"][0].source, CargoDependencySource::Path {path: path("vendor/serde"), requirement: None});
        assert!(!workspace.has_replace);
    }

    #[test]
    fn test_invalid_manifests() {
        let (_dir, root) = temp_root();

        write(&root, "Cargo.toml", r#"
[package]
name = "app"
version.workspace = true
"#);

        let error
            = read_cargo_workspace(&root, &Path::new()).unwrap_err();

        assert!(error.to_string().contains("doesn't set `workspace.package.version`"), "{error}");

        write(&root, "Cargo.toml", r#"
[package]
name = "app"

[dependencies]
both = { path = "x", git = "https://example.org/x" }
"#);

        let error
            = read_cargo_workspace(&root, &Path::new()).unwrap_err();

        assert!(error.to_string().contains("both a `path` and a `git`"), "{error}");
    }

    #[test]
    fn test_replace() {
        let (_dir, root) = temp_root();

        write(&root, "Cargo.toml", r#"
[package]
name = "app"

[replace]
"foo:0.1.0" = { git = "https://example.org/foo" }
"#);

        assert!(read_cargo_workspace(&root, &Path::new()).unwrap().has_replace);
    }
}
