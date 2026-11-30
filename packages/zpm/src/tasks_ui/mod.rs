//! A terminal UI for the tasks of the project, built with cursive, which
//! connects to the daemon like the web panel does: it lists the declared
//! tasks, streams the output of their runs (whether they were started from
//! here, from the web panel, or by `yarn tasks run`), and runs, stops, or
//! restarts them.

mod bridge;
mod controller;
mod model;
mod theme;
mod views;

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc;

use crate::daemon::{DaemonClient, DaemonMeta, DeclaredTaskInfo, TaskEvent, TaskfileError};
use crate::error::Error;

use self::bridge::Command;
use self::model::Model;
use self::theme::Colors;

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}

pub struct InitialState {
    pub meta: DaemonMeta,
    pub tasks: Vec<DeclaredTaskInfo>,
    pub taskfile_errors: Vec<TaskfileError>,
    pub events: Vec<TaskEvent>,
}

/// Runs the UI until it's closed. The client must already watch the tasks
/// (with their output), so that nothing happens unseen between the moment
/// the initial state was read and the moment the UI starts.
pub async fn run(client: DaemonClient, initial: InitialState) -> Result<(), Error> {
    let colors
        = Colors::detect();

    let mut model
        = Model::new(initial.meta.cwd, initial.meta.version);

    model.set_tasks(initial.tasks, initial.taskfile_errors);
    model.set_events(initial.events);

    let model
        = Arc::new(Mutex::new(model));

    let (commands_tx, commands_rx)
        = mpsc::unbounded_channel();

    // Cursive isn't Send; it must be gone before anything gets awaited
    let (bridge, result) = {
        let mut siv
            = cursive::crossterm();

        siv.set_theme(colors.theme());
        siv.set_fps(4);

        controller::install(&mut siv, model, commands_tx.clone(), colors);

        let bridge
            = tokio::spawn(bridge::run_bridge(client, commands_rx, siv.cb_sink().clone()));

        let result
            = tokio::task::block_in_place(|| siv.try_run())
                .map_err(|error| error.to_string());

        (bridge, result)
    };

    let _ = commands_tx.send(Command::Quit);
    let _ = bridge.await;

    result.map_err(Error::TasksUiFailed)
}
