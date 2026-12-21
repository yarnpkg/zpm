use clipanion::cli;
use zpm_primitives::Ident;

use crate::{
    error::Error,
    project::{Project, RunInstallOptions},
};

/// Install a focused set of workspaces
///
/// This command runs an install as if the specified workspaces, and the workspaces they depend on, were the only workspaces in the project. If no
/// workspace is listed, Yarn focuses the active workspace. Workspaces are selected by name; the command fails if one of the names isn't a
/// workspace of the project.
///
/// This command has limited impact when using zero-installs, since the cache already contains all packages. In that case, the main difference between
/// a full install and a focused install is a few extra lines in the `.pnp.cjs` file, at the cost of additional workflow complexity.
///
/// If the `-A,--all` flag is set, the entire project will be installed. Combine with `--production` to replicate the old `yarn install --production`.
///
/// ## Examples
///
/// Install the active workspace and the workspaces it depends on
///
/// `yarn workspaces focus`
///
/// Install a specific workspace and the workspaces it depends on
///
/// `yarn workspaces focus components`
///
/// Install all workspaces without their development dependencies
///
/// `yarn workspaces focus -A --production`
///
#[cli::command]
#[cli::path("workspaces", "focus")]
#[cli::category("Workspace commands")]
pub struct WorkspacesFocus {
    /// Install all workspaces in the project
    #[cli::option("-A,--all", default = false)]
    all: bool,

    /// Exclude development dependencies from the focused install
    #[cli::option("--production", default = false)]
    production: bool,

    /// Format the output as an NDJSON stream
    #[cli::option("--json", default = false)]
    json: bool,

    /// Workspaces to include in the focused install
    workspaces: Vec<Ident>,
}

impl WorkspacesFocus {
    pub async fn execute(&self) -> Result<(), Error> {
        let mut project
            = Project::new(None).await?;

        let roots = if self.all {
            project.workspaces.iter()
                .map(|workspace| workspace.name.clone())
                .collect::<Vec<_>>()
        } else if self.workspaces.is_empty() {
            vec![project.active_workspace()?.name.clone()]
        } else {
            // Each name must be one of the project's workspaces; otherwise
            // we'd focus on less than what was asked for (possibly nothing)
            self.workspaces.iter()
                .map(|name| project.workspace_by_ident(name).map(|workspace| workspace.name.clone()))
                .collect::<Result<Vec<_>, _>>()?
        };

        let focused_workspaces
            = project.workspace_dependency_closure(roots, !self.production)?;

        project.run_install(RunInstallOptions {
            prune_dev_dependencies: self.production,
            roots: Some(focused_workspaces),
            ..Default::default()
        }).await?;

        Ok(())
    }
}
