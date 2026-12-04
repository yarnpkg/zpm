use std::{collections::{BTreeMap, BTreeSet, HashSet}, io::Write, sync::Arc, time::{Duration, SystemTime}};

use base64::Engine;
use tokio::sync::{mpsc, oneshot};
use zpm_primitives::Ident;
use zpm_tasks::{check_attributes, is_persistent_task, parse as parse_taskfile, Task, TaskFile, TaskId, TaskName};
use zpm_utils::{FromFileString, Path, ToFileString};

use super::{
    coordinator_commands::{
        CancelContextResult, CommandSender, CoordinatorCommand, PersistentTaskInfo,
        PushTasksResult, StatsResult, StopTaskResult, TaskCompletionResult,
    },
    coordinator_state::{
        now_ms, ContextualTaskId, CoordinatorState, PersistentDependency, TaskfileWatcher, TransitionEffects,
    },
    executor::ExecutorPool,
    ipc::{daemon_url, AttachedPersistentTask, DaemonNotification, DeclaredTaskInfo, TaskEvent, TaskEventState, TaskSubscription, PERSISTENT_CONTEXT_ID},
    platform,
    scheduler::dependencies,
    server::{bind_to_available_port, bind_to_port, connection::{run_accept_loop, ConnectionContext}},
};
use crate::{
    error::Error,
    project::{Project, Workspace},
};

/// Handles needed to trigger a graceful shutdown from outside.
pub struct DaemonShutdownHandle {
    pub command_tx: CommandSender,
    pub shutdown_notify: Arc<tokio::sync::Notify>,
}

pub async fn start_daemon_inline_with_handle(
    project: Arc<Project>,
    port_tx: oneshot::Sender<u16>,
    handle_tx: oneshot::Sender<DaemonShutdownHandle>,
) -> Result<(), Error> {
    run_daemon_internal(project, None, None, Some(port_tx), Some(handle_tx)).await
}

pub async fn run_daemon(project: Arc<Project>, port: Option<u16>, auth_token: Option<String>) -> Result<(), Error> {
    run_daemon_internal(project, port, auth_token, None, None).await
}

async fn run_daemon_internal(
    project: Arc<Project>,
    fixed_port: Option<u16>,
    auth_token: Option<String>,
    port_tx: Option<oneshot::Sender<u16>>,
    handle_tx: Option<oneshot::Sender<DaemonShutdownHandle>>,
) -> Result<(), Error> {
    let (listener, port) = match fixed_port {
        Some(p) => bind_to_port(p).await?,
        None => bind_to_available_port().await?,
    };
    let daemon_url_str
        = daemon_url(port);

    let is_inline
        = port_tx.is_some();

    // Send port through channel or print to stdout
    if let Some(tx) = port_tx {
        let _ = tx.send(port);
    } else {
        println!("{}", port);
        let _ = std::io::stdout().flush();
    }

    let output_buffer_max_lines
        = project.config.settings.daemon_output_buffer_max_lines.value;
    let max_closed_tasks
        = project.config.settings.daemon_max_closed_tasks.value;
    let default_warmup_period
        = project.config.settings.daemon_default_warmup_period.value;
    let task_concurrency
        = project.config.settings.task_concurrency.value;

    let (command_tx, command_rx)
        = mpsc::unbounded_channel::<CoordinatorCommand>();

    // Shutdown signal: when notified, the accept loop exits cleanly
    let shutdown_notify
        = Arc::new(tokio::sync::Notify::new());

    // Send the shutdown handle to the caller if requested
    if let Some(tx) = handle_tx {
        let _ = tx.send(DaemonShutdownHandle {
            command_tx: command_tx.clone(),
            shutdown_notify: shutdown_notify.clone(),
        });
    }

    // Spawn the coordinator loop
    let project_for_loop
        = project.clone();
    let command_tx_for_executor
        = command_tx.clone();

    // Notify channels: senders go to FileWatcher/TaskfileWatcher (via coordinator loop),
    // receivers go to bridge tasks that forward events as commands
    let (file_notify_tx, file_notify_rx)
        = mpsc::unbounded_channel::<notify::Event>();
    let (taskfile_notify_tx, taskfile_notify_rx)
        = mpsc::unbounded_channel::<notify::Event>();

    let project_cwd_for_loop
        = project.project_cwd.to_file_string();

    // Inline (standalone) daemons are one-shot: they die with the command
    // that started them, so they don't need to hot-reload taskfiles.
    // Registering the watches costs O(workspaces) FSEvents stream restarts,
    // which dominated the startup time on large monorepos.
    let watch_taskfiles
        = !is_inline;

    tokio::spawn(async move {
        run_coordinator_loop(
            project_for_loop,
            command_rx,
            command_tx_for_executor,
            daemon_url_str,
            output_buffer_max_lines,
            max_closed_tasks,
            default_warmup_period,
            task_concurrency,
            file_notify_tx,
            taskfile_notify_tx,
            project_cwd_for_loop,
            watch_taskfiles,
        ).await;
    });

    // Project root watcher
    let project_root
        = project.project_cwd.clone();
    let command_tx_for_watcher
        = command_tx.clone();
    let shutdown_for_watcher
        = shutdown_notify.clone();

    tokio::spawn(async move {
        watch_project_root(project_root, command_tx_for_watcher, shutdown_for_watcher).await;
    });

    // Taskfile watcher — bridge native OS events to coordinator commands
    let command_tx_for_taskfile_watcher
        = command_tx.clone();
    tokio::spawn(async move {
        bridge_notify_events(taskfile_notify_rx, command_tx_for_taskfile_watcher, |event| CoordinatorCommand::NotifyTaskfileEvent { event }).await;
    });

    // File watcher — bridge native OS events to coordinator commands
    let command_tx_for_file_watcher
        = command_tx.clone();
    tokio::spawn(async move {
        bridge_notify_events(file_notify_rx, command_tx_for_file_watcher, |event| CoordinatorCommand::NotifyFileEvent { event }).await;
    });

    // Signal handler
    let command_tx_for_signal
        = command_tx.clone();
    let shutdown_for_signal
        = shutdown_notify.clone();
    tokio::spawn(async move {
        wait_for_shutdown_signal(command_tx_for_signal, shutdown_for_signal).await;
    });

    let ctx = Arc::new(ConnectionContext {
        command_tx,
        auth_token,
        project: project.clone(),
        port,
        shutdown_notify: shutdown_notify.clone(),
    });

    // Run accept loop until shutdown is signaled
    tokio::select! {
        _ = run_accept_loop(listener, ctx) => {}
        _ = shutdown_notify.notified() => {}
    }

    Ok(())
}

async fn run_coordinator_loop(
    project: Arc<Project>,
    mut command_rx: mpsc::UnboundedReceiver<CoordinatorCommand>,
    command_tx: CommandSender,
    daemon_url: String,
    output_buffer_max_lines: usize,
    max_closed_tasks: usize,
    default_warmup_period: Duration,
    task_concurrency: usize,
    file_notify_tx: mpsc::UnboundedSender<notify::Event>,
    taskfile_notify_tx: mpsc::UnboundedSender<notify::Event>,
    project_cwd: String,
    watch_taskfiles: bool,
) {
    let mut state
        = CoordinatorState::new(
            output_buffer_max_lines,
            max_closed_tasks,
            file_notify_tx,
            taskfile_notify_tx,
            std::path::PathBuf::from(project_cwd),
        );

    state.taskfile_watcher.set_enabled(watch_taskfiles);

    if watch_taskfiles {
        initialize_taskfile_watcher(&mut state.taskfile_watcher, &project);
    }

    let mut executor_pool
        = ExecutorPool::new(daemon_url, command_tx.clone());

    while let Some(cmd) = command_rx.recv().await {
        // Commands that can't change task states don't need a scheduling
        // pass; output lines are by far the most frequent commands.
        let needs_scheduling = !matches!(cmd,
            CoordinatorCommand::TaskOutput { .. }
            | CoordinatorCommand::GetTaskOutput { .. }
            | CoordinatorCommand::RegisterPid { .. }
            | CoordinatorCommand::ListPersistentTasks { .. }
            | CoordinatorCommand::GetStats { .. }
            | CoordinatorCommand::GetTaskHistory { .. }
            | CoordinatorCommand::CreateSubscription { .. }
            | CoordinatorCommand::AddTasksToSubscription { .. }
            | CoordinatorCommand::RemoveSubscription { .. }
            | CoordinatorCommand::ListDeclaredTasks { .. }
            | CoordinatorCommand::SubscribeGlobal { .. }
            | CoordinatorCommand::ReadFile { .. }
            | CoordinatorCommand::WatchFile { .. }
            | CoordinatorCommand::NotifyFileEvent { .. }
            | CoordinatorCommand::NotifyTaskfileEvent { .. }
        );

        let should_shutdown = handle_command(
            cmd,
            &mut state,
            &mut executor_pool,
            &project,
            &command_tx,
            default_warmup_period,
        ).await;

        if should_shutdown {
            break;
        }

        if needs_scheduling {
            drain_ready_tasks(&mut state, &mut executor_pool, task_concurrency);
        }
    }
}

/// Run scheduling passes until no more progress is made. A single pass isn't
/// enough when tasks reach a terminal state synchronously (script-less tasks,
/// cancellations): their dependents only become ready on the next pass, and
/// no further command would come in to trigger it.
fn drain_ready_tasks(state: &mut CoordinatorState, executor_pool: &mut ExecutorPool, task_concurrency: usize) {
    loop {
        let closed_before
            = state.closed_tasks_counter;

        process_ready_tasks(state, executor_pool, task_concurrency);

        if state.closed_tasks_counter == closed_before {
            break;
        }
    }
}

/// Broadcast notifications and kill PIDs from transition effects.
fn apply_effects(effects: TransitionEffects, subscriptions: &super::coordinator_state::SubscriptionManager) {
    for notification in effects.notifications {
        subscriptions.broadcast(notification);
    }
    for pid in effects.pids_to_kill {
        platform::kill_process_group(pid);
    }
}

/// Record task events from transition effects into the event history.
///
/// Note: TaskStarted and WarmUpComplete (Live) events are recorded directly
/// in their respective command handlers where the PID is readily available.
fn record_events_from_effects(effects: &TransitionEffects, event_history: &mut super::coordinator_state::EventHistory) {
    let date
        = now_ms();

    for notification in &effects.notifications {
        match notification {
            DaemonNotification::TaskCompleted { task_id, exit_code, signal } => {
                event_history.push(TaskEvent {
                    date,
                    contextual_task_id: task_id.clone(),
                    state: if *exit_code == 0 {
                        TaskEventState::Completed
                    } else {
                        TaskEventState::Failed {
                            exit_code: Some(*exit_code),
                            signal: *signal,
                        }
                    },
                });
            }
            DaemonNotification::TaskCancelled { task_id, .. } => {
                event_history.push(TaskEvent {
                    date,
                    contextual_task_id: task_id.clone(),
                    state: TaskEventState::Cancelled,
                });
            }
            _ => {
                // TaskStarted, TaskWarmUpComplete, and TaskOutputLine are
                // either handled elsewhere or are not state changes.
            }
        }
    }
}

/// Record events and apply effects (broadcast + kill) in one step.
fn dispatch_effects(effects: TransitionEffects, state: &mut CoordinatorState) {
    record_events_from_effects(&effects, &mut state.event_history);
    apply_effects(effects, &state.subscriptions);
}

/// Handle a single command. Returns true if coordinator should shut down.
async fn handle_command(
    cmd: CoordinatorCommand,
    state: &mut CoordinatorState,
    executor_pool: &mut ExecutorPool,
    project: &Project,
    command_tx: &CommandSender,
    default_warmup_period: Duration,
) -> bool {
    match cmd {
        CoordinatorCommand::PushTasks {
            tasks,
            parent_task_id,
            workspace,
            context_id,
            only,
            caller_task_id,
            subscription_id,
            response_tx,
        } => {
            let result = execute_push_tasks(
                &tasks,
                parent_task_id.as_deref(),
                workspace.as_deref(),
                context_id.as_deref(),
                only,
                state,
                project,
            );

            // A task running a nested `yarn tasks run` waits for it; it
            // releases its concurrency slot to the tasks it pushed until the
            // context completes (see `close_task`).
            if let (Some(ctx), Some(caller)) = (context_id.as_ref(), caller_task_id.as_deref()) {
                if let Ok(caller) = ContextualTaskId::from_file_string(caller) {
                    if state.contexts.is_active(ctx) {
                        state.graph.context_callers.insert(ctx.clone(), caller);
                    }
                }
            }

            // Add tasks to subscription BEFORE sending the response to avoid race
            // where TaskStarted is processed before the subscription filter is set
            if let Some(sub_id) = subscription_id {
                state.subscriptions.add_tasks(
                    sub_id,
                    result.task_ids.clone(),
                    result.dependency_ids.clone(),
                );
            }

            let _ = response_tx.send(result);
        }

        CoordinatorCommand::CancelContext { context_id, response_tx } => {
            let effects
                = state.cancel_context(&context_id);
            let cancelled_count
                = effects.notifications.len();

            dispatch_effects(effects, state);

            // Mark spawning tasks for deferred kill (already done inside cancel_context)
            let spawning_ids
                = state.processes.get_spawning_for_context(&context_id);

            let _ = response_tx.send(CancelContextResult {
                cancelled_count: cancelled_count + spawning_ids.len(),
            });
        }

        CoordinatorCommand::StopTask { task_name, workspace, response_tx } => {
            let result
                = handle_stop_task(&task_name, workspace.as_deref(), state, project);
            let _ = response_tx.send(result);
        }

        CoordinatorCommand::RegisterPid { task_id, pid } => {
            // Check if cancelled while spawning
            if let Some(pending_cancel) = state.processes.take_spawning(&task_id) {
                if pending_cancel {
                    platform::kill_process_group(pid);
                    return false;
                }
            }
            state.processes.register_pid(pid, task_id);
        }

        CoordinatorCommand::UnregisterPid { task_id, pid } => {
            state.processes.take_spawning(&task_id);
            state.processes.unregister_pid(pid, &task_id);
        }

        CoordinatorCommand::TaskStarted { task_id, pid } => {
            state.subscriptions.broadcast(DaemonNotification::TaskStarted {
                task_id: task_id.clone(),
            });

            let is_persistent
                = state.graph.is_persistent(&task_id);

            // Record event: persistent tasks enter WarmUp, regular tasks are Started
            // Use pid 0 as fallback when PID is unavailable (shouldn't happen in practice)
            let event_pid
                = pid.unwrap_or(0);

            state.event_history.push(TaskEvent {
                date: now_ms(),
                contextual_task_id: task_id.clone(),
                state: if is_persistent {
                    TaskEventState::WarmUp { pid: event_pid }
                } else {
                    TaskEventState::Started { pid: event_pid }
                },
            });

            // Spawn delayed warm-up command for persistent tasks
            if is_persistent {
                let base_task_id
                    = task_id.task_id.clone();
                let base_task_id_for_timer
                    = base_task_id.clone();
                let tx
                    = command_tx.clone();

                let handle = tokio::spawn(async move {
                    tokio::time::sleep(default_warmup_period).await;
                    let _ = tx.send(CoordinatorCommand::WarmUpComplete {
                        task_id,
                        base_task_id: base_task_id_for_timer,
                    });
                });

                state.persistent.set_warmup_handle(base_task_id, handle.abort_handle());
            }
        }

        CoordinatorCommand::TaskOutput { task_id, line, stream } => {
            let index
                = state.output.append(task_id.clone(), line.clone(), stream.as_str().to_string());

            state.subscriptions.broadcast(DaemonNotification::TaskOutputLine {
                task_id,
                line,
                stream: stream.as_str().to_string(),
                index,
            });
        }

        CoordinatorCommand::TaskCompleted { task_id, result } => {
            executor_pool.mark_completed(&task_id);

            let (exit_code, signal) = match result {
                TaskCompletionResult::Exited(status) => {
                    let code
                        = status.code().unwrap_or(-1);
                    let sig
                        = zpm_utils::exit_status_signal(&status);
                    (code, sig)
                }
                TaskCompletionResult::Error(e) => {
                    eprintln!("Task execution error: {}", e);
                    (1, None)
                }
            };

            let effects
                = state.task_script_finished(&task_id, exit_code, signal);
            dispatch_effects(effects, state);
        }

        CoordinatorCommand::WarmUpComplete { task_id, base_task_id } => {
            // Look up PID before warm_up_complete (which doesn't modify process registry)
            let pid
                = state.processes.get_pid_for_task(&task_id).unwrap_or(0);

            let effects
                = state.warm_up_complete(&task_id, &base_task_id);

            // Record Live event directly here with PID from process registry
            if !effects.notifications.is_empty() {
                state.event_history.push(TaskEvent {
                    date: now_ms(),
                    contextual_task_id: task_id.clone(),
                    state: TaskEventState::Live { pid },
                });
            }

            apply_effects(effects, &state.subscriptions);
        }

        CoordinatorCommand::GetTaskOutput { task_id, response_tx } => {
            let lines
                = state.output.get(&task_id);
            let _ = response_tx.send(lines);
        }

        CoordinatorCommand::ListPersistentTasks { response_tx } => {
            let entries
                = state.persistent.list();

            let infos: Vec<PersistentTaskInfo> = entries
                .into_iter()
                .map(|e| {
                    let process_id
                        = state.processes.get_pid_for_task(&e.contextual_task_id);

                    PersistentTaskInfo {
                        task_id: e.task_id.clone(),
                        contextual_task_id: e.contextual_task_id.clone(),
                        warm_up_complete: e.warm_up_complete,
                        started_at_ms: e.started_at
                            .duration_since(SystemTime::UNIX_EPOCH)
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0),
                        process_id,
                    }
                })
                .collect();

            let _ = response_tx.send(infos);
        }

        CoordinatorCommand::GetStats { response_tx } => {
            let _ = response_tx.send(StatsResult {
                tasks_count: state.graph.tasks_count(),
                prepared_count: state.graph.prepared_count(),
                subtasks_count: state.graph.subtasks_count(),
                output_buffer_count: state.output.buffer_count(),
                closed_tasks_count: state.output.closed_tasks_count(),
                watched_files_count: state.taskfile_watcher.watched_file_count(),
            });
        }

        CoordinatorCommand::GetTaskHistory { response_tx } => {
            let _ = response_tx.send(state.event_history.list());
        }

        CoordinatorCommand::CreateSubscription {
            output_scope,
            status_scope,
            context_id,
            response_tx,
        } => {
            let (id, rx)
                = state.subscriptions.create(output_scope, status_scope, context_id);
            let _ = response_tx.send((id, rx));
        }

        CoordinatorCommand::AddTasksToSubscription {
            subscription_id,
            target_task_ids,
            dependency_task_ids,
        } => {
            state.subscriptions.add_tasks(subscription_id, target_task_ids, dependency_task_ids);
        }

        CoordinatorCommand::RemoveSubscription { subscription_id } => {
            state.subscriptions.remove(subscription_id);
        }

        CoordinatorCommand::NotifyTaskfileEvent { event } => {
            let changed_workspaces
                = state.taskfile_watcher.resolve_changed_workspaces(&event);

            if !changed_workspaces.is_empty() {
                for workspace_ident in &changed_workspaces {
                    reload_taskfile(workspace_ident, state, project);
                }

                let (tasks, errors)
                    = build_declared_tasks_list(project);
                state.subscriptions.broadcast(DaemonNotification::DeclaredTasksChanged {
                    tasks,
                    errors,
                });
            }
        }

        CoordinatorCommand::ListDeclaredTasks { response_tx } => {
            let (tasks, errors)
                = build_declared_tasks_list(project);
            let _ = response_tx.send((tasks, errors));
        }

        CoordinatorCommand::SubscribeGlobal { response_tx } => {
            let _ = response_tx.send(state.subscriptions.subscribe_global());
        }

        CoordinatorCommand::ReadFile { path, project_cwd, response_tx } => {
            let full_path = project_cwd.with_join_str(&path);

            let (Ok(canonical_root), Ok(canonical_file)) = (project_cwd.fs_canonicalize(), full_path.fs_canonicalize()) else {
                let _ = response_tx.send(None);
                return false;
            };

            // Security: validate the resolved path stays under the project root
            if !canonical_root.contains(&canonical_file) {
                let _ = response_tx.send(None);
                return false;
            }

            let result
                = read_file_content(&full_path);

            let _ = response_tx.send(result);
        }

        CoordinatorCommand::WatchFile { path, response_tx } => {
            state.file_watcher.register(&path);
            let _ = response_tx.send(());
        }

        CoordinatorCommand::NotifyFileEvent { event } => {
            for path in state.file_watcher.resolve_event_paths(&event) {
                state.subscriptions.broadcast(DaemonNotification::FileChanged {
                    path,
                });
            }
        }

        CoordinatorCommand::Shutdown { response_tx } => {
            let pids
                = state.processes.get_all_pids();

            // Kill all child processes directly. This ensures cleanup even
            // when the caller cannot await the response (e.g. Drop path of
            // StandaloneDaemonHandle).
            for &pid in &pids {
                platform::kill_process_group(pid);
            }

            let _ = response_tx.send(pids);
            return true;
        }
    }

    false
}

fn process_ready_tasks(state: &mut CoordinatorState, executor_pool: &mut ExecutorPool, task_concurrency: usize) {
    let running: HashSet<_>
        = executor_pool.running_tasks().cloned().collect();

    // Find tasks to cancel (dependencies failed)
    let tasks_to_cancel
        = dependencies::find_tasks_to_fail(&state.graph, &running);

    for task_id in tasks_to_cancel {
        let effects
            = state.cancel_task(&task_id);
        dispatch_effects(effects, state);
    }

    // Find ready tasks
    let ready_ids
        = dependencies::find_ready_tasks(&state.graph, &running, task_concurrency);

    let ready_tasks: Vec<_> = ready_ids
        .into_iter()
        .filter_map(|ctx_task_id| {
            let prepared
                = state.graph.prepared.get(&ctx_task_id)?.clone();
            Some((ctx_task_id, prepared))
        })
        .collect();

    for (task_id, prepared) in ready_tasks {
        // Atomic check - no race possible, we own the state
        if !state.graph.should_spawn_task(&task_id) {
            continue;
        }

        if prepared.script.is_empty() {
            // No script - complete immediately
            let effects
                = state.complete_no_script(&task_id);
            dispatch_effects(effects, state);
        } else {
            // Mark as spawning BEFORE spawn
            state.processes.mark_spawning(task_id.clone());

            // Spawn task
            executor_pool.spawn(task_id, prepared);
        }
    }
}

fn execute_push_tasks(
    tasks: &[TaskSubscription],
    parent_task_id: Option<&str>,
    workspace: Option<&str>,
    context_id: Option<&str>,
    only: bool,
    state: &mut CoordinatorState,
    project: &Project,
) -> PushTasksResult {
    let mut task_ids = vec![];
    let mut dependency_ids = vec![];
    let mut attached_persistent = vec![];

    // Regular (non-persistent) top-level targets are resolved together as a
    // single graph so that a task shared by many targets (e.g. a common
    // `*:build`) is only scheduled once and resolution happens only once.
    let mut batch: Vec<(TaskId, Vec<String>)>
        = vec![];

    let can_batch
        = parent_task_id.is_none() && context_id.is_some() && (tasks.len() > 1 || only);

    let defaults
        = project.workspace_task_defaults();

    // With `--only`, dependencies outside of the workspaces of the pushed
    // targets are ignored, including for persistent targets (which don't go
    // through the batch)
    let only_workspaces: Option<BTreeSet<Ident>> = only.then(|| {
        tasks.iter()
            .filter_map(|task_sub| build_task_id(&task_sub.name, task_sub.workspace.as_deref().or(workspace), project))
            .map(|task_id| task_id.workspace)
            .collect()
    });

    for task_sub in tasks {
        let task_workspace
            = task_sub.workspace.as_deref().or(workspace);

        let task_id
            = build_task_id(&task_sub.name, task_workspace, project);

        if task_sub.workspace.is_some() && task_id.is_none() {
            return PushTasksResult {
                task_ids: vec![],
                dependency_ids: vec![],
                attached_persistent: vec![],
                error: Some(format!("Could not resolve task: {}", task_sub.name)),
            };
        }

        // Check if this is a persistent task, as currently declared on disk
        let is_persistent = task_id
            .as_ref()
            .map(|tid| resolve_is_persistent(project, tid, &defaults))
            .unwrap_or(false);

        // For persistent tasks, try to attach to an already-running instance
        if is_persistent {
            if let Some(attached) = try_attach_persistent(&task_id, state) {
                task_ids.push(attached.task_id.clone());
                attached_persistent.push(attached);
                continue;
            }
        }

        if can_batch && !is_persistent {
            if let Some(tid) = task_id {
                batch.push((tid, task_sub.args.clone()));
                continue;
            }
        }

        let effective_context_id = if is_persistent {
            Some(PERSISTENT_CONTEXT_ID)
        } else {
            context_id
        };

        // For persistent task restarts, clear stale graph state so
        // add_task's dedup check allows the re-add.
        if is_persistent {
            prepare_persistent_restart(&task_id, state);
        }

        match state.graph.add_task(
            project,
            &task_sub.name,
            parent_task_id,
            task_sub.args.clone(),
            task_workspace,
            effective_context_id,
            only_workspaces.as_ref(),
            &mut state.contexts,
        ) {
            Ok((ctx_task_id, resolved_ctx_task_ids, persistent_dependencies)) => {
                record_scheduled_events(&resolved_ctx_task_ids, &mut state.event_history);

                // After add_task, check is_persistent from the prepared task
                // (which was populated by prepare_specific_tasks without extra I/O)
                if is_persistent || state.graph.is_persistent(&ctx_task_id) {
                    if let Some(ref tid) = task_id {
                        state.persistent.register(tid.clone(), ctx_task_id.clone());
                    }
                }

                for resolved_id in &resolved_ctx_task_ids {
                    if *resolved_id != ctx_task_id {
                        dependency_ids.push(resolved_id.clone());
                    }
                }

                task_ids.push(ctx_task_id);

                if let Err(e) = start_persistent_dependencies(persistent_dependencies, only_workspaces.as_ref(), state, project, &mut dependency_ids) {
                    return PushTasksResult {
                        task_ids: vec![],
                        dependency_ids: vec![],
                        attached_persistent: vec![],
                        error: Some(e.to_string()),
                    };
                }
            }
            Err(e) => {
                return PushTasksResult {
                    task_ids: vec![],
                    dependency_ids: vec![],
                    attached_persistent: vec![],
                    error: Some(e.to_string()),
                };
            }
        }
    }

    if !batch.is_empty() {
        let context_id
            = context_id.expect("Batching requires a context id");

        match state.graph.add_tasks_batch(project, &batch, context_id, only, &mut state.contexts) {
            Ok((target_ids, resolved_ctx_task_ids, persistent_dependencies)) => {
                record_scheduled_events(&resolved_ctx_task_ids, &mut state.event_history);

                let target_set: HashSet<&ContextualTaskId>
                    = target_ids.iter().collect();

                for resolved_id in &resolved_ctx_task_ids {
                    if !target_set.contains(resolved_id) {
                        dependency_ids.push(resolved_id.clone());
                    }
                }

                task_ids.extend(target_ids);

                if let Err(e) = start_persistent_dependencies(persistent_dependencies, only_workspaces.as_ref(), state, project, &mut dependency_ids) {
                    return PushTasksResult {
                        task_ids: vec![],
                        dependency_ids: vec![],
                        attached_persistent: vec![],
                        error: Some(e.to_string()),
                    };
                }
            }
            Err(e) => {
                return PushTasksResult {
                    task_ids: vec![],
                    dependency_ids: vec![],
                    attached_persistent: vec![],
                    error: Some(e.to_string()),
                };
            }
        }
    }

    PushTasksResult {
        task_ids,
        dependency_ids,
        attached_persistent,
        error: None,
    }
}

/// Make sure that the persistent tasks a push depends on are running, or
/// about to be. A persistent task is one instance shared by the whole
/// project, whatever needs it: the one already registered is used as is;
/// otherwise the task is started the way running it directly would, in the
/// persistent context, with its own dependencies, and registered so that it
/// can be listed, attached to and stopped. It isn't tied to the run that
/// happened to start it, which it outlives.
///
/// The ids of these tasks, and of what gets scheduled to start them, are
/// added to `dependency_ids` so that the client pushing the tasks sees them.
fn start_persistent_dependencies(
    dependencies: Vec<PersistentDependency>,
    only_workspaces: Option<&BTreeSet<Ident>>,
    state: &mut CoordinatorState,
    project: &Project,
    dependency_ids: &mut Vec<ContextualTaskId>,
) -> Result<(), Error> {
    let mut pending
        = dependencies;

    while let Some(dependency) = pending.pop() {
        if let Some(existing) = state.persistent.get(&dependency.task_id) {
            if !dependency_ids.contains(&existing.contextual_task_id) {
                dependency_ids.push(existing.contextual_task_id.clone());
            }

            continue;
        }

        let task_id
            = dependency.task_id;

        prepare_persistent_restart(&Some(task_id.clone()), state);

        // The persistent tasks it depends on itself come back from its own
        // resolution, and are started the same way
        let (ctx_task_id, resolved_ctx_task_ids, persistent_dependencies) = state.graph.add_task(
            project,
            task_id.task_name.as_str(),
            None,
            vec![],
            Some(&task_id.workspace.to_file_string()),
            Some(PERSISTENT_CONTEXT_ID),
            only_workspaces,
            &mut state.contexts,
        )?;

        state.graph.add_cross_context_prerequisites(&ctx_task_id, dependency.after);

        record_scheduled_events(&resolved_ctx_task_ids, &mut state.event_history);

        state.persistent.register(task_id, ctx_task_id);

        for resolved_id in resolved_ctx_task_ids {
            if !dependency_ids.contains(&resolved_id) {
                dependency_ids.push(resolved_id);
            }
        }

        pending.extend(persistent_dependencies);
    }

    Ok(())
}

/// Try to attach to an already-running persistent task.
/// Returns the attachment info if the task is currently running.
fn try_attach_persistent(
    task_id: &Option<TaskId>,
    state: &CoordinatorState,
) -> Option<AttachedPersistentTask> {
    let tid
        = task_id.as_ref()?;
    let existing
        = state.persistent.get(tid)?;
    let existing_ctx_id
        = existing.contextual_task_id.clone();

    let started_at_ms = existing
        .started_at
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    Some(AttachedPersistentTask {
        task_id: existing_ctx_id,
        started_at_ms,
    })
}

/// Clear stale graph state for a persistent task restart. An instance that
/// finished is forgotten altogether, so that the task gets scheduled anew
/// with what the push resolves rather than with what it last ran with.
fn prepare_persistent_restart(task_id: &Option<TaskId>, state: &mut CoordinatorState) {
    if let Some(tid) = task_id {
        let ctx_tid = ContextualTaskId::new(
            tid.clone(),
            PERSISTENT_CONTEXT_ID.to_string(),
        );

        if state.graph.is_terminal(&ctx_tid) {
            state.graph.evict_closed_task(&ctx_tid);
        } else {
            state.graph.clear_task_state(&ctx_tid);
        }
    }
}

/// Record "scheduled" events for all newly resolved tasks.
fn record_scheduled_events(
    resolved_ids: &[ContextualTaskId],
    event_history: &mut super::coordinator_state::EventHistory,
) {
    let date
        = now_ms();

    for resolved_id in resolved_ids {
        event_history.push(TaskEvent {
            date,
            contextual_task_id: resolved_id.clone(),
            state: TaskEventState::Scheduled,
        });
    }
}

fn handle_stop_task(
    task_name: &str,
    workspace: Option<&str>,
    state: &mut CoordinatorState,
    project: &Project,
) -> StopTaskResult {
    let task_id = match build_task_id(task_name, workspace, project) {
        Some(tid) => tid,
        None => {
            return StopTaskResult {
                success: false,
                error: Some(format!("Could not resolve task: {}", task_name)),
            };
        }
    };

    let contextual_task_id = match state.persistent.get(&task_id) {
        Some(e) => e.contextual_task_id.clone(),
        None => {
            return StopTaskResult {
                success: false,
                error: Some(format!("No running persistent task found: {}", task_name)),
            };
        }
    };

    let effects
        = state.stop_persistent(&task_id, &contextual_task_id);
    dispatch_effects(effects, state);

    StopTaskResult {
        success: true,
        error: None,
    }
}

fn build_task_id(task_name: &str, workspace: Option<&str>, project: &Project) -> Option<TaskId> {
    let task_name
        = TaskName::new(task_name).ok()?;

    let workspace = if let Some(ws_name) = workspace {
        let ident
            = Ident::new(ws_name);
        project.workspace_by_ident(&ident).ok()?.name.clone()
    } else {
        project.active_workspace().ok()?.name.clone()
    };

    Some(TaskId { workspace, task_name })
}

/// Check if a task is persistent, reading its definition from disk like the
/// push that follows will. No need to resolve the whole dependency graph here.
fn resolve_is_persistent(project: &Project, task_id: &TaskId, defaults: &BTreeMap<TaskName, Task>) -> bool {
    let Ok(workspace) = project.workspace_by_ident(&task_id.workspace) else {
        return false;
    };

    project.find_workspace_task(workspace, &task_id.task_name, defaults)
        .is_some_and(|task| is_persistent_task(&task))
}

/// Initialize the taskfile watcher with all workspace taskfiles at daemon startup.
fn initialize_taskfile_watcher(watcher: &mut TaskfileWatcher, project: &Project) {
    for workspace in &project.workspaces {
        let task_file
            = project.get_workspace_taskfile(workspace)
                .map(|(task_file, _)| task_file);

        watcher.register_sources(
            workspace.name.clone(),
            taskfile_sources(project, workspace, task_file.as_ref()),
        );
    }
}

/// The files the tasks of a workspace come from, whether they exist yet or
/// not: its own taskfile, the root one (non-root workspaces inherit its
/// `@defaultTask` defaults, which may be added at any time), and the ones
/// its taskfile includes.
fn taskfile_sources(project: &Project, workspace: &Workspace, task_file: Option<&TaskFile>) -> Vec<Path> {
    let mut sources
        = vec![workspace.taskfile_path()];

    if workspace.rel_path != Path::new() {
        sources.push(project.root_workspace().taskfile_path());
    }

    let includes
        = task_file.map(|task_file| task_file.includes.as_slice()).unwrap_or_default();

    for include in includes {
        let Ok(included_workspace) = project.workspace_by_ident(&include.ident) else {
            continue;
        };

        let source = match &include.path {
            Some(path) => included_workspace.path.with_join_str(path),
            None => included_workspace.taskfile_path(),
        };

        if !sources.contains(&source) {
            sources.push(source);
        }
    }

    sources
}

/// Bridge native file-system events from a notify watcher into coordinator commands.
async fn bridge_notify_events(
    mut notify_rx: mpsc::UnboundedReceiver<notify::Event>,
    command_tx: CommandSender,
    make_command: impl Fn(notify::Event) -> CoordinatorCommand,
) {
    use notify::EventKind;
    while let Some(event) = notify_rx.recv().await {
        match event.kind {
            EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_) => {
                if command_tx.send(make_command(event)).is_err() {
                    break;
                }
            }
            _ => {}
        }
    }
}

fn is_binary_extension(path: &Path) -> bool {
    let ext = path.to_file_string();
    let ext = ext.rsplit('.').next().unwrap_or("");
    matches!(ext, "png" | "jpg" | "jpeg" | "gif" | "bmp" | "ico" | "webp" | "svg" | "pdf" | "woff" | "woff2" | "ttf" | "eot" | "otf" | "zip" | "tar" | "gz")
}

fn read_file_content(path: &Path) -> Option<(String, String)> {
    if is_binary_extension(path) {
        let bytes = std::fs::read(path.to_file_string()).ok()?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Some((encoded, "base64".to_string()))
    } else {
        let text = path.fs_read_text().ok()?;
        Some((text, "utf-8".to_string()))
    }
}

/// Follow the sources of a workspace again after one of them changed, since
/// its includes may have changed with it.
///
/// Nothing else is refreshed: each run reads the taskfiles from disk when it
/// starts. The tasks already scheduled or running keep the definition they
/// were pushed with, including when it was since removed from the taskfile:
/// the file may be read halfway through a rewrite, when it looks empty, and
/// an edit isn't a request to stop what is running anyway (`yarn tasks stop`
/// is).
fn reload_taskfile(
    workspace_ident: &Ident,
    state: &mut CoordinatorState,
    project: &Project,
) {
    let workspace = match project.workspace_by_ident(workspace_ident) {
        Ok(ws) => ws,
        Err(_) => return,
    };

    let new_taskfile = match project.try_get_workspace_taskfile(workspace) {
        // Parse error in the workspace taskfile or in the root one providing
        // its defaults: keep following the previous sources
        Err(()) => return,

        // No taskfile (and no root defaults) is `None`
        Ok(result) => result.map(|(task_file, _)| task_file),
    };

    // Re-register source files (includes may have changed)
    state.taskfile_watcher.register_sources(
        workspace_ident.clone(),
        taskfile_sources(project, workspace, new_taskfile.as_ref()),
    );
}

/// Build the declared tasks list by reading taskfiles from disk.
///
/// We read from disk on every request rather than using the watcher cache,
/// because the cache is populated asynchronously and may not yet contain
/// all workspaces at the time of the first request.
fn build_declared_tasks_list(project: &Project) -> (Vec<DeclaredTaskInfo>, Vec<super::ipc::TaskfileError>) {
    let mut tasks = Vec::new();
    let mut errors = Vec::new();

    for workspace in &project.workspaces {
        let task_file_path = workspace.taskfile_path();
        let local_content = task_file_path.fs_read_text().ok();

        // Local taskfile syntax errors must still be reported
        if let Some(Err(e)) = local_content.as_deref().map(parse_taskfile) {
            errors.push(super::ipc::TaskfileError {
                workspace: workspace.name.to_file_string(),
                message: e.to_string(),
            });
            continue;
        }

        let task_file = project.get_workspace_taskfile(workspace)
            .map(|(task_file, _)| task_file);

        let Some(task_file) = task_file else {
            continue;
        };

        // So are the attributes that running the tasks would reject
        let attribute_error = task_file.tasks.iter().find_map(|(task_name, task)| {
            let task_id = TaskId {workspace: workspace.name.clone(), task_name: task_name.clone()};
            check_attributes(&task_id, task).err()
        });

        if let Some(e) = attribute_error {
            errors.push(super::ipc::TaskfileError {
                workspace: workspace.name.to_file_string(),
                message: e.to_string(),
            });
        }

        for (task_name, task) in &task_file.tasks {
            // Root defaults that resolve to a no-op in this workspace (no
            // matching package.json script) aren't worth listing.
            if task.script.is_empty() && zpm_tasks::is_workspace_default(task) {
                continue;
            }

            tasks.push(DeclaredTaskInfo {
                workspace: workspace.name.to_file_string(),
                task_name: task_name.to_file_string(),
                is_persistent: is_persistent_task(task),
            });
        }
    }

    tasks.sort_by(|a, b| a.workspace.cmp(&b.workspace).then(a.task_name.cmp(&b.task_name)));
    (tasks, errors)
}

async fn watch_project_root(project_root: Path, command_tx: CommandSender, shutdown_notify: Arc<tokio::sync::Notify>) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let initial_inode = match project_root.fs_metadata().map(|m| m.ino()) {
            Ok(ino) => ino,
            Err(_) => return,
        };

        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;

            let current_inode
                = project_root.fs_metadata().map(|m| m.ino()).ok();

            if current_inode != Some(initial_inode) {
                graceful_shutdown(command_tx, shutdown_notify).await;
                return;
            }
        }
    }

    // Inodes aren't exposed on other platforms; we use the creation time to
    // detect the project folder being removed or replaced.
    #[cfg(not(unix))]
    {
        let get_identity = || {
            project_root.fs_metadata().ok()
                .and_then(|metadata| metadata.created().ok())
        };

        let Some(initial_identity) = get_identity() else {
            return;
        };

        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;

            if get_identity() != Some(initial_identity) {
                graceful_shutdown(command_tx, shutdown_notify).await;
                return;
            }
        }
    }
}

#[cfg(unix)]
async fn wait_for_shutdown_signal(command_tx: CommandSender, shutdown_notify: Arc<tokio::sync::Notify>) {
    use tokio::signal::unix::{signal, SignalKind};

    let sigterm
        = signal(SignalKind::terminate()).ok();
    let sigint
        = signal(SignalKind::interrupt()).ok();

    match (sigterm, sigint) {
        (Some(mut term), Some(mut int)) => {
            tokio::select! {
                _ = term.recv() => {}
                _ = int.recv() => {}
            }
        }
        _ => {
            tokio::signal::ctrl_c().await.ok();
        }
    }

    graceful_shutdown(command_tx, shutdown_notify).await;
}

#[cfg(not(unix))]
async fn wait_for_shutdown_signal(command_tx: CommandSender, shutdown_notify: Arc<tokio::sync::Notify>) {
    let _ = tokio::signal::ctrl_c().await;
    graceful_shutdown(command_tx, shutdown_notify).await;
}

async fn graceful_shutdown(command_tx: CommandSender, shutdown_notify: Arc<tokio::sync::Notify>) {
    let (response_tx, response_rx)
        = oneshot::channel();

    if command_tx.send(CoordinatorCommand::Shutdown { response_tx }).is_err() {
        shutdown_notify.notify_one();
        return;
    }

    let pids
        = response_rx.await.unwrap_or_default();

    if !pids.is_empty() {
        for &pid in &pids {
            platform::kill_process_group(pid);
        }

        tokio::time::sleep(Duration::from_secs(5)).await;

        for &pid in &pids {
            if platform::is_process_alive(pid) {
                platform::kill_process(pid);
            }
        }
    }

    shutdown_notify.notify_one();
}
