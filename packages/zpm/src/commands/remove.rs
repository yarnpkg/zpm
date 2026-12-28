use clipanion::cli;
use wax::Glob;
use zpm_primitives::Ident;
use zpm_utils::ToFileString;

use crate::{
    error::Error,
    manifest_update::ManifestUpdate,
    project::{InstallMode, Project, RunInstallOptions},
};

/// Remove dependencies from the project
///
/// This command removes the packages matching the specified names or glob patterns from the current workspace, then runs an install. If the install
/// fails before the lockfile is updated, the manifests are restored to what they were before the command.
///
/// If the `--mode=<mode>` option is set, Yarn will change which artifacts are generated. The modes currently supported are:
///
/// - `skip-build` will not run the build scripts at all. Note that this is different from setting `enableScripts` to false because the latter will
///   disable build scripts, and thus affect the content of the artifacts generated on disk, whereas the former will just disable the build step but
///   not the scripts themselves, which just won't run.
///
/// - `update-lockfile` will skip the link step altogether, and only fetch packages that are missing from the lockfile (or that have no associated
///   checksums). This mode is typically used by tools like Renovate or Dependabot to keep a lockfile up-to-date without incurring the full install
///   cost.
///
/// This command accepts glob patterns as arguments. Make sure to escape the patterns, to prevent your own shell from trying to expand them.
///
/// The workspaces that are crates (those of the islands using the `cargo` linker) get the dependencies removed from their `Cargo.toml`.
///
/// ## Examples
///
/// Remove a dependency from the current project
///
/// `yarn remove lodash`
///
/// Remove a dependency from all workspaces at once
///
/// `yarn remove lodash --all`
///
/// Remove all dependencies starting with `eslint-`
///
/// `yarn remove 'eslint-*'`
///
/// Remove all dependencies with the `@babel` scope
///
/// `yarn remove '@babel/*'`
///
#[cli::command]
#[cli::path("remove")]
#[cli::category("Dependency management")]
pub struct Remove {
    /// Remove matching dependencies from all workspaces in the project
    #[cli::option("-A,--all", default = false)]
    all: bool,

    /// Select which install artifacts Yarn should generate
    #[cli::option("--mode")]
    mode: Option<InstallMode>,

    // ---

    /// Package names or glob patterns to remove
    identifiers: Vec<Ident>,
}

impl Remove {
    pub async fn execute(&self) -> Result<(), Error> {
        let project
            = Project::new(None).await?;

        let globs = self.identifiers.iter()
            .map(|ident| Glob::new(ident.as_str()).map_err(|_| Error::InvalidIdent(ident.to_file_string())))
            .collect::<Result<Vec<_>, _>>()?;

        let patterns = globs.iter()
            .collect::<Vec<_>>();

        let mut manifest_update
            = ManifestUpdate::new();

        if self.all {
            for workspace in &project.workspaces {
                workspace.manifest.remove_dependencies(&project, workspace, &patterns, &mut manifest_update)?;
            }
        } else {
            let workspace
                = project.active_workspace()?;

            workspace.manifest.remove_dependencies(&project, workspace, &patterns, &mut manifest_update)?;
        }

        let mut project
            = Project::new(None).await?;

        manifest_update.install(&mut project, RunInstallOptions {
            mode: self.mode,
            ..Default::default()
        }).await?;

        Ok(())
    }
}
