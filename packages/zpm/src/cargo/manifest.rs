//! Reads the `Cargo.toml` files of a Cargo workspace: the dependencies of
//! each of its crates, once what they inherit from the workspace is applied
//! the way Cargo does.
//!
//! The workspace is the one of the project: its root manifest is the
//! `Cargo.toml` at the root of the project, and its members are the crates
//! Yarn gives, which are its own workspaces (the root of the project is a
//! package, so it can't be one of them). Yarn writes the list of `members`
//! itself.
//!
//! Only what resolving the crates depends on is read. The rest of the
//! manifests (targets, profiles, metadata, ...) is left to Cargo.

use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}};

use serde::Deserialize;
use toml_edit::{DocumentMut, InlineTable, Item, TableLike, Value};
use zpm_primitives::{CargoGitSelector, CargoGitSource, CargoRequirement, CargoVersion};
use zpm_utils::{FromFileString, Path, ToHumanString};

use crate::{
    cargo::{
        git::Checkout,
        index::{CRATES_IO_GIT_INDEX, CRATES_IO_INDEX, normalize_registry_url},
        rust_version::{RustVersion, parse_rust_version},
    },
    error::Error,
};

pub const CARGO_MANIFEST_NAME: &str = "Cargo.toml";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CargoDependencyKind {
    Normal,
    Build,
    Dev,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CargoDependencySource {
    /// A registry: crates.io, unless named otherwise. That's by a name from
    /// the configuration of Cargo (the `registry` key), or by the URL of its
    /// index (the `registry-index` key).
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

    /// A crate of a git repository, by its name. Its requirement, if any, has
    /// to accept the version it has there.
    Git {
        source: CargoGitSource,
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

    pub rust_version: Option<RustVersion>,
    pub edition: Option<String>,
    pub links: Option<String>,
}

/// A crate of the workspace, with what it inherits from it applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoMember {
    /// The folder of the crate, relative to the project root.
    pub rel_path: Path,

    pub package: CargoPackage,
    pub dependencies: Vec<CargoDependency>,
    pub features: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoWorkspace {
    /// The absolute path of the root manifest, at the root of the project,
    /// which may not exist yet.
    pub manifest_path: Path,

    /// Sorted by path.
    pub members: Vec<CargoMember>,

    /// Whether the root manifest has a `[workspace]` table.
    pub is_declared: bool,

    /// The `members` list of that table.
    pub declared_members: Vec<String>,

    /// The names of the dependencies of its `[workspace.dependencies]`,
    /// which the members can inherit.
    pub shared_dependencies: BTreeSet<String>,

    /// The `[patch.<source>]` tables of the root manifest, by source.
    pub patches: BTreeMap<String, Vec<CargoDependency>>,

    /// Whether Cargo prefers the versions of the crates that support the
    /// `rust-version` of the workspace, which it does since the version 3
    /// of its resolver (the default of the 2024 edition).
    pub honors_rust_version: bool,

    /// Whether the root manifest has a `[replace]` table, which Cargo
    /// deprecated in favor of `[patch]` and which Yarn doesn't support.
    pub has_replace: bool,
}

impl CargoWorkspace {
    /// The folder of the root manifest, which is the root of the project.
    pub fn root_path(&self) -> Path {
        self.manifest_path.dirname()
            .expect("Assertion failed: The manifest should be in a folder")
    }

    pub fn lock_path(&self) -> Path {
        self.root_path().with_join_str(crate::cargo::lock::CARGO_LOCK_NAME)
    }

    /// The versions of Rust that the crates it depends on should support.
    /// When no member sets a `rust-version`, Cargo goes by the version of
    /// Rust that's installed; we don't, for the lockfile not to depend on
    /// who generates it.
    pub fn preferred_rust_versions(&self) -> Vec<RustVersion> {
        if !self.honors_rust_version {
            return Vec::new();
        }

        self.members.iter()
            .filter_map(|member| member.package.rust_version)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

// ---------------------------------------------------------------------------
// The manifest as written
// ---------------------------------------------------------------------------

/// A field of the package that may be inherited from the workspace
/// (`version.workspace = true`).
#[derive(Clone, Debug)]
enum MaybeInherited {
    Inherited {
        workspace: bool,
    },

    Value(String),
}

impl<'de> Deserialize<'de> for MaybeInherited {
    // Not an untagged enum, so that the errors tell where they are
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Inherited {
            workspace: bool,
        }

        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = MaybeInherited;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a string, or `{ workspace = true }`")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<MaybeInherited, E> {
                Ok(MaybeInherited::Value(value.to_string()))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<MaybeInherited, A::Error> {
                let inherited
                    = Inherited::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;

                Ok(MaybeInherited::Inherited {workspace: inherited.workspace})
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawPackage {
    name: String,
    version: Option<MaybeInherited>,
    rust_version: Option<MaybeInherited>,
    edition: Option<MaybeInherited>,
    links: Option<String>,

    /// The folder of the root of the workspace, for the crates that aren't
    /// below it.
    workspace: Option<String>,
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
    registry_index: Option<String>,
    package: Option<String>,
    #[serde(default)]
    features: Vec<String>,
    optional: Option<bool>,
    #[serde(alias = "default_features")]
    default_features: Option<bool>,
    workspace: Option<bool>,
}

#[derive(Clone, Debug)]
enum RawDependency {
    Simple(String),
    Detailed(RawDetailedDependency),
}

impl<'de> Deserialize<'de> for RawDependency {
    // Not an untagged enum, so that the errors tell where they are
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = RawDependency;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a version requirement, or a table")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<RawDependency, E> {
                Ok(RawDependency::Simple(value.to_string()))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<RawDependency, A::Error> {
                RawDetailedDependency::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    .map(RawDependency::Detailed)
            }
        }

        deserializer.deserialize_any(Visitor)
    }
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

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawDependencyTables {
    dependencies: Option<RawDependencies>,
    #[serde(alias = "dev_dependencies")]
    dev_dependencies: Option<RawDependencies>,
    #[serde(alias = "build_dependencies")]
    build_dependencies: Option<RawDependencies>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawWorkspacePackage {
    version: Option<String>,
    rust_version: Option<String>,
    edition: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawWorkspace {
    #[serde(default)]
    members: Vec<String>,
    resolver: Option<String>,
    package: Option<RawWorkspacePackage>,
    #[serde(default)]
    dependencies: RawDependencies,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawManifest {
    package: Option<RawPackage>,
    workspace: Option<RawWorkspace>,

    // Not a flattened `RawDependencyTables`, which would lose where the
    // errors are
    dependencies: Option<RawDependencies>,
    #[serde(alias = "dev_dependencies")]
    dev_dependencies: Option<RawDependencies>,
    #[serde(alias = "build_dependencies")]
    build_dependencies: Option<RawDependencies>,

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
    // The messages of the errors show where they are in the file
    toml_edit::de::from_str(text)
        .map_err(|err| invalid(manifest_path, err.to_string().trim_end()))
}

// ---------------------------------------------------------------------------
// Inheritance
// ---------------------------------------------------------------------------

/// What members inherit from the root manifest of their workspace.
struct WorkspaceInheritance<'a> {
    /// The folder of the root manifest, relative to the project root.
    root_path: Path,

    package: Option<&'a RawWorkspacePackage>,
    dependencies: &'a RawDependencies,
}

impl WorkspaceInheritance<'_> {
    fn field<'b>(&'b self, manifest_path: &Path, name: &str, value: impl Fn(&'b RawWorkspacePackage) -> Option<&'b String>) -> Result<&'b String, Error> {
        self.package.and_then(value)
            .ok_or_else(|| invalid(manifest_path, format!("`{}` is inherited from the workspace, which doesn't set `workspace.package.{}`", name, name)))
    }
}

fn resolve_inherited(manifest_path: &Path, name: &str, value: Option<MaybeInherited>, workspace: &WorkspaceInheritance<'_>, from_workspace: impl Fn(&RawWorkspacePackage) -> Option<&String>) -> Result<Option<String>, Error> {
    match value {
        None => Ok(None),
        Some(MaybeInherited::Value(value)) => Ok(Some(value)),
        Some(MaybeInherited::Inherited {workspace: false}) => Err(invalid(manifest_path, format!("`{}.workspace` can only be `true`", name))),
        Some(MaybeInherited::Inherited {workspace: true}) => Ok(Some(workspace.field(manifest_path, name, from_workspace)?.clone())),
    }
}

/// A dependency declared with `workspace = true` gets the declaration of
/// the workspace, along with the features and the `optional` flag of its
/// own. Like Cargo, its `default-features` only counts when the workspace
/// disables them; it can't disable those the workspace enables. The other
/// keys don't count, and Cargo warns about them.
fn inherit_dependency(manifest_path: &Path, name: &str, dependency: RawDetailedDependency, workspace: &WorkspaceInheritance<'_>) -> Result<RawDetailedDependency, Error> {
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

    Ok(merged)
}

/// The registry a dependency is from, unless it's crates.io.
fn convert_registry(manifest_path: &Path, name: &str, dependency: &RawDetailedDependency) -> Result<Option<String>, Error> {
    match (&dependency.registry, &dependency.registry_index) {
        (Some(_), Some(_)) => Err(invalid(manifest_path, format!("`{}` can't have both a `registry` and a `registry-index`", name))),
        (Some(registry), None) => Ok((registry != "crates-io").then(|| registry.clone())),
        (None, Some(index)) => Ok((!is_crates_io_index(index)).then(|| index.clone())),
        (None, None) => Ok(None),
    }
}

/// Whether a `registry-index` names crates.io, by its sparse index or by its
/// git one.
fn is_crates_io_index(index: &str) -> bool {
    let index
        = normalize_registry_url(index);

    index == CRATES_IO_INDEX || index == normalize_registry_url(CRATES_IO_GIT_INDEX)
}

/// Joins the path of a folder as the manifests write them, ie. possibly
/// with a trailing slash; ours never have any.
fn join_folder(base_path: &Path, folder: &str) -> Path {
    let trimmed
        = folder.trim_end_matches('/');

    base_path.with_join_str(match trimmed.is_empty() {
        true => folder,
        false => trimmed,
    })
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
            path: join_folder(base_path, path),
            requirement,
        },

        (None, Some(url)) => {
            let selector = match (&dependency.branch, &dependency.tag, &dependency.rev) {
                (None, None, None) => CargoGitSelector::DefaultBranch,
                (Some(branch), None, None) => CargoGitSelector::Branch(branch.clone()),
                (None, Some(tag), None) => CargoGitSelector::Tag(tag.clone()),
                (None, None, Some(rev)) => CargoGitSelector::Rev(rev.clone()),
                _ => return Err(invalid(manifest_path, format!("`{}` can only have one of `branch`, `tag` and `rev`", name))),
            };

            let source
                = CargoGitSource::new(url, selector)
                    .map_err(|err| invalid(manifest_path, format!("`{}`: {}", name, err)))?;

            CargoDependencySource::Git {source, requirement}
        },

        (None, None) => CargoDependencySource::Registry {
            requirement: requirement.unwrap_or_default(),
            registry: convert_registry(manifest_path, name, &dependency)?,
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

/// Converts the dependencies of a table; those of the `[patch]` tables
/// don't have any `workspace` to inherit from.
fn convert_dependency_table(manifest_path: &Path, base_path: &Path, table: Option<RawDependencies>, kind: CargoDependencyKind, target: Option<&str>, workspace: Option<&WorkspaceInheritance<'_>>, dependencies: &mut Vec<CargoDependency>) -> Result<(), Error> {
    for (name, dependency) in table.unwrap_or_default() {
        let dependency
            = dependency.into_detailed();

        // The paths inherited from the workspace are relative to its root
        let (dependency, base_path) = match (dependency.workspace, workspace) {
            (Some(true), Some(workspace)) => (inherit_dependency(manifest_path, &name, dependency, workspace)?, workspace.root_path.clone()),
            (Some(true), None) => return Err(invalid(manifest_path, format!("`{}` can't be inherited from the workspace here", name))),
            (Some(false), _) => return Err(invalid(manifest_path, format!("`{}.workspace` can only be `true`", name))),
            (None, _) => (dependency, base_path.clone()),
        };

        dependencies.push(convert_dependency(manifest_path, &base_path, &name, dependency, kind, target)?);
    }

    Ok(())
}

fn convert_dependency_tables(manifest_path: &Path, base_path: &Path, tables: RawDependencyTables, target: Option<&str>, workspace: &WorkspaceInheritance<'_>, dependencies: &mut Vec<CargoDependency>) -> Result<(), Error> {
    convert_dependency_table(manifest_path, base_path, tables.dependencies, CargoDependencyKind::Normal, target, Some(workspace), dependencies)?;
    convert_dependency_table(manifest_path, base_path, tables.build_dependencies, CargoDependencyKind::Build, target, Some(workspace), dependencies)?;
    convert_dependency_table(manifest_path, base_path, tables.dev_dependencies, CargoDependencyKind::Dev, target, Some(workspace), dependencies)?;

    Ok(())
}

/// Converts the manifest of a crate, `rel_path` being its folder relative to
/// the project root.
fn convert_member(manifest_path: &Path, rel_path: &Path, raw: RawManifest, workspace: &WorkspaceInheritance<'_>) -> Result<CargoMember, Error> {
    let package = raw.package
        .ok_or_else(|| invalid(manifest_path, "a member of a workspace must have a `[package]` table"))?;

    let version
        = resolve_inherited(manifest_path, "version", package.version, workspace, |package| package.version.as_ref())?;
    let rust_version
        = resolve_inherited(manifest_path, "rust-version", package.rust_version, workspace, |package| package.rust_version.as_ref())?;
    let edition
        = resolve_inherited(manifest_path, "edition", package.edition, workspace, |package| package.edition.as_ref())?;

    if let Some(edition) = &edition {
        edition_resolver(edition).map_err(|err| invalid(manifest_path, err))?;
    }

    let version = match version {
        Some(version) => CargoVersion::from_file_string(&version).map_err(|err| invalid(manifest_path, err))?,
        None => CargoVersion::from_file_string("0.0.0").unwrap(),
    };

    let rust_version = rust_version
        .map(|rust_version| parse_rust_version(&rust_version).ok_or_else(|| invalid(manifest_path, format!("`rust-version` isn't a version of Rust ({})", rust_version))))
        .transpose()?;

    let mut dependencies
        = Vec::new();

    let tables = RawDependencyTables {
        dependencies: raw.dependencies,
        dev_dependencies: raw.dev_dependencies,
        build_dependencies: raw.build_dependencies,
    };

    convert_dependency_tables(manifest_path, rel_path, tables, None, workspace, &mut dependencies)?;

    for (target, tables) in raw.target {
        convert_dependency_tables(manifest_path, rel_path, tables, Some(&target), workspace, &mut dependencies)?;
    }

    Ok(CargoMember {
        rel_path: rel_path.clone(),
        package: CargoPackage {
            name: package.name,
            version,
            rust_version,
            edition,
            links: package.links,
        },
        dependencies,
        features: raw.features,
    })
}

/// Reads the manifest of a crate that doesn't inherit anything.
pub fn parse_crate_manifest(manifest_path: &Path, text: &str) -> Result<CargoMember, Error> {
    let inheritance = WorkspaceInheritance {
        root_path: Path::new(),
        package: None,
        dependencies: &RawDependencies::new(),
    };

    convert_member(manifest_path, &Path::new(), parse_raw_manifest(manifest_path, text)?, &inheritance)
}

// ---------------------------------------------------------------------------
// Standalone manifests
// ---------------------------------------------------------------------------

/// The fields of the package that are paths, which the workspace gives
/// relative to its own folder.
const PACKAGE_PATH_FIELDS: &[&str] = &["license-file", "readme"];

const DEPENDENCY_TABLES: &[&str] = &[
    "dependencies",
    "dev-dependencies",
    "dev_dependencies",
    "build-dependencies",
    "build_dependencies",
];

/// The manifest of a crate once it has everything it inherits, for Cargo to
/// read it without the one of its workspace. It's given that one, unless the
/// crate doesn't have any.
fn make_standalone(manifest_path: &Path, text: &str, workspace_text: Option<&str>, is_workspace_root: bool) -> Result<String, Error> {
    let parse = |text: &str| text.parse::<DocumentMut>()
        .map_err(|err| invalid(manifest_path, err.to_string().trim_end()));

    let mut document
        = parse(text)?;
    let workspace_document
        = parse(workspace_text.unwrap_or_default())?;

    let find_shared = |path: &[&str]| {
        let mut item
            = workspace_document.get("workspace");

        for key in path {
            item = item.and_then(|item| item.get(key));
        }

        item.cloned()
            .and_then(|item| item.into_value().ok())
            .map(|value| value.decorated(" ", ""))
            .ok_or_else(|| invalid(manifest_path, format!("`{}` is inherited from the workspace, which doesn't have it", path.join("."))))
    };

    if let Some(package) = document.get_mut("package").and_then(|package| package.as_table_like_mut()) {
        package.remove("workspace");

        for field in inherited_keys(package) {
            if PACKAGE_PATH_FIELDS.contains(&field.as_str()) && !is_workspace_root {
                package.remove(&field);
            } else {
                package.insert(&field, Item::Value(find_shared(&["package", &field])?));
            }
        }
    }

    for (key, path) in [("lints", ["lints"].as_slice()), ("badges", ["package", "badges"].as_slice())] {
        if document.get(key).is_some_and(is_inherited) {
            document.insert(key, Item::Value(find_shared(path)?));
        }
    }

    let inherit_tables = |parent: &mut dyn TableLike| -> Result<(), Error> {
        for name in DEPENDENCY_TABLES {
            let Some(table) = parent.get_mut(name).and_then(|table| table.as_table_like_mut()) else {
                continue;
            };

            for dependency in inherited_keys(table) {
                let inherited
                    = find_shared(&["dependencies", &dependency])?;

                let Some(merged) = table.get(&dependency).and_then(|own| own.as_table_like()).map(|own| merge_dependency(own, inherited)) else {
                    continue;
                };

                // The key may have been the one of a table
                table.remove(&dependency);
                table.insert(&dependency, Item::Value(merged.into()));
            }
        }

        Ok(())
    };

    inherit_tables(document.as_table_mut())?;

    if let Some(targets) = document.get_mut("target").and_then(|targets| targets.as_table_like_mut()) {
        for (_, target) in targets.iter_mut() {
            if let Some(target) = target.as_table_like_mut() {
                inherit_tables(target)?;
            }
        }
    }

    document.remove("workspace");

    Ok(document.to_string())
}

fn is_inherited(item: &Item) -> bool {
    item.as_table_like()
        .and_then(|table| table.get("workspace"))
        .and_then(|workspace| workspace.as_bool()) == Some(true)
}

fn inherited_keys(table: &dyn TableLike) -> Vec<String> {
    table.iter()
        .filter(|(_, item)| is_inherited(item))
        .map(|(key, _)| key.to_string())
        .collect()
}

/// Same as `inherit_dependency`, but for the text of the manifest.
fn merge_dependency(own: &dyn TableLike, inherited: Value) -> InlineTable {
    let mut merged = match inherited {
        Value::InlineTable(inherited) => inherited,
        requirement => InlineTable::from_iter([("version", requirement)]),
    };

    let get_bool = |table: &dyn TableLike, keys: &[&str]| keys.iter()
        .find_map(|key| table.get(key)?.as_bool());

    let default_features_keys
        = ["default-features", "default_features"];

    if get_bool(&merged, &default_features_keys) == Some(false) {
        let default_features
            = get_bool(own, &default_features_keys).unwrap_or(false);

        merged.remove("default_features");
        merged.insert("default-features", default_features.into());
    }

    if let Some(own_features) = own.get("features").and_then(|features| features.as_array()) {
        let mut features = merged.get("features")
            .and_then(|features| features.as_array())
            .cloned()
            .unwrap_or_default();

        for feature in own_features.iter().filter_map(|feature| feature.as_str()) {
            features.push(feature);
        }

        merged.insert("features", features.into());
    }

    merged.remove("optional");

    if let Some(optional) = get_bool(own, &["optional"]) {
        merged.insert("optional", optional.into());
    }

    // The comments next to it are about the one of the workspace
    merged.decor_mut().clear();
    merged.fmt();
    merged
}

// ---------------------------------------------------------------------------
// Workspaces
// ---------------------------------------------------------------------------

/// Where the manifests are read from. What's above a checkout has nothing to
/// do with the crates it has, unlike for the folders.
#[derive(Clone, Copy)]
enum ManifestRoot<'a> {
    Folder(&'a Path),
    Checkout(&'a Checkout),
}

/// The Cargo.toml files of a project (or of a git repository), by the folder
/// they're in (relative to its root). Each is only read once, even though
/// finding the crates and what they depend on both need them.
pub struct CargoManifests<'a> {
    root: ManifestRoot<'a>,
    manifests: RefCell<BTreeMap<Path, Result<Option<RawManifest>, Error>>>,
}

impl<'a> CargoManifests<'a> {
    pub fn new(project_root: &'a Path) -> Self {
        Self {
            root: ManifestRoot::Folder(project_root),
            manifests: RefCell::new(BTreeMap::new()),
        }
    }

    pub fn from_checkout(checkout: &'a Checkout) -> Self {
        Self {
            root: ManifestRoot::Checkout(checkout),
            manifests: RefCell::new(BTreeMap::new()),
        }
    }

    fn manifest_path(&self, rel_path: &Path) -> Path {
        let folder = match self.root {
            ManifestRoot::Folder(root) => root.with_join(rel_path),
            ManifestRoot::Checkout(_) => rel_path.clone(),
        };

        folder.with_join_str(CARGO_MANIFEST_NAME)
    }

    fn read_text(&self, rel_path: &Path) -> Result<Option<String>, Error> {
        let manifest_path
            = self.manifest_path(rel_path);

        Ok(match self.root {
            ManifestRoot::Folder(_) => manifest_path.fs_read_text_if_exists()?,
            ManifestRoot::Checkout(checkout) => checkout.read_text(&manifest_path),
        })
    }

    fn try_read(&self, rel_path: &Path) -> Result<Option<RawManifest>, Error> {
        self.manifests.borrow_mut()
            .entry(rel_path.clone())
            .or_insert_with(|| {
                self.read_text(rel_path)?
                    .map(|text| parse_raw_manifest(&self.manifest_path(rel_path), &text))
                    .transpose()
            })
            .clone()
    }

    /// The name of the crate a folder contains, if any. The manifests
    /// without a `[package]` table only describe a workspace.
    pub fn read_crate_name(&self, rel_path: &Path) -> Result<Option<String>, Error> {
        let name = self.try_read(rel_path)?
            .and_then(|raw| raw.package)
            .map(|package| package.name);

        Ok(name)
    }

    /// Reads a crate that a crate of the project reaches through `path =`
    /// without it being a member. Cargo reads it in place, with what it
    /// inherits from its own workspace (cf `find_workspace_root`), whose
    /// folder is returned along with it.
    pub fn read_path_crate(&self, rel_path: &Path) -> Result<(CargoMember, Option<Path>), Error> {
        let manifest_path
            = self.manifest_path(rel_path);

        let raw = self.try_read(rel_path)?
            .ok_or_else(|| Error::ManifestNotFound(manifest_path.clone()))?;

        let Some(package) = &raw.package else {
            return Err(invalid(&manifest_path, "a crate must have a `[package]` table"));
        };

        let root_path = match (&raw.workspace, &package.workspace) {
            (Some(_), _) => Some(rel_path.clone()),
            (None, Some(workspace)) => Some(join_folder(rel_path, workspace)),
            (None, None) => self.find_workspace_root(rel_path)?,
        };

        let root_workspace = match &root_path {
            Some(root_path) if root_path == rel_path => raw.workspace.clone(),
            Some(root_path) => self.try_read(root_path)?.and_then(|raw| raw.workspace),
            None => None,
        };

        let root_workspace
            = root_workspace.unwrap_or_default();

        let inheritance = WorkspaceInheritance {
            root_path: root_path.clone().unwrap_or_else(|| rel_path.clone()),
            package: root_workspace.package.as_ref(),
            dependencies: &root_workspace.dependencies,
        };

        Ok((convert_member(&manifest_path, rel_path, raw, &inheritance)?, root_path))
    }

    /// The manifest of a crate with everything it inherits, for the crates
    /// that get taken out of their workspace.
    pub fn read_standalone_manifest(&self, rel_path: &Path) -> Result<String, Error> {
        let manifest_path
            = self.manifest_path(rel_path);

        // Also makes sure that the manifest is valid
        let (_, root_path)
            = self.read_path_crate(rel_path)?;

        let text = self.read_text(rel_path)?
            .ok_or_else(|| Error::ManifestNotFound(manifest_path.clone()))?;

        let workspace_text = root_path.as_ref()
            .map(|root_path| self.read_text(root_path))
            .transpose()?
            .flatten();

        make_standalone(&manifest_path, &text, workspace_text.as_deref(), root_path.as_ref() == Some(rel_path))
    }

    /// The closest folder above a crate whose manifest declares a
    /// workspace, relative to the root.
    fn find_workspace_root(&self, rel_path: &Path) -> Result<Option<Path>, Error> {
        for rel_path in self.parent_folders(rel_path)? {
            if self.try_read(&rel_path)?.is_some_and(|raw| raw.workspace.is_some()) {
                return Ok(Some(rel_path));
            }
        }

        Ok(None)
    }

    /// The folders above the one of a crate, the closest first.
    fn parent_folders(&self, rel_path: &Path) -> Result<Vec<Path>, Error> {
        let parents
            = |path: Path| std::iter::successors(path.dirname(), |path| path.dirname());

        match self.root {
            ManifestRoot::Checkout(_) => Ok(parents(rel_path.clone()).collect()),

            ManifestRoot::Folder(root) => parents(root.with_join(rel_path))
                .map(|path| path.relative_to(root).map_err(|_| Error::ManifestNotFound(self.manifest_path(rel_path))))
                .collect(),
        }
    }

    /// Reads the workspace made of the given crates (relative to the project
    /// root). Its root manifest may not exist yet.
    pub fn read_workspace(&self, member_paths: &[Path]) -> Result<CargoWorkspace, Error> {
        let root_path
            = Path::new();

        let root_manifest_path
            = self.manifest_path(&root_path);

        let root_manifest
            = self.try_read(&root_path)?;

        let has_root_manifest
            = root_manifest.is_some();

        let mut raw_root
            = root_manifest.unwrap_or_default();

        let is_declared
            = raw_root.workspace.is_some();

        let raw_workspace
            = raw_root.workspace.take().unwrap_or_default();

        let inheritance = WorkspaceInheritance {
            root_path: root_path.clone(),
            package: raw_workspace.package.as_ref(),
            dependencies: &raw_workspace.dependencies,
        };

        let mut patches
            = BTreeMap::new();

        for (source, table) in std::mem::take(&mut raw_root.patch) {
            let mut dependencies
                = Vec::new();

            convert_dependency_table(&root_manifest_path, &root_path, Some(table), CargoDependencyKind::Normal, None, None, &mut dependencies)?;

            patches.insert(source, dependencies);
        }

        let has_replace
            = raw_root.replace.is_some();

        // Only the root manifest counts
        let resolver
            = raw_workspace.resolver.clone();

        let mut members
            = BTreeMap::new();

        let check_named_workspace = |manifest_path: &Path, member_path: &Path, raw: &RawManifest| {
            let named_path = raw.package.as_ref()
                .and_then(|package| package.workspace.as_ref())
                .map(|workspace| join_folder(member_path, workspace));

            match named_path {
                Some(named_path) if named_path != root_path
                    => Err(invalid(manifest_path, format!("`package.workspace` leads to {}, but the workspace of the crates is the project", named_path.to_print_string()))),
                _ => Ok(()),
            }
        };

        for member_path in member_paths {
            let manifest_path
                = self.manifest_path(member_path);

            let raw = self.try_read(member_path)?
                .ok_or_else(|| Error::ManifestNotFound(manifest_path.clone()))?;

            if raw.workspace.is_some() {
                return Err(invalid(&manifest_path, "a member of a workspace can't be the root of another one"));
            }

            check_named_workspace(&manifest_path, member_path, &raw)?;

            members.insert(member_path.clone(), convert_member(&manifest_path, member_path, raw, &inheritance)?);
        }

        let members
            = members.into_values().collect::<Vec<_>>();

        let honors_rust_version = match has_root_manifest {
            true => resolver.as_deref() == Some("3"),
            false => generated_resolver(&members) == Some("3"),
        };

        // Cargo would make it a member, but the root of the project is a
        // package
        if raw_root.package.is_some() {
            return Err(invalid(&root_manifest_path, "the root of the project can't be a crate; move it to a folder of its own"));
        }

        Ok(CargoWorkspace {
            manifest_path: root_manifest_path,
            is_declared,
            shared_dependencies: raw_workspace.dependencies.into_keys().collect(),
            declared_members: raw_workspace.members,
            honors_rust_version,
            members,
            patches,
            has_replace,
        })
    }
}

/// The editions Yarn knows the resolver of; a new one takes a release.
const EDITIONS: &[&str] = &["2015", "2018", "2021", "2024"];

/// The version of the resolver that an edition uses by default; none for
/// the oldest ones, whose resolver (the first one) goes without saying.
fn edition_resolver(edition: &str) -> Result<Option<&'static str>, String> {
    match edition {
        "2015" | "2018" => Ok(None),
        "2021" => Ok(Some("2")),
        "2024" => Ok(Some("3")),
        _ => Err(format!("`{}` isn't an edition Yarn supports; the supported ones are {}", edition, EDITIONS.join(", "))),
    }
}

/// The resolver to set in the root manifest of a workspace when Yarn has to
/// create it. Without a crate of its own, it has no edition to tell Cargo
/// which one to use.
pub fn generated_resolver(members: &[CargoMember]) -> Option<&'static str> {
    members.iter()
        .filter_map(|member| member.package.edition.as_deref())
        .max()
        .and_then(|edition| edition_resolver(edition).expect("Assertion failed: The editions are checked when the manifests are read"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zpm_utils::ToFileString;

    fn write(root: &Path, rel_path: &str, text: &str) {
        let path
            = root.with_join_str(rel_path);

        path.fs_create_parent().unwrap();
        path.fs_write_text(text).unwrap();
    }

    fn temp_root() -> Path {
        Path::temp_dir().unwrap()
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
        let root = temp_root();

        write(&root, "crates/app/Cargo.toml", r#"
[package]
name = "app"
version = "0.1.0"

[dependencies]
serde = { version = "1", features = ["derive"] }
log = "0.4"
ssl = { package = "openssl", version = "0.10", optional = true }
local = { path = "../local" }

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
            = CargoManifests::new(&root).read_workspace(&[path("crates/app"), path("crates/local")]).unwrap();

        assert_eq!(workspace.members.iter().map(|member| (member.rel_path.as_str().to_string(), member.package.name.clone(), member.package.version.to_file_string())).collect::<Vec<_>>(), vec![
            ("crates/app".to_string(), "app".to_string(), "0.1.0".to_string()),
            ("crates/local".to_string(), "local".to_string(), "0.0.0".to_string()),
        ]);

        let app
            = &workspace.members[0];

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
        let root = temp_root();

        write(&root, "Cargo.toml", r#"
[workspace]
members = ["elsewhere"]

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

        write(&root, "shared/Cargo.toml", r#"
[package]
name = "shared"
"#);

        let workspace
            = CargoManifests::new(&root).read_workspace(&[path("crates/a"), path("crates/b"), path("shared")]).unwrap();

        // The members are the given crates, whatever the root manifest says
        assert_eq!(workspace.members.iter().map(|member| member.rel_path.as_str().to_string()).collect::<Vec<_>>(), vec!["crates/a", "crates/b", "shared"]);

        let a
            = &workspace.members[0];

        assert_eq!(a.package.version.to_file_string(), "1.2.3");
        assert_eq!(a.package.rust_version, Some((1, 80, 0)));

        let serde
            = &a.dependencies[0];

        assert_eq!(requirement(serde), "^1.0.200");
        assert_eq!(serde.features, vec!["std", "derive"]);
        assert!(serde.optional);
        // The workspace enables the default features; a member can't
        // disable them
        assert!(serde.default_features);

        // ... but can enable those the workspace disables
        assert!(a.dependencies[2].default_features);

        // Paths inherited from the workspace are relative to its root
        assert_eq!(a.dependencies[1].source, CargoDependencySource::Path {path: path("shared"), requirement: None});

        assert_eq!(workspace.patches["crates-io"][0].source, CargoDependencySource::Path {path: path("vendor/serde"), requirement: None});
        assert!(!workspace.has_replace);
    }

    #[test]
    fn test_invalid_manifests() {
        // Each case has a project of its own, whose root manifest is optional
        let error = |root_manifest: Option<&str>, crate_manifest: &str| {
            let root = temp_root();

            if let Some(root_manifest) = root_manifest {
                write(&root, "Cargo.toml", root_manifest);
            }

            write(&root, "crates/app/Cargo.toml", crate_manifest);

            CargoManifests::new(&root).read_workspace(&[path("crates/app")]).unwrap_err().to_string()
        };

        let message = error(None, "[package]\nname = \"app\"\nversion.workspace = true\n");
        assert!(message.contains("doesn't set `workspace.package.version`"), "{message}");

        let message = error(None, "[package]\nname = \"app\"\n\n[dependencies]\nboth = { path = \"x\", git = \"https://example.org/x\" }\n");
        assert!(message.contains("both a `path` and a `git`"), "{message}");

        let message = error(None, "[package]\nname = \"app\"\nrust-version = \"stable\"\n");
        assert!(message.contains("isn't a version of Rust"), "{message}");

        // The errors of the syntax tell where they are
        let message = error(None, "[package]\nname = \"app\"\n\n[dependencies]\nserde = { features = \"derive\" }\n");
        assert!(message.contains("line 5"), "{message}");

        // The root of the project is a package
        let message = error(Some("[package]\nname = \"root\"\n"), "[package]\nname = \"app\"\n");
        assert!(message.contains("can't be a crate"), "{message}");

        let root = temp_root();

        write(&root, "Cargo.toml", r#"
[workspace.dependencies]
serde = "1"

[patch.crates-io]
serde = { workspace = true }
"#);

        let message
            = CargoManifests::new(&root).read_workspace(&[]).unwrap_err().to_string();

        assert!(message.contains("can't be inherited from the workspace here"), "{message}");
    }

    #[test]
    fn test_inherited_dependency_keys() {
        let root = temp_root();

        write(&root, "Cargo.toml", "[workspace.dependencies]\nbench = { package = \"real-bench\", version = \"1\" }\n");
        write(&root, "crates/app/Cargo.toml", "[package]\nname = \"app\"\n\n[dependencies]\nbench = { workspace = true, package = \"other-bench\", version = \"2\" }\n");

        let workspace
            = CargoManifests::new(&root).read_workspace(&[path("crates/app")]).unwrap();

        let dependency
            = &workspace.members[0].dependencies[0];

        // Cargo only warns that they're unused
        assert_eq!(dependency.crate_name(), "real-bench");
        assert_eq!(requirement(dependency), "^1");
    }

    #[test]
    fn test_standalone_manifest() {
        let root = temp_root();

        write(&root, "Cargo.toml", r#"
[workspace]
members = ["a"]

[workspace.package]
version = "1.2.3"
authors = ["Someone"]
readme = "README.md"

[workspace.lints.rust]
unsafe_code = "forbid"

[workspace.dependencies]
serde = { version = "1", default-features = false, features = ["std"] } # Ours
log = "0.4"
b = { path = "b" }
"#);

        write(&root, "a/Cargo.toml", r#"# Mine
[package]
name = "a"
version.workspace = true
authors = { workspace = true }
readme.workspace = true
edition = "2021"
workspace = ".."

[lints]
workspace = true

[dependencies]
serde = { workspace = true, default-features = true, features = ["derive"], optional = true }
b.workspace = true
cc = "1"

[dependencies.log]
workspace = true
features = ["kv"]

[target.'cfg(unix)'.dev-dependencies]
log.workspace = true
"#);

        let text
            = CargoManifests::new(&root).read_standalone_manifest(&path("a")).unwrap();

        assert_eq!(text, r#"lints = { rust = { unsafe_code = "forbid" } }
# Mine
[package]
name = "a"
version = "1.2.3"
authors = ["Someone"]
edition = "2021"

[dependencies]
cc = "1"
serde = { version = "1", default-features = true, features = ["std", "derive"], optional = true }
b = { path = "b" }
log = { version = "0.4", features = ["kv"] }

[target.'cfg(unix)'.dev-dependencies]
log = { version = "0.4" }
"#);

        let member
            = parse_crate_manifest(&path("Cargo.toml"), &text).unwrap();

        assert_eq!(member.package.version.to_file_string(), "1.2.3");
        assert_eq!(member.dependencies.len(), 5);
    }

    #[test]
    fn test_git_dependencies() {
        let root = temp_root();

        write(&root, "crates/app/Cargo.toml", r#"
[package]
name = "app"

[dependencies]
a = { git = "https://example.org/a" }
b = { git = "https://example.org/b", branch = "next" }
c = { git = "https://example.org/c", tag = "v1", version = "1" }
d = { git = "https://example.org/d", rev = "abc" }
"#);

        let workspace
            = CargoManifests::new(&root).read_workspace(&[path("crates/app")]).unwrap();

        let sources = workspace.members[0].dependencies.iter()
            .map(|dependency| match &dependency.source {
                CargoDependencySource::Git {source, requirement} => (source.to_file_string(), requirement.as_ref().map(|requirement| requirement.to_file_string())),
                other => panic!("Unexpected source: {:?}", other),
            })
            .collect::<Vec<_>>();

        assert_eq!(sources, vec![
            ("git+https://example.org/a".to_string(), None),
            ("git+https://example.org/b?branch=next".to_string(), None),
            ("git+https://example.org/c?tag=v1".to_string(), Some("^1".to_string())),
            ("git+https://example.org/d?rev=abc".to_string(), None),
        ]);

        write(&root, "crates/app/Cargo.toml", "[package]\nname = \"app\"\n[dependencies]\na = { git = \"https://example.org/a\", tag = \"v1\", rev = \"abc\" }\n");
        assert!(CargoManifests::new(&root).read_workspace(&[path("crates/app")]).is_err());
    }

    #[test]
    fn test_resolver() {
        let resolver = |root_manifest: &str| {
            let root = temp_root();

            write(&root, "Cargo.toml", root_manifest);
            write(&root, "a/Cargo.toml", "[package]\nname = \"a\"\nedition = \"2024\"\n");

            CargoManifests::new(&root).read_workspace(&[path("a")]).unwrap().honors_rust_version
        };

        // The resolver of the workspace
        assert!(resolver("[workspace]\nresolver = \"3\"\n"));
        assert!(!resolver("[workspace]\nresolver = \"2\"\n"));
        assert!(!resolver("[workspace]\n"));

        // Yarn writes the one of the most recent edition of the crates when
        // it creates the root manifest
        let root = temp_root();
        write(&root, "a/Cargo.toml", "[package]\nname = \"a\"\nedition = \"2024\"\n");
        assert!(CargoManifests::new(&root).read_workspace(&[path("a")]).unwrap().honors_rust_version);
    }

    #[test]
    fn test_unknown_edition() {
        let root = temp_root();
        write(&root, "a/Cargo.toml", "[package]\nname = \"a\"\nedition = \"2027\"\n");

        let message = CargoManifests::new(&root).read_workspace(&[path("a")]).unwrap_err().to_string();
        assert!(message.contains("`2027` isn't an edition Yarn supports; the supported ones are 2015, 2018, 2021, 2024"), "{message}");
    }

    #[test]
    fn test_replace() {
        let root = temp_root();

        write(&root, "Cargo.toml", r#"
[replace]
"foo:0.1.0" = { git = "https://example.org/foo" }
"#);

        assert!(CargoManifests::new(&root).read_workspace(&[]).unwrap().has_replace);
    }

    #[test]
    fn test_registry_index() {
        let registry = |fields: &str| {
            let root = temp_root();

            write(&root, "crates/app/Cargo.toml", &format!("[package]\nname = \"app\"\n[dependencies]\nfoo = {{ version = \"1\", {} }}\n", fields));

            let workspace
                = CargoManifests::new(&root).read_workspace(&[path("crates/app")])?;

            match &workspace.members[0].dependencies[0].source {
                CargoDependencySource::Registry {registry, ..} => Ok(registry.clone()),
                other => panic!("Unexpected source: {:?}", other),
            }
        };

        let unwrap = |registry: Result<Option<String>, Error>| registry.unwrap();

        assert_eq!(unwrap(registry("registry = \"mine\"")), Some("mine".to_string()));
        assert_eq!(unwrap(registry("registry = \"crates-io\"")), None);
        assert_eq!(unwrap(registry("registry-index = \"https://example.org/index\"")), Some("https://example.org/index".to_string()));
        assert_eq!(unwrap(registry("registry-index = \"https://github.com/rust-lang/crates.io-index\"")), None);
        assert_eq!(unwrap(registry("registry-index = \"sparse+https://index.crates.io/\"")), None);
        assert_eq!(unwrap(registry("registry-index = \"sparse+https://index.crates.io\"")), None);
        assert!(registry("registry = \"mine\", registry-index = \"https://example.org/index\"").is_err());
    }

    #[test]
    fn test_join_folder() {
        let join
            = |base_path: &str, folder: &str| join_folder(&path(base_path), folder).as_str().to_string();

        assert_eq!(join("a", "../b"), "b");
        assert_eq!(join("a", "../b/"), "b");
        assert_eq!(join("a", ".."), "");
        assert_eq!(join("a", "../"), "");
        assert_eq!(join("a", "."), "a");
        assert_eq!(join("", "."), "");
        assert_eq!(join("", "b//"), "b");
        assert_eq!(join("a", "../../b"), "../b");
        assert_eq!(join("a", "/b/"), "/b");
    }

    #[test]
    fn test_named_workspace_root() {
        let root = temp_root();

        write(&root, "a/Cargo.toml", "[package]\nname = \"a\"\nworkspace = \"../\"\n");
        write(&root, "b/Cargo.toml", "[package]\nname = \"b\"\n");

        assert!(CargoManifests::new(&root).read_workspace(&[path("a"), path("b")]).is_ok());

        write(&root, "a/Cargo.toml", "[package]\nname = \"a\"\nworkspace = \"../other\"\n");

        let error
            = CargoManifests::new(&root).read_workspace(&[path("a"), path("b")]).unwrap_err().to_string();

        assert!(error.contains("package.workspace"), "{error}");
    }
}
