//! Which workspaces a branch releases: the bumps it defers to `yarn version
//! apply`, the ones it declines, and the versions it changed itself.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use zpm_parsers::JsonDocument;
use zpm_primitives::Ident;
use zpm_semver::Version;
use zpm_utils::{Path, ToFileString};

use crate::{
    error::Error,
    git_utils::fetch_changed_workspaces,
    manifest::helpers::parse_manifest_from_bytes,
    project::{Project, Workspace, MANIFEST_NAME},
    versioning::{ReleaseStrategy, VersioningFile},
};

use super::{git_show, packages::UpdateKind};

/// What a branch decided for a workspace. The variants are ordered the way
/// the report lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReleaseDecision {
    /// A bump is recorded, for `yarn version apply` to apply
    Release,

    /// The branch changed the version itself
    Bumped,

    /// The workspace changed, and nothing says whether it must be released
    Undecided,

    /// The branch recorded that the workspace doesn't need a release
    Declined,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRelease {
    pub name: String,

    /// The folder of the workspace, relative to the project
    pub path: String,

    pub decision: ReleaseDecision,

    /// The strategy recorded for the release (`patch`, `minor`, an exact
    /// version, ...)
    pub strategy: Option<String>,

    /// The version the workspace had on the base
    pub previous_version: Option<String>,

    pub current_version: Option<String>,

    /// The version the workspace will be released as
    pub next_version: Option<String>,

    /// How far the released version is from the one it replaces
    pub kind: Option<UpdateKind>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseChanges {
    pub workspaces: Vec<WorkspaceRelease>,

    /// The files the branch records its decisions in, relative to the
    /// project
    pub versioning_files: Vec<String>,
}

impl ReleaseChanges {
    pub fn count(&self, decision: ReleaseDecision) -> usize {
        self.workspaces.iter()
            .filter(|workspace| workspace.decision == decision)
            .count()
    }
}

fn workspace_path(workspace: &Workspace) -> String {
    match workspace.rel_path.is_empty() {
        true => ".".to_string(),
        false => workspace.rel_path.to_file_string(),
    }
}

/// The version a workspace had on the base ref, if it had one.
async fn fetch_base_version(project: &Project, base: &str, workspace: &Workspace) -> Result<Option<Version>, Error> {
    let manifest_rel_path
        = workspace.rel_path.with_join_str(MANIFEST_NAME);

    let Some(content) = git_show(project, base, manifest_rel_path.as_str()).await? else {
        return Ok(None);
    };

    let version
        = parse_manifest_from_bytes(content.as_bytes()).ok()
            .and_then(|manifest| manifest.remote.version);

    Ok(version)
}

/// Reads the versioning files of the branch. Each workspace keeps the
/// strategy that leads to its highest version, as `yarn version apply` does.
fn read_versioning_files(project: &Project, versioning_files: &[Path]) -> (BTreeMap<Ident, (ReleaseStrategy, Version)>, BTreeSet<Ident>) {
    let mut releases: BTreeMap<Ident, (ReleaseStrategy, Version)>
        = BTreeMap::new();
    let mut declined
        = BTreeSet::new();

    for path in versioning_files {
        let Ok(content) = path.fs_read_text() else {
            continue;
        };

        let Ok(data) = JsonDocument::hydrate_from_str::<VersioningFile>(&content) else {
            continue;
        };

        for (ident, strategy) in data.releases {
            let Some(workspace) = project.try_package_workspace_by_ident(&ident) else {
                continue;
            };

            let Some(current_version) = workspace.version() else {
                continue;
            };

            let next_version
                = strategy.apply(current_version, None);

            let is_highest
                = releases.get(&ident)
                    .is_none_or(|(_, version)| version < &next_version);

            if is_highest {
                releases.insert(ident, (strategy, next_version));
            }
        }

        declined.extend(data.declined);
    }

    // A release recorded in a file wins over a decline recorded in another
    declined.retain(|ident| !releases.contains_key(ident));

    (releases, declined)
}

pub async fn collect_releases(project: &Project, base: &str, changed_files: &BTreeSet<Path>) -> Result<ReleaseChanges, Error> {
    let versioning_dir
        = project.versioning_path();

    let versioning_files
        = changed_files.iter()
            .filter(|file| versioning_dir.contains(file) && file.extname() == Some(".json") && file.fs_exists())
            .cloned()
            .collect::<Vec<_>>();

    let (releases, declined)
        = read_versioning_files(project, &versioning_files);

    let mut changes = ReleaseChanges {
        workspaces: Vec::new(),
        versioning_files: versioning_files.iter()
            .filter_map(|file| file.relative_to(&project.project_cwd).ok())
            .map(|file| file.to_file_string())
            .collect(),
    };

    let mut reported
        = BTreeSet::new();

    for workspace in &project.workspaces {
        let current_version
            = workspace.version();

        if let Some((strategy, next_version)) = releases.get(&workspace.name) {
            reported.insert(workspace.name.clone());

            changes.workspaces.push(WorkspaceRelease {
                name: workspace.name.as_str().to_string(),
                path: workspace_path(workspace),
                decision: ReleaseDecision::Release,
                strategy: Some(strategy.to_file_string()),
                previous_version: None,
                current_version: current_version.map(|version| version.to_file_string()),
                next_version: Some(next_version.to_file_string()),
                kind: current_version.map(|version| UpdateKind::between(version, next_version)),
            });

            continue;
        }

        if declined.contains(&workspace.name) {
            reported.insert(workspace.name.clone());

            changes.workspaces.push(WorkspaceRelease {
                name: workspace.name.as_str().to_string(),
                path: workspace_path(workspace),
                decision: ReleaseDecision::Declined,
                strategy: None,
                previous_version: None,
                current_version: current_version.map(|version| version.to_file_string()),
                next_version: None,
                kind: None,
            });

            continue;
        }

        // The version of a workspace can only have changed if its manifest did
        let Some(current_version) = current_version else {
            continue;
        };

        if !changed_files.contains(&workspace.manifest_path()) {
            continue;
        }

        let Some(previous_version) = fetch_base_version(project, base, workspace).await? else {
            continue;
        };

        if &previous_version == current_version {
            continue;
        }

        reported.insert(workspace.name.clone());

        changes.workspaces.push(WorkspaceRelease {
            name: workspace.name.as_str().to_string(),
            path: workspace_path(workspace),
            decision: ReleaseDecision::Bumped,
            strategy: None,
            previous_version: Some(previous_version.to_file_string()),
            current_version: Some(current_version.to_file_string()),
            next_version: Some(current_version.to_file_string()),
            kind: Some(UpdateKind::between(&previous_version, current_version)),
        });
    }

    // The workspaces that `yarn version check` would ask a decision for.
    // They only matter to the projects that defer their releases, which we
    // tell from the branch having recorded at least one decision.
    let uses_deferred_versioning
        = !versioning_files.is_empty() || project.config.settings.prefer_deferred_versions.value;

    if uses_deferred_versioning {
        let changed_workspaces
            = fetch_changed_workspaces(project, Some(base)).await?
                .into_iter()
                .filter(|(_, files)| files.iter().any(|file| !versioning_dir.contains(file)))
                .map(|(ident, _)| ident)
                .collect::<BTreeSet<_>>();

        for ident in project.workspaces_with_dependents(&changed_workspaces) {
            if reported.contains(&ident) {
                continue;
            }

            // `yarn version` can't release the crates
            let Some(workspace) = project.try_package_workspace_by_ident(&ident) else {
                continue;
            };

            changes.workspaces.push(WorkspaceRelease {
                name: workspace.name.as_str().to_string(),
                path: workspace_path(workspace),
                decision: ReleaseDecision::Undecided,
                strategy: None,
                previous_version: None,
                current_version: workspace.version().map(|version| version.to_file_string()),
                next_version: None,
                kind: None,
            });
        }
    }

    changes.workspaces.sort_by(|a, b| {
        a.decision.cmp(&b.decision)
            .then_with(|| a.name.cmp(&b.name))
    });

    Ok(changes)
}
