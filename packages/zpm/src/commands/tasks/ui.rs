use std::process::ExitStatus;

use clipanion::cli;

use crate::daemon::DaemonClient;
use crate::error::Error;
use crate::project::Project;
use crate::tasks_ui::{self, InitialState};

/// Open the task interface in the terminal
///
/// This command opens an interactive interface listing the tasks declared in the project, grouped by workspace. Selecting a task shows the output
/// of its latest run as it streams, wherever the run was started from: this interface, the web panel opened by `yarn daemon`, or
/// `yarn tasks run`.
///
/// Tasks can be run, stopped, and restarted from the interface; the runs of a task can be browsed with `[` and `]`, and `h` lists the recent
/// runs of all the tasks. Press `?` for the list of keys.
///
/// Closing the interface doesn't stop the tasks it started; they keep running in the daemon.
///
/// Set the `NO_COLOR` environment variable to use the colors of the terminal instead of the Yarn theme.
///
/// ## Examples
///
/// Open the task interface of the project
///
/// `yarn tasks ui`
///
#[cli::command]
#[cli::path("tasks", "ui")]
#[cli::category("Task management commands")]
pub struct TaskUi {
}

impl TaskUi {
    pub async fn execute(&self) -> Result<ExitStatus, Error> {
        if !std::io::IsTerminal::is_terminal(&std::io::stdout()) || !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            return Err(Error::TasksUiRequiresTerminal);
        }

        let project
            = Project::new(None).await?;

        let mut client
            = DaemonClient::connect(&project.project_cwd).await?;

        // Watch before reading anything, so that nothing that happens in
        // between gets lost
        client.watch_tasks(true).await?;

        let meta
            = client.get_meta().await?;

        let (tasks, taskfile_errors)
            = client.list_declared_tasks().await?;

        let events
            = client.get_task_history().await?;

        tasks_ui::run(client, InitialState {meta, tasks, taskfile_errors, events}).await?;

        Ok(super::runner::exit_status_from_code(0))
    }
}
