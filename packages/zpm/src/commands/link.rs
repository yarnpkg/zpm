use clipanion::cli;
use zpm_parsers::{Document, JsonDocument, Value};
use zpm_primitives::Ident;
use zpm_utils::{CrossVolumeError, Path, ToFileString};

use crate::{
    error::Error,
    project::{Project, Workspace, MANIFEST_NAME},
};

/// Link another project into the current project
///
/// This command adds `portal:` resolutions to the current project's top-level manifest, making packages from another local project resolve to their
/// local files.
///
/// This is useful when developing packages that depend on each other: you can link them
/// together to test your changes without having to publish them first.
///
/// If the `--all` flag is set, Yarn will link all workspaces from the target project
/// to the current one. By default, private workspaces will be skipped, but this can
/// be toggled using the `--private` flag.
///
/// If the `--relative` flag is set, the paths will be stored as relative paths rather
/// than absolute paths.
///
/// ## Examples
///
/// Register one or more remote workspaces for use in the current project
///
/// `yarn link ~/ts-loader ~/jest`
///
/// Register all workspaces from a remote project for use in the current project
///
/// `yarn link ~/jest --all`
///
#[cli::command]
#[cli::path("link")]
#[cli::category("Dependency management")]
pub struct Link {
    /// Link all workspaces from the target project to the current one
    #[cli::option("-A,--all", default = false)]
    all: bool,

    /// Also link private workspaces
    #[cli::option("-p,--private", default = false)]
    private: bool,

    /// Use relative paths instead of absolute paths
    #[cli::option("-r,--relative", default = false)]
    relative: bool,

    /// Paths to the projects or workspaces to link
    destinations: Vec<Path>,
}

impl Link {
    pub async fn execute(&self) -> Result<(), Error> {
        let project = Project::new(None).await?;

        let root_workspace
            = project.root_workspace();
        let root_path
            = &root_workspace.path;

        let manifest_path
            = root_path.with_join_str(MANIFEST_NAME);
        let manifest_content
            = manifest_path.fs_read_prealloc()?;
        let mut document
            = JsonDocument::new(manifest_content)?;

        // Destinations are canonicalized, so the root must be as well for the
        // two to be comparable: the cwd may go through symlinks or, on Windows,
        // use 8.3 short names (`C:\Users\RUNNER~1`).
        let canonical_root_path
            = root_path.fs_canonicalize()?;
        let root_path
            = &canonical_root_path;

        for destination in &self.destinations {
            let canonical_destination
                = destination.fs_canonicalize()?;

            // Prevent linking a project to itself
            if root_path.contains(&canonical_destination) || canonical_destination.contains(root_path) {
                return Err(Error::CannotLinkToSelf);
            }

            let target_workspace
                = Workspace::from_root_path(&canonical_destination)?;

            if self.all {
                let child_workspaces
                    = target_workspace.workspaces().await?;

                if let Some(name) = target_workspace.package_json().and_then(|manifest| manifest.name.as_ref()) {
                    if self.private || !target_workspace.package_json().and_then(|manifest| manifest.private).unwrap_or(false) {
                        self.add_resolution(&mut document, name, &canonical_destination, root_path)?;
                    }
                }

                for workspace in child_workspaces {
                    if !self.private && workspace.package_json().and_then(|manifest| manifest.private).unwrap_or(false) {
                        continue;
                    }

                    let Some(_) = workspace.package_json().and_then(|manifest| manifest.name.as_ref()) else {
                        continue;
                    };

                    self.add_resolution(&mut document, &workspace.name, &workspace.path, root_path)?;
                }
            } else {
                let name
                    = target_workspace.package_json().and_then(|manifest| manifest.name.as_ref())
                        .ok_or_else(|| Error::LinkedPackageMissingName(canonical_destination.clone()))?;

                self.add_resolution(&mut document, name, &canonical_destination, root_path)?;
            }
        }

        manifest_path.fs_change(&document.input, false)?;

        Ok(())
    }

    fn add_resolution(&self, document: &mut JsonDocument, name: &Ident, workspace_path: &Path, root_path: &Path) -> Result<(), Error> {
        // Portals are resolved within the portable namespace, where a
        // relative path can lead to another volume (`../../D:/foo`)
        let portal_path = if self.relative {
            workspace_path.relative_to(root_path)
                .unwrap_or_else(CrossVolumeError::into_portable_relative)
        } else {
            workspace_path.clone()
        };

        // Manifests are shared with the other Yarn versions, which only
        // understand the portable form of Windows paths (`/C:/foo`, not
        // `C:/foo` which they'd take for a relative path)
        let portal_url = format!("portal:{}", portal_path.as_str());

        document.set_path(
            &zpm_parsers::Path::from_segments(vec!["resolutions".to_string(), name.to_file_string()]),
            Value::String(portal_url),
        )?;

        Ok(())
    }
}
