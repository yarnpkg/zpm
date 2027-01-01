//! `yarn import cargo`: turns a Cargo workspace into Yarn workspaces.

use std::collections::BTreeMap;

use clipanion::cli;
use serde_json::{Map, Value, json};
use zpm_config::IslandLinker;
use zpm_parsers::{DataDocument, Value as DocumentValue};
use zpm_primitives::Ident;
use zpm_utils::{Path, ToFileString};

use crate::{
    cargo::{
        lock::{CARGO_LOCK_NAME, read_locked_crates},
        manifest::{CARGO_MANIFEST_NAME, CargoManifests},
        workspace::describe_crates,
    },
    error::Error,
    manifest_update::ManifestUpdate,
    project::{InstallMode, MANIFEST_NAME, Project, RunInstallOptions, WorkspacePatterns},
};

/// The island the crates get when the project doesn't have one for them.
const ISLAND_NAME: &str = "rust";

/// The folders the crates can't be in.
const SKIPPED_FOLDERS: &[&str] = &["node_modules", "target"];

/// Import a Cargo workspace
///
/// The crates of the Cargo workspace at the root of the project become
/// workspaces of the project, installed by a Cargo island:
///
/// - `[workspace].members` → the `workspaces` of the root `package.json`,
///   and `[workspace].exclude` → the same patterns, negated;
/// - a `rust` island with the `cargo` linker in `.yarnrc.yml`, unless the
///   project already has a Cargo island (which gets the crates its patterns
///   don't match);
/// - `Cargo.lock` → the island's entry in `yarn.lock`, which gets the
///   versions Cargo had locked.
///
/// Yarn writes the `members` of the root `Cargo.toml`, and the `Cargo.lock`
/// from its own lockfile, from then on. The root of the project is a
/// package, so it can't be a crate: a crate there must move to a folder of
/// its own first. Nothing is written when Yarn can't install the crates.
///
/// ## Examples
///
/// Import the Cargo workspace of the project
///
/// `yarn import cargo`
///
#[cli::command]
#[cli::path("import", "cargo")]
#[cli::category("Project management")]
pub struct ImportCargo {
}

impl ImportCargo {
    pub async fn execute(&self) -> Result<(), Error> {
        let project = match Project::new(None).await {
            Err(Error::MixedWorkspaceManifests(rel_path)) if rel_path.is_empty() => return Err(Error::RootCrate),
            project => project?,
        };

        let cargo_manifest_path
            = project.project_cwd.with_join_str(CARGO_MANIFEST_NAME);

        let Some(cargo_manifest) = cargo_manifest_path.fs_read_text_if_exists()? else {
            return Err(Error::MissingCargoWorkspace(cargo_manifest_path));
        };

        let document = cargo_manifest.parse::<toml_edit::DocumentMut>()
            .map_err(|err| Error::InvalidCargoManifest(cargo_manifest_path.clone(), err.to_string()))?;

        let patterns = |key: &str| document.get("workspace")
            .and_then(|workspace| workspace.get(key))
            .and_then(|patterns| patterns.as_array())
            .map(|patterns| patterns.iter().filter_map(|pattern| pattern.as_str().map(str::to_string)).collect::<Vec<_>>())
            .unwrap_or_default();

        let imported_patterns = patterns("members").into_iter()
            .chain(patterns("exclude").into_iter().map(|pattern| format!("!{}", pattern)))
            .collect::<Vec<_>>();

        let crates
            = find_crates(&project, &WorkspacePatterns::new(&Path::new(), &imported_patterns)?)?;

        // What the install would refuse is reported before anything gets
        // written
        let idents_by_path = crates.iter()
            .map(|(rel_path, ident)| (rel_path, ident))
            .collect::<BTreeMap<_, _>>();

        let crate_paths
            = crates.keys().cloned().collect::<Vec<_>>();

        let cargo_workspace
            = CargoManifests::new(&project.project_cwd).read_workspace(&crate_paths)?;

        describe_crates(&project.project_cwd, cargo_workspace, &idents_by_path)?;

        let root_manifest_path
            = project.project_cwd.with_join_str(MANIFEST_NAME);

        let mut root_manifest: Map<String, Value>
            = serde_json::from_str(&root_manifest_path.fs_read_text()?)
                .map_err(|err| Error::InvalidResolution(format!("Invalid root package.json: {}", err)))?;

        let workspace_patterns = match root_manifest.entry("workspaces".to_string()).or_insert_with(|| json!([])) {
            Value::Array(patterns) => patterns,
            Value::Object(object) => match object.entry("packages".to_string()).or_insert_with(|| json!([])) {
                Value::Array(patterns) => patterns,
                _ => return Err(Error::InvalidResolution("Unsupported workspaces field".to_string())),
            },
            _ => return Err(Error::InvalidResolution("Unsupported workspaces field".to_string())),
        };

        for pattern in imported_patterns {
            if !workspace_patterns.iter().any(|existing| existing.as_str() == Some(pattern.as_str())) {
                workspace_patterns.push(Value::String(pattern));
            }
        }

        let rc_path
            = project.project_cwd.with_join_str(".yarnrc.yml");

        // Edited in place, as its comments and its formatting matter
        let mut rc_content
            = rc_path.fs_read_text_if_exists()?.unwrap_or_default();

        let existing_island = project.config.settings.unstable_islands.iter()
            .find(|(_, island)| island.linker.value == IslandLinker::Cargo);

        let island_id = match existing_island {
            // A project has a single Cargo island, which must have them all
            Some((island_id, island)) => {
                let missing_names = crates.values()
                    .filter(|ident| !island.workspaces.iter().any(|glob| glob.value.check(ident)))
                    .map(|ident| ident.to_file_string())
                    .collect::<Vec<_>>();

                if !missing_names.is_empty() {
                    let rc: serde_yaml::Value
                        = serde_yaml::from_str(&rc_content)
                            .map_err(|err| Error::InvalidResolution(err.to_string()))?;

                    // The settings may come from another file
                    let island_workspaces = rc.get("unstableIslands")
                        .and_then(|islands| islands.get(island_id.as_str()))
                        .and_then(|island| island.get("workspaces"))
                        .and_then(|workspaces| workspaces.as_sequence())
                        .ok_or_else(|| Error::ImportedIslandNotFound(island_id.clone()))?;

                    let island_workspaces = island_workspaces.iter()
                        .filter_map(|workspace| workspace.as_str())
                        .chain(missing_names.iter().map(|name| name.as_str()))
                        .map(|workspace| DocumentValue::String(workspace.to_string()))
                        .collect::<Vec<_>>();

                    rc_content = DataDocument::update_document_field(
                        &rc_content,
                        zpm_parsers::Path::from_segments(vec!["unstableIslands".to_string(), island_id.clone(), "workspaces".to_string()]),
                        DocumentValue::Array(island_workspaces),
                    )?;

                    println!("Added {} to the workspaces of the {} island", missing_names.join(", "), island_id);
                }

                island_id.clone()
            },

            None => {
                if project.config.settings.unstable_islands.contains_key(ISLAND_NAME) {
                    return Err(Error::ConflictingImportedIsland(ISLAND_NAME.to_string()));
                }

                // Only crates can be in a Cargo island, and a project has a
                // single Cargo workspace
                let island = DocumentValue::Object(vec![
                    ("workspaces".to_string(), DocumentValue::Array(vec![DocumentValue::String("*".to_string())])),
                    ("linker".to_string(), DocumentValue::String("cargo".to_string())),
                ]);

                rc_content = DataDocument::update_document_field(
                    &rc_content,
                    zpm_parsers::Path::from_segments(vec!["unstableIslands".to_string(), ISLAND_NAME.to_string()]),
                    island,
                )?;

                ISLAND_NAME.to_string()
            },
        };

        // Restored if the install shows that the crates can't be resolved
        let mut manifest_update
            = ManifestUpdate::new();

        manifest_update.write(&rc_path, rc_content.as_bytes())?;
        manifest_update.write(&root_manifest_path, format!("{}\n", serde_json::to_string_pretty(&root_manifest).unwrap()).as_bytes())?;

        // The versions Cargo locked go to our lockfile, the only one that
        // matters from now on
        let lock_path
            = project.project_cwd.with_join_str(CARGO_LOCK_NAME);

        let locked_versions = match lock_path.fs_read_text_if_exists()? {
            Some(text) => read_locked_crates(&lock_path, &text)?,
            None => vec![],
        };

        let mut project
            = Project::new(None).await?;

        manifest_update.install(&mut project, RunInstallOptions {
            mode: Some(InstallMode::UpdateLockfile),
            island_enforced_versions: BTreeMap::from([(island_id, locked_versions)]),
            ..Default::default()
        }).await?;

        Ok(())
    }
}

/// The crates the patterns match, by the folder they're in (relative to the
/// root of the project). They must be able to become workspaces: their
/// folder can't be one already, nor can their name.
fn find_crates(project: &Project, patterns: &WorkspacePatterns) -> Result<BTreeMap<Path, Ident>, Error> {
    let manifests
        = CargoManifests::new(&project.project_cwd);

    let mut crates
        = BTreeMap::new();

    let mut queue
        = vec![Path::new()];

    while let Some(rel_path) = queue.pop() {
        let folder
            = project.project_cwd.with_join(&rel_path);

        for entry in folder.fs_read_dir()?.flatten() {
            let file_name = entry.file_name()
                .to_string_lossy()
                .to_string();

            let is_skipped = file_name.starts_with('.')
                || SKIPPED_FOLDERS.contains(&file_name.as_str());

            if is_skipped || !entry.file_type().is_ok_and(|file_type| file_type.is_dir()) {
                continue;
            }

            queue.push(rel_path.with_join_str(&file_name));
        }

        if rel_path.is_empty() || !patterns.is_match(&rel_path) {
            continue;
        }

        let Some(crate_name) = manifests.read_crate_name(&rel_path)? else {
            continue;
        };

        if folder.with_join_str(MANIFEST_NAME).fs_exists() {
            return Err(Error::MixedWorkspaceManifests(rel_path));
        }

        let ident
            = Ident::new(&crate_name);

        // The crates imported before are workspaces already
        if let Some(homonym) = project.workspace_by_ident(&ident).ok().filter(|homonym| homonym.rel_path != rel_path) {
            return Err(Error::DuplicateCrateName(crate_name, homonym.rel_path.clone(), rel_path));
        }

        crates.insert(rel_path, ident);
    }

    Ok(crates)
}
