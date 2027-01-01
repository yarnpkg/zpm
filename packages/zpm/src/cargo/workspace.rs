//! The crates of the project. They're found like any other workspace,
//! through the `workspaces` patterns of the package.json files: Yarn
//! decides of the crates that are part of the project, and Cargo is told
//! about them (cf `prepare_workspace_members`).

use std::collections::{BTreeMap, BTreeSet};

use zpm_config::{IslandDefinition, IslandLinker};
use zpm_primitives::{CargoGitSource, Descriptor, Ident};
use zpm_utils::{Path, ToFileString, ToHumanString};

use crate::{
    cargo::{
        index::DependencyKind,
        manifest::{CARGO_MANIFEST_NAME, CargoDependency, CargoDependencyKind, CargoDependencySource, CargoManifests, CargoMember, CargoPackage, CargoWorkspace, generated_resolver},
        summary::{CrateDependency, CrateSource, CrateSummary, declare_dependencies},
    },
    error::Error,
    manifests::{WorkspaceManifest, cargo_toml::declare_dependency},
    project::Workspace,
};

#[derive(Default)]
pub struct LoadedCrates {
    /// The time of the last change made to their manifests.
    pub last_changed_at: u128,

    /// The Cargo workspace of each Cargo island having crates, or what's
    /// wrong with it.
    pub cargo_workspaces: BTreeMap<String, Result<CargoWorkspace, Error>>,
}

/// Adds the crates to the workspaces of a project: those of `crate_folders`
/// (as found by `Workspace::workspaces_and_crates`) that a Cargo island
/// installs, the others not being workspaces. The folders of the packages
/// can't have a crate as well, and the crates can't share their name with
/// another workspace.
///
/// The crates of the island are the members of the Cargo workspace of the
/// project, whose root manifest is the one at its root. A project thus can't
/// have more than one Cargo island.
///
/// Every command loads the project, including those that have nothing to do
/// with the crates and those that would fix them. What's wrong with what the
/// manifest of a crate says thus isn't reported here, but by whoever needs it
/// (cf `Project::cargo_workspace`); only the projects that can't be told
/// apart into workspaces are refused.
pub fn load_crates(project_cwd: &Path, islands: &BTreeMap<String, IslandDefinition>, workspaces: &mut Vec<Workspace>, crate_folders: &BTreeMap<Path, u128>) -> Result<LoadedCrates, Error> {
    let mut loaded
        = LoadedCrates::default();

    let manifests
        = CargoManifests::new(project_cwd);

    // The root manifest of the Cargo workspace only makes a crate when it
    // has a `[package]` table; any other manifest is meant to be one
    let root_has_crate = project_cwd.with_join_str(CARGO_MANIFEST_NAME).fs_exists()
        && matches!(manifests.read_crate_name(&Path::new()), Ok(Some(_)));

    let mixed_workspace = workspaces.iter()
        .map(|workspace| &workspace.rel_path)
        .find(|rel_path| match rel_path.is_empty() {
            true => root_has_crate,
            false => crate_folders.contains_key(*rel_path) && !matches!(manifests.read_crate_name(rel_path), Ok(None)),
        });

    if let Some(rel_path) = mixed_workspace {
        return Err(Error::MixedWorkspaceManifests(rel_path.clone()));
    }

    let cargo_islands = islands.iter()
        .filter(|(_, island)| island.linker.value == IslandLinker::Cargo)
        .collect::<Vec<_>>();

    if cargo_islands.is_empty() {
        return Ok(loaded);
    }

    let package_folders = workspaces.iter()
        .map(|workspace| workspace.rel_path.clone())
        .collect::<BTreeSet<_>>();

    let is_installed = |workspace: &Workspace| cargo_islands.iter()
        .any(|(_, island)| island.matches_workspace(&workspace.name));

    for (rel_path, changed_at) in crate_folders {
        if package_folders.contains(rel_path) {
            continue;
        }

        let crate_name = match manifests.read_crate_name(rel_path) {
            Ok(Some(crate_name)) => crate_name,
            Ok(None) => continue,
            Err(_) => guess_crate_name(project_cwd, rel_path),
        };

        let workspace
            = Workspace::from_crate(project_cwd, rel_path, crate_name, *changed_at);

        // The crates nobody installs aren't workspaces
        if !is_installed(&workspace) {
            continue;
        }

        workspaces.push(workspace);
        loaded.last_changed_at = loaded.last_changed_at.max(*changed_at);
    }

    // The root workspace comes first
    workspaces[1..].sort_by(|w1, w2| {
        w1.rel_path.cmp(&w2.rel_path)
    });

    let root_manifest_path
        = project_cwd.with_join_str(CARGO_MANIFEST_NAME);

    if root_manifest_path.fs_exists() {
        loaded.last_changed_at = loaded.last_changed_at.max(modified_at(&root_manifest_path)?);
    }

    for (_, island) in &cargo_islands {
        check_crate_names(workspaces, island)?;
    }

    for (island_id, island) in &cargo_islands {
        let member_paths = workspaces.iter()
            .filter(|workspace| workspace.crate_manifest().is_some() && island.matches_workspace(&workspace.name))
            .map(|workspace| workspace.rel_path.clone())
            .collect::<Vec<_>>();

        // The install reports the islands that don't match anything
        if member_paths.is_empty() {
            continue;
        }

        if cargo_islands.len() > 1 {
            let island_ids = cargo_islands.iter()
                .map(|(island_id, _)| island_id.to_string())
                .collect();

            loaded.cargo_workspaces.insert(island_id.to_string(), Err(Error::MultipleCargoIslands(island_ids)));
            continue;
        }

        let cargo_workspace
            = manifests.read_workspace(&member_paths);

        for member in cargo_workspace.iter().flat_map(|workspace| &workspace.members) {
            let crate_dependencies = member.dependencies.iter()
                .filter_map(|dependency| declare_dependency(dependency, &member_paths))
                .collect();

            let workspace = workspaces.iter_mut()
                .find(|workspace| workspace.rel_path == member.rel_path)
                .expect("Assertion failed: The members should be workspaces");

            if let WorkspaceManifest::CargoToml(crate_manifest) = &mut workspace.manifest {
                crate_manifest.dependencies = crate_dependencies;
            }
        }

        loaded.cargo_workspaces.insert(island_id.to_string(), cargo_workspace);
    }

    Ok(loaded)
}

/// Makes sure that the crates of an island don't share their name with
/// another workspace: the lockfile and the installs couldn't tell them apart,
/// nor could Cargo for two crates.
fn check_crate_names(workspaces: &[Workspace], island: &IslandDefinition) -> Result<(), Error> {
    let crates = workspaces.iter()
        .filter(|workspace| workspace.crate_manifest().is_some() && island.matches_workspace(&workspace.name))
        .collect::<Vec<_>>();

    // The workspace of a crate is named after it
    for workspace in &crates {
        let homonym = workspaces.iter()
            .find(|other| other.name == workspace.name && other.rel_path != workspace.rel_path);

        if let Some(homonym) = homonym {
            return Err(Error::DuplicateCrateName(workspace.name.to_file_string(), homonym.rel_path.clone(), workspace.rel_path.clone()));
        }
    }

    Ok(())
}

/// The likely name of a crate whose manifest can't be read: the one its
/// `[package]` table seems to set, or else the one of its folder.
fn guess_crate_name(project_cwd: &Path, rel_path: &Path) -> String {
    let manifest_path = project_cwd
        .with_join(rel_path)
        .with_join_str(CARGO_MANIFEST_NAME);

    let declared_name = manifest_path.fs_read_text().ok().and_then(|text| {
        let mut is_package
            = false;

        text.lines().find_map(|line| {
            let line
                = line.trim();

            if line.starts_with('[') {
                is_package = line.trim_end_matches(|ch: char| ch != ']') == "[package]";
                return None;
            }

            let value = line.strip_prefix("name")
                .filter(|_| is_package)?
                .trim_start()
                .strip_prefix('=')?;

            value.split(['"', '\'']).nth(1).map(|name| name.to_string())
        })
    });

    declared_name
        .or_else(|| rel_path.basename().map(|name| name.to_string()))
        .unwrap_or_default()
}

fn modified_at(path: &Path) -> Result<u128, Error> {
    let modified_at = path.fs_metadata()?.modified()?
        .duration_since(std::time::UNIX_EPOCH).unwrap()
        .as_nanos();

    Ok(modified_at)
}

/// What an island has to install for its crates.
#[derive(Clone, Debug)]
pub struct IslandCrates {
    pub workspace: CargoWorkspace,

    /// The crates, by the name of their Yarn workspace.
    pub summaries: BTreeMap<Ident, CrateSummary>,

    pub packages: BTreeMap<Ident, CargoPackage>,

    /// What each of them depends on. `Cargo.lock` covers everything they
    /// may need, so that's with all their features.
    pub dependencies: BTreeMap<Ident, BTreeMap<Ident, Descriptor>>,

    /// The ones that nothing but its tests, examples, ... needs.
    pub dev_dependencies: BTreeMap<Ident, BTreeSet<Ident>>,

    /// The crates that the crates reach through `path =` without them being
    /// members, by their name.
    pub path_crates: BTreeMap<Ident, PathCrate>,
}

/// A crate that Cargo reads in place, outside of the project.
#[derive(Clone, Debug)]
pub struct PathCrate {
    /// Its folder, relative to the project root.
    pub path: Path,

    /// The files it's described by, relative to the project root: its
    /// manifest, and the one of the workspace it inherits from.
    pub manifest_paths: Vec<Path>,

    pub package: CargoPackage,
    pub summary: CrateSummary,
    pub dependencies: BTreeMap<Ident, Descriptor>,
}

pub fn describe_island_crates(project_cwd: &Path, workspace: CargoWorkspace, crates: &[&Workspace]) -> Result<IslandCrates, Error> {
    let idents_by_path = crates.iter()
        .map(|workspace| (&workspace.rel_path, &workspace.name))
        .collect::<BTreeMap<_, _>>();

    describe_crates(project_cwd, workspace, &idents_by_path)
}

/// Same as `describe_island_crates`, given the name of the crate of each
/// folder; it's also what tells whether Yarn can install them at all (cf
/// `yarn import cargo`).
pub fn describe_crates(project_cwd: &Path, workspace: CargoWorkspace, idents_by_path: &BTreeMap<&Path, &Ident>) -> Result<IslandCrates, Error> {
    if workspace.has_replace {
        return Err(unsupported(&workspace.manifest_path, "Cargo deprecated `[replace]`; use `[patch]` instead"));
    }

    if !workspace.patches.is_empty() {
        return Err(unsupported(&workspace.manifest_path, "`[patch]` isn't supported yet"));
    }

    let mut summaries
        = BTreeMap::new();
    let mut packages
        = BTreeMap::new();
    let mut dependencies
        = BTreeMap::new();
    let mut dev_dependencies
        = BTreeMap::new();

    let mut pending_paths
        = Vec::new();

    for member in &workspace.members {
        let manifest_path = project_cwd
            .with_join(&member.rel_path)
            .with_join_str(CARGO_MANIFEST_NAME);

        let ident
            = idents_by_path[&member.rel_path];
        let summary
            = summarize_member(project_cwd, &manifest_path, member, idents_by_path, true)?;

        pending_paths.extend(path_sources(&summary));

        let declared
            = declare_dependencies(&summary.active_dependencies(&summary.all_features()))?;

        let dev_declared = declared.iter()
            .filter(|(_, sources)| sources.iter().all(|source| summary.is_dev_source(source)))
            .map(|(descriptor, _)| descriptor.ident.clone())
            .collect();

        let declared = declared.into_iter()
            .map(|(descriptor, _)| (descriptor.ident.clone(), descriptor))
            .collect();

        summaries.insert(ident.clone(), summary);
        packages.insert(ident.clone(), member.package.clone());
        dependencies.insert(ident.clone(), declared);
        dev_dependencies.insert(ident.clone(), dev_declared);
    }

    let manifests
        = CargoManifests::new(project_cwd);

    let mut path_crates: BTreeMap<Ident, PathCrate>
        = BTreeMap::new();

    while let Some((ident, path)) = pending_paths.pop() {
        if path_crates.get(&ident).is_some_and(|path_crate| path_crate.path == path) {
            continue;
        }

        let manifest_path = project_cwd
            .with_join(&path)
            .with_join_str(CARGO_MANIFEST_NAME);

        let (member, workspace_root)
            = manifests.read_path_crate(&path)?;

        let manifest_paths = std::iter::once(&path).chain(workspace_root.as_ref())
            .map(|folder| folder.with_join_str(CARGO_MANIFEST_NAME))
            .collect();

        if member.package.name != ident.as_str() {
            return Err(unsupported(&manifest_path, format!("it's the crate {}, but its dependents name it {}", member.package.name, ident.as_str())));
        }

        if let Some(other) = path_crates.get(&ident) {
            return Err(unsupported(&manifest_path, format!("the crate {} is also in {}; Cargo can't have both", ident.as_str(), other.path.to_print_string())));
        }

        if summaries.contains_key(&ident) {
            return Err(unsupported(&manifest_path, format!("the crate {} has the name of a workspace of the island", ident.as_str())));
        }

        // Cargo only looks at the development dependencies of the members
        let summary
            = summarize_member(project_cwd, &manifest_path, &member, idents_by_path, false)?;

        pending_paths.extend(path_sources(&summary));

        let dependencies = declare_dependencies(&summary.active_dependencies(&summary.all_features()))?.into_iter()
            .map(|(descriptor, _)| (descriptor.ident.clone(), descriptor))
            .collect();

        path_crates.insert(ident, PathCrate {path, manifest_paths, package: member.package, summary, dependencies});
    }

    Ok(IslandCrates {workspace, summaries, packages, dependencies, dev_dependencies, path_crates})
}

/// The crates outside of the project that a crate reaches through `path =`.
fn path_sources(summary: &CrateSummary) -> Vec<(Ident, Path)> {
    summary.sources().into_iter()
        .filter_map(|source| match source {
            CrateSource::Path {ident, path} => Some((ident.clone(), path.clone())),
            _ => None,
        })
        .collect()
}

/// What a crate depends on: a crate of the project, along with its
/// development dependencies unlike for the crates of the registry, or a
/// crate it reaches through `path =`, without them.
fn summarize_member(project_cwd: &Path, manifest_path: &Path, member: &CargoMember, idents_by_path: &BTreeMap<&Path, &Ident>, with_dev_dependencies: bool) -> Result<CrateSummary, Error> {
    summarize(manifest_path, member, with_dev_dependencies, |dependency, path| match idents_by_path.get(path) {
        Some(ident) => Ok(CrateSource::Workspace((*ident).clone())),

        // Cargo would silently make it part of the workspace
        None if is_in_project(project_cwd, path) => {
            Err(unsupported(manifest_path, format!("{} is in {}, which isn't a workspace of the same island", dependency.name, path.to_print_string())))
        },

        None => Ok(CrateSource::Path {
            ident: Ident::new(dependency.crate_name()),
            path: path.clone(),
        }),
    })
}

/// What a crate of a git repository depends on, given its manifest once it's
/// out of its workspace. Cargo finds the crates it has by path by their name,
/// amongst those of the repository.
pub fn summarize_git_crate(member: &CargoMember, source: &CargoGitSource) -> Result<CrateSummary, Error> {
    let manifest_path
        = Path::new().with_join_str(CARGO_MANIFEST_NAME);

    summarize(&manifest_path, member, false, |dependency, _| Ok(CrateSource::Git {
        crate_name: dependency.crate_name().to_string(),
        source: source.clone(),
        requirement: match &dependency.source {
            CargoDependencySource::Path {requirement, ..} => requirement.clone(),
            _ => None,
        },
    }))
}

/// What a crate depends on, given where those it has by path come from.
fn summarize(manifest_path: &Path, member: &CargoMember, with_dev_dependencies: bool, get_path_source: impl Fn(&CargoDependency, &Path) -> Result<CrateSource, Error>) -> Result<CrateSummary, Error> {
    let mut dependencies
        = Vec::new();

    for dependency in &member.dependencies {
        if !with_dev_dependencies && dependency.kind == CargoDependencyKind::Dev {
            continue;
        }

        let source = match &dependency.source {
            CargoDependencySource::Path {path, ..} => get_path_source(dependency, path)?,

            CargoDependencySource::Git {source, requirement} => CrateSource::Git {
                crate_name: dependency.crate_name().to_string(),
                source: source.clone(),
                requirement: requirement.clone(),
            },

            CargoDependencySource::Registry {registry: Some(registry), ..} => {
                return Err(unsupported(manifest_path, format!("{} comes from the {} registry; only crates.io is supported yet", dependency.name, registry)));
            },

            CargoDependencySource::Registry {requirement, ..} => CrateSource::Registry {
                crate_name: dependency.crate_name().to_string(),
                requirement: requirement.clone(),
            },
        };

        dependencies.push(CrateDependency {
            name: dependency.name.clone(),
            source,
            kind: match dependency.kind {
                CargoDependencyKind::Normal => DependencyKind::Normal,
                CargoDependencyKind::Build => DependencyKind::Build,
                CargoDependencyKind::Dev => DependencyKind::Dev,
            },
            has_target: dependency.target.is_some(),
            optional: dependency.optional,
            default_features: dependency.default_features,
            features: dependency.features.clone(),
        });
    }

    let summary = CrateSummary::new(dependencies, &member.features, member.package.links.clone())
        .map_err(|reason| Error::InvalidCargoManifest(manifest_path.clone(), reason))?;

    summary.check_names()
        .map_err(|reason| Error::InvalidCargoManifest(manifest_path.clone(), reason))?;

    Ok(summary)
}

/// Makes the crates of the project the members of its Cargo workspace,
/// whose `members` list Yarn owns. Returns the path of the root manifest
/// and what it must be, unless the list is already the one Yarn writes. The
/// rest of the file belongs to the user.
pub fn prepare_workspace_members(workspace: &CargoWorkspace) -> Result<Option<(Path, String)>, Error> {
    let expected = workspace.members.iter()
        .map(|member| member.rel_path.to_file_string())
        .collect::<Vec<_>>();

    if workspace.is_declared && workspace.declared_members == expected {
        return Ok(None);
    }

    let text
        = workspace.manifest_path.fs_read_text_if_exists()?;

    let mut document
        = text.as_deref().unwrap_or_default()
            .parse::<toml_edit::DocumentMut>()
            .map_err(|err| Error::InvalidCargoManifest(workspace.manifest_path.clone(), err.to_string()))?;

    let table = document.entry("workspace")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .ok_or_else(|| Error::InvalidCargoManifest(workspace.manifest_path.clone(), "`workspace` must be a table".to_string()))?;

    if text.is_none() {
        if let Some(resolver) = generated_resolver(&workspace.members) {
            table.insert("resolver", toml_edit::value(resolver));
        }
    }

    let mut members
        = toml_edit::Array::new();

    for member_path in expected {
        members.push(member_path);
    }

    for member in members.iter_mut() {
        member.decor_mut().set_prefix("\n    ");
    }

    members.set_trailing("\n");
    members.set_trailing_comma(true);

    table.insert("members", toml_edit::value(members));

    Ok(Some((workspace.manifest_path.clone(), document.to_string())))
}

/// Whether a folder, relative to the project root, is inside it.
fn is_in_project(project_cwd: &Path, path: &Path) -> bool {
    match path.is_absolute() {
        true => project_cwd.contains(path),
        false => !path.as_str().starts_with(".."),
    }
}

fn unsupported(manifest_path: &Path, message: impl std::fmt::Display) -> Error {
    Error::UnsupportedCargoManifest(manifest_path.clone(), message.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zpm_utils::FromFileString;

    fn write(root: &Path, rel_path: &str, text: &str) {
        let path
            = root.with_join_str(rel_path);

        path.fs_create_parent().unwrap();
        path.fs_write_text(text).unwrap();
    }

    /// The root manifest once the members are updated, if they had to be.
    fn update(root: &Path, members: &[&str]) -> Option<String> {
        let members = members.iter()
            .map(|member| Path::from_file_string(member).unwrap())
            .collect::<Vec<_>>();

        let workspace
            = CargoManifests::new(root).read_workspace(&members).unwrap();

        prepare_workspace_members(&workspace).unwrap()
            .map(|(_, content)| content)
    }

    #[test]
    fn test_prepare_workspace_members() {
        let root
            = Path::temp_dir().unwrap();

        write(&root, "crates/a/Cargo.toml", "[package]\nname = \"a\"\nedition = \"2021\"\n");
        write(&root, "crates/b/Cargo.toml", "[package]\nname = \"b\"\nedition = \"2024\"\n");
        write(&root, "crates/b/derive/Cargo.toml", "[package]\nname = \"b-derive\"\n");

        assert_eq!(update(&root, &["crates/a"]).unwrap(), "[workspace]\nresolver = \"2\"\nmembers = [\n    \"crates/a\",\n]\n");
        assert_eq!(update(&root, &["crates/a", "crates/b"]).unwrap(), "[workspace]\nresolver = \"3\"\nmembers = [\n    \"crates/a\",\n    \"crates/b\",\n]\n");

        // Only the list of the members is Yarn's
        write(&root, "Cargo.toml", "# Kept\n[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"crates/c\"]\n\n[workspace.lints.rust]\nunused = \"warn\"\n");

        assert_eq!(update(&root, &["crates/a", "crates/b", "crates/b/derive"]).unwrap(), "# Kept\n[workspace]\nmembers = [\n    \"crates/a\",\n    \"crates/b\",\n    \"crates/b/derive\",\n]\nexclude = [\"crates/c\"]\n\n[workspace.lints.rust]\nunused = \"warn\"\n");

        // ... which is left alone when it's the one Yarn writes
        write(&root, "Cargo.toml", "[workspace]\nmembers = [\"crates/a\", \"crates/b\"]\n");
        assert_eq!(update(&root, &["crates/a", "crates/b"]), None);
    }

    #[test]
    fn test_guess_crate_name() {
        let root
            = Path::temp_dir().unwrap();

        let guess = |text: &str| {
            write(&root, "crates/folder/Cargo.toml", text);
            guess_crate_name(&root, &Path::from_file_string("crates/folder").unwrap())
        };

        assert_eq!(guess("[package]\nname = \"foo\"\n???\n"), "foo");
        assert_eq!(guess("[package]\n  name='foo' # comment\n???\n"), "foo");
        assert_eq!(guess("[package]\n???\n"), "folder");
        assert_eq!(guess("[lib]\nname = \"lib\"\n[package]\nname = \"foo\"\n???\n"), "foo");
        assert_eq!(guess("[package]\nversion = \"1\"\n[[bin]]\nname = \"bin\"\n???\n"), "folder");
    }
}
