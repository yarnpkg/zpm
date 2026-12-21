//! The task that talks to the daemon on behalf of the terminal UI. Cursive
//! runs its own event loop on a thread of its own; the requests of the UI
//! come in through a channel, and what the daemon says goes back to the UI as
//! callbacks run on its thread, in the order the daemon said it.

use cursive::{CbSink, Cursive};
use tokio::sync::mpsc;

use crate::daemon::{
    ContextualTaskId,
    DaemonClient,
    DaemonNotification,
    TaskEvent,
    TaskEventState,
    TaskSubscription,
};

use super::controller;
use super::model::Tone;
use super::now_ms;

pub enum Command {
    Run {
        workspace: String,
        task_name: String,
    },

    StopPersistent {
        workspace: String,
        task_name: String,
    },

    CancelContexts {
        task_name: String,
        context_ids: Vec<String>,
    },

    FetchOutput(ContextualTaskId),

    RefreshHistory,

    Quit,
}

pub type CommandSender = mpsc::UnboundedSender<Command>;

fn post(cb_sink: &CbSink, f: impl FnOnce(&mut Cursive) + Send + 'static) {
    let _ = cb_sink.send(Box::new(f));
}

fn message(cb_sink: &CbSink, tone: Tone, text: String) {
    post(cb_sink, move |siv| {
        controller::with_model(siv, |model| model.set_message(tone, text, now_ms()));
    });
}

pub async fn run_bridge(mut client: DaemonClient, mut commands: mpsc::UnboundedReceiver<Command>, cb_sink: CbSink) {
    loop {
        tokio::select! {
            command = commands.recv() => {
                match command {
                    None | Some(Command::Quit) => break,
                    Some(command) => handle_command(&mut client, command, &cb_sink).await,
                }
            },

            notification = client.recv_notification() => {
                match notification {
                    Ok(notification) => handle_notification(notification, &cb_sink),

                    Err(_) => {
                        post(&cb_sink, |siv| controller::disconnected(siv, "the daemon stopped".to_string()));

                        // Nothing more will come; wait for the UI to close
                        while let Some(command) = commands.recv().await {
                            if matches!(command, Command::Quit) {
                                break;
                            }
                        }

                        break;
                    },
                }
            },
        }
    }

    client.close();
}

async fn handle_command(client: &mut DaemonClient, command: Command, cb_sink: &CbSink) {
    match command {
        Command::Run { workspace, task_name } => {
            let subscription = TaskSubscription {
                name: task_name.clone(),
                args: vec![],
                workspace: None,
            };

            let context_id
                = uuid::Uuid::new_v4().to_string();

            match client.push_tasks(vec![subscription], None, Some(workspace), Some(context_id)).await {
                Ok(result) => {
                    let attached: Vec<ContextualTaskId>
                        = result.attached_persistent.iter().map(|entry| entry.task_id.clone()).collect();

                    let targets
                        = result.task_ids;

                    let is_attached
                        = !attached.is_empty();

                    post(cb_sink, move |siv| {
                        controller::with_model(siv, |model| {
                            // Show the targets as queued right away; the
                            // history then tells about their dependencies
                            for task_id in targets.into_iter().filter(|task_id| !attached.contains(task_id)) {
                                model.push_event(TaskEvent {date: now_ms(), contextual_task_id: task_id, state: TaskEventState::Scheduled});
                            }

                            let text = if is_attached {
                                format!("{} is already running", task_name)
                            } else {
                                format!("Started {}", task_name)
                            };

                            model.set_message(Tone::Info, text, now_ms());
                        });
                    });

                    refresh_history(client, cb_sink).await;
                },

                Err(error) => {
                    message(cb_sink, Tone::Danger, error.to_string());
                },
            }
        },

        Command::StopPersistent { workspace, task_name } => {
            match client.stop_task(&task_name, Some(workspace)).await {
                Ok((true, _)) => message(cb_sink, Tone::Success, format!("Stopped {}", task_name)),
                Ok((false, error)) => message(cb_sink, Tone::Danger, error.unwrap_or_else(|| format!("Couldn't stop {}", task_name))),
                Err(error) => message(cb_sink, Tone::Danger, error.to_string()),
            }
        },

        Command::CancelContexts { task_name, context_ids } => {
            for context_id in context_ids {
                if let Err(error) = client.cancel_context(&context_id).await {
                    message(cb_sink, Tone::Danger, error.to_string());
                    return;
                }
            }

            message(cb_sink, Tone::Success, format!("Cancelled {}", task_name));
        },

        Command::FetchOutput(task_id) => {
            if let Ok(lines) = client.get_task_output(&task_id).await {
                post(cb_sink, move |siv| controller::output_fetched(siv, task_id, lines));
            }
        },

        Command::RefreshHistory => {
            refresh_history(client, cb_sink).await;
        },

        Command::Quit => {},
    }
}

/// The daemon doesn't notify when tasks get scheduled, only when they start;
/// the history tells which ones are queued. Replacing the events with the
/// history is safe: what the daemon notified before answering is in it, and
/// what it notifies afterwards comes after.
async fn refresh_history(client: &mut DaemonClient, cb_sink: &CbSink) {
    if let Ok(events) = client.get_task_history().await {
        post(cb_sink, move |siv| {
            controller::with_model(siv, |model| model.set_events(events));
        });
    }
}

fn handle_notification(notification: DaemonNotification, cb_sink: &CbSink) {
    let event = |task_id: ContextualTaskId, state: TaskEventState| {
        TaskEvent {date: now_ms(), contextual_task_id: task_id, state}
    };

    match notification {
        DaemonNotification::TaskOutputLine { task_id, line, index, .. } => {
            post(cb_sink, move |siv| controller::output_line(siv, task_id, index, line));
        },

        DaemonNotification::TaskStarted { task_id } => {
            // Notifications don't carry the pid; the model tells persistent
            // tasks apart from the declared tasks
            post(cb_sink, move |siv| controller::task_started(siv, event(task_id, TaskEventState::Started {pid: 0})));
        },

        DaemonNotification::TaskWarmUpComplete { task_id } => {
            post(cb_sink, move |siv| controller::push_event(siv, event(task_id, TaskEventState::Live {pid: 0})));
        },

        DaemonNotification::TaskCompleted { task_id, exit_code, signal } => {
            let state = if exit_code == 0 {
                TaskEventState::Completed
            } else {
                TaskEventState::Failed {exit_code: Some(exit_code), signal}
            };

            post(cb_sink, move |siv| controller::push_event(siv, event(task_id, state)));
        },

        DaemonNotification::TaskCancelled { task_id } => {
            post(cb_sink, move |siv| controller::push_event(siv, event(task_id, TaskEventState::Cancelled)));
        },

        DaemonNotification::DeclaredTasksChanged { tasks, errors } => {
            post(cb_sink, move |siv| { controller::with_model(siv, |model| model.set_tasks(tasks, errors)); });
        },

        DaemonNotification::FileChanged { .. } => {},
    }
}
