use clipanion::cli;
use zpm_macro_enum::zpm_enum;
use zpm_parsers::{Document, JsonDocument, Value};
use zpm_primitives::IdentGlob;
use zpm_utils::{ExplicitPath, ToFileString};

use crate::{
    error::Error,
    project::{Project, Workspace, MANIFEST_NAME},
};

#[zpm_enum]
#[derive(Debug)]
#[derive_variants(Debug)]
pub enum UnlinkTarget {
    #[pattern(r"(?<path>.*)")]
    Path {
        path: ExplicitPath,
    },

    #[pattern(r"(?<pattern>.*)")]
    Glob {
        pattern: IdentGlob,
    },
}

/// Remove local links from the current project
///
/// This command removes `portal:` resolutions from the top-level manifest. It is the counterpart to `yarn link`.
///
/// If the `--all` flag is used without any arguments, Yarn will remove all
/// resolutions that use the `portal:` protocol.
///
/// If the `--all` flag is used with a path argument, Yarn will unlink all
/// workspaces from the specified project.
///
/// Otherwise, you can specify package names (with glob support) or paths to
/// individual packages to unlink specific resolutions.
///
/// ## Examples
///
/// Unregister a remote workspace in the current project
///
/// `yarn unlink ~/ts-loader`
///
/// Unregister all workspaces from a remote project in the current project
///
/// `yarn unlink ~/jest --all`
///
/// Unregister all previously linked workspaces
///
/// `yarn unlink --all`
///
/// Unregister all workspaces matching a glob
///
/// `yarn unlink '@babel/*' 'pkg-{a,b}'`
///
#[cli::command]
#[cli::path("unlink")]
#[cli::category("Dependency management")]
pub struct Unlink {
    /// Unlink all portal resolutions, or all workspaces from the target project
    #[cli::option("-A,--all", default = false)]
    all: bool,

    /// Paths, package names, or package glob patterns to unlink
    targets: Vec<UnlinkTarget>,
}

impl Unlink {
    pub async fn execute(&self) -> Result<(), Error> {
        let project
            = Project::new(None).await?;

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

        let mut to_unlink
            = Vec::new();

        if self.targets.is_empty() {
            if self.all {
                for (selector, range) in project.root_manifest().resolutions.iter() {
                    if matches!(range, Some(zpm_primitives::Range::Portal(_))) {
                        to_unlink.push(selector.target_ident().clone());
                    }
                }
            }
        } else {
            for target in &self.targets {
                match target {
                    UnlinkTarget::Path(explicit_path) => {
                        let canonical_path
                            = explicit_path.path.raw_path.path.fs_canonicalize()?;

                        if self.all {
                            let target_workspace
                                = Workspace::from_root_path(&canonical_path)?;
                            let child_workspaces
                                = target_workspace.workspaces().await?;

                            // Add root workspace's name if it has one
                            if let Some(name) = target_workspace.package_json().and_then(|manifest| manifest.name.as_ref()) {
                                to_unlink.push(name.clone());
                            }

                            for workspace in child_workspaces {
                                if let Some(name) = workspace.package_json().and_then(|manifest| manifest.name.as_ref()) {
                                    to_unlink.push(name.clone());
                                }
                            }
                        } else {
                            let target_workspace
                                = Workspace::from_root_path(&canonical_path)?;

                            if let Some(name) = target_workspace.package_json().and_then(|manifest| manifest.name.as_ref()) {
                                to_unlink.push(name.clone());
                            }
                        }
                    }
                    UnlinkTarget::Glob(glob) => {
                        for (selector, range) in project.root_manifest().resolutions.iter() {
                            if matches!(range, Some(zpm_primitives::Range::Portal(_))) {
                                let ident
                                    = selector.target_ident();

                                if glob.pattern.check(ident) {
                                    to_unlink.push(ident.clone());
                                }
                            }
                        }
                    }
                }
            }
        }

        for ident in &to_unlink {
            document.set_path(
                &zpm_parsers::Path::from_segments(vec!["resolutions".to_string(), ident.to_file_string()]),
                Value::Undefined,
            )?;
        }

        manifest_path.fs_change(&document.input, false)?;

        Ok(())
    }
}
