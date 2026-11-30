mod helpers;
mod runner;

pub mod history;
pub mod list;
pub mod push;
pub mod run;
mod run_buffered;
mod run_errors_only;
mod run_interlaced;
mod run_silent_dependencies;
pub mod stats;
pub mod stop;
pub mod ui;

use zpm_tasks::TaskName;

use crate::project::Project;

/// Whether the active workspace has a task with this name: declared in its
/// own taskfile, inherited from the root `@defaultTask` defaults, or included
/// from another taskfile. This is the lookup `yarn tasks run` selects its
/// targets with, so that `yarn run` falls back to the same tasks.
pub fn task_exists(project: &Project, task_name: &str) -> bool {
    let Ok(task_name) = TaskName::new(task_name) else {
        return false;
    };

    let Ok(workspace) = project.active_workspace() else {
        return false;
    };

    let defaults
        = project.workspace_task_defaults();

    project.find_workspace_task(workspace, &task_name, &defaults).is_some()
}
