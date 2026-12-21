use std::{collections::{BTreeSet, HashSet}, io::Write, process::ExitStatus, sync::Arc};

pub use zpm_utils::exit_status_from_code;

use async_trait::async_trait;
use uuid::Uuid;
use zpm_primitives::Ident;
use zpm_tasks::{TaskId, TaskName};
use zpm_utils::ToFileString;

use super::helpers::{format_task_id, is_persistent_task, print_attach_header, print_detach_footer};
use crate::daemon::{
    ContextualTaskId, DaemonClient, DaemonNotification, PushTasksOptions, PushTasksResult, StandaloneDaemonHandle,
    SubscriptionScope, TaskSubscription, CURRENT_TASK_ENV_NAME,
};
use crate::error::Error;
use crate::project::Project;
use crate::workspace_selection::WorkspaceSelection;

pub struct TaskRunConfig {
    pub output_subscription: SubscriptionScope,
    pub status_subscription: SubscriptionScope,
}

/// What became of the tasks of a run (targets and dependencies), as reported
/// by the daemon. The output modes share it rather than each keeping its own
/// account, so that they all report failures and cancellations the same way.
#[derive(Default)]
pub struct TaskRunOutcome {
    started: HashSet<ContextualTaskId>,
    pub succeeded: usize,
    pub failed: Vec<(ContextualTaskId, i32)>,
    pub cancelled_while_running: Vec<ContextualTaskId>,
    pub not_started: Vec<ContextualTaskId>,
}

impl TaskRunOutcome {
    fn record_started(&mut self, task_id: &ContextualTaskId) {
        self.started.insert(task_id.clone());
    }

    fn record_completed(&mut self, task_id: &ContextualTaskId, exit_code: i32) {
        match exit_code {
            0 => self.succeeded += 1,
            _ => self.failed.push((task_id.clone(), exit_code)),
        }
    }

    fn record_cancelled(&mut self, task_id: &ContextualTaskId) {
        match self.was_started(task_id) {
            true => self.cancelled_while_running.push(task_id.clone()),
            false => self.not_started.push(task_id.clone()),
        }
    }

    /// Whether a process was started for the task (tasks cancelled before
    /// their turn, and tasks without commands, never have one).
    pub fn was_started(&self, task_id: &ContextualTaskId) -> bool {
        self.started.contains(task_id)
    }

    pub fn cancelled_count(&self) -> usize {
        self.cancelled_while_running.len() + self.not_started.len()
    }

    pub fn task_count(&self) -> usize {
        self.succeeded + self.failed.len() + self.cancelled_count()
    }

    pub fn has_failures(&self) -> bool {
        !self.failed.is_empty() || self.cancelled_count() > 0
    }

    /// Print the tasks that failed, and the ones that were cancelled
    /// because of them.
    pub fn print_summary(&self) {
        let mut stdout
            = std::io::stdout().lock();

        writeln!(stdout, "{} tasks succeeded, {} failed, {} cancelled", self.succeeded, self.failed.len(), self.cancelled_count()).ok();

        for (task_id, exit_code) in &self.failed {
            writeln!(stdout, "  failed: {} (exit code {})", format_task_id(task_id), exit_code).ok();
        }

        for (label, task_ids) in [("cancelled while running", &self.cancelled_while_running), ("not started", &self.not_started)] {
            if !task_ids.is_empty() {
                let names: Vec<String>
                    = task_ids.iter().map(format_task_id).collect();

                writeln!(stdout, "  {}: {}", label, names.join(", ")).ok();
            }
        }
    }
}

pub struct TaskRunContext {
    pub client: DaemonClient,
    pub result: PushTasksResult,
    pub target_task_ids: HashSet<ContextualTaskId>,
    pub completed_tasks: HashSet<ContextualTaskId>,
    pub outcome: TaskRunOutcome,
    pub exit_code: i32,
    pub is_first_line: bool,
    pub verbose_level: u8,
}

impl TaskRunContext {
    pub fn has_attached(&self) -> bool {
        !self.result.attached_persistent.is_empty()
    }

    pub fn has_persistent_target(&self) -> bool {
        self.target_task_ids.iter().any(|id| is_persistent_task(id))
    }

    pub fn emit_first_line_separator(&mut self, stdout: &mut std::io::StdoutLock) {
        if self.is_first_line {
            if self.has_attached() {
                writeln!(stdout, "").ok();
            }
            self.is_first_line = false;
        }
    }

    pub fn is_target(&self, task_id: &ContextualTaskId) -> bool {
        self.target_task_ids.contains(task_id)
    }

    pub fn mark_completed(&mut self, task_id: ContextualTaskId, code: i32) {
        if self.target_task_ids.contains(&task_id) {
            self.completed_tasks.insert(task_id);
            // Report the first failure (later cancellations would otherwise
            // overwrite its exit code)
            if code != 0 && self.exit_code == 0 {
                self.exit_code = code;
            }
        }
    }

    pub fn all_completed(&self) -> bool {
        self.completed_tasks.len() >= self.target_task_ids.len()
    }

    /// Summarize the failures of the run, if any. The summary would only
    /// repeat the exit code when the run is a single task that failed.
    pub fn print_failure_summary(&self) {
        if self.outcome.has_failures() && self.outcome.task_count() > 1 {
            self.outcome.print_summary();
        }
    }
}

#[async_trait]
pub trait TaskRunHandler: Send {
    fn config(&self) -> TaskRunConfig;

    fn on_tasks_pushed(&mut self, ctx: &TaskRunContext) {
        let _ = ctx;
    }

    async fn on_output_line(&mut self, ctx: &mut TaskRunContext, task_id: &ContextualTaskId, line: &str, stream: &str);

    async fn on_task_started(&mut self, ctx: &mut TaskRunContext, task_id: &ContextualTaskId, is_target: bool);

    async fn on_task_completed(
        &mut self,
        ctx: &mut TaskRunContext,
        task_id: &ContextualTaskId,
        exit_code: i32,
        is_target: bool,
    );

    /// Called when a task is cancelled, whether it was running (see
    /// `TaskRunOutcome::was_started`) or still waiting for its turn.
    async fn on_task_cancelled(
        &mut self,
        ctx: &mut TaskRunContext,
        task_id: &ContextualTaskId,
        is_target: bool,
    );

    fn on_ctrl_c(&mut self);

    /// Called when the selection didn't match any task.
    fn on_nothing_to_run(&mut self) {
        eprintln!("No task matched the selection");
    }

    /// Called once all target tasks have completed. Nothing is printed
    /// unless something failed.
    fn on_finished(&mut self, ctx: &TaskRunContext) {
        ctx.print_failure_summary();
    }
}

pub async fn run_task(
    handler: &mut impl TaskRunHandler,
    name: &str,
    args: &[String],
    standalone: bool,
    verbose_level: u8,
) -> Result<ExitStatus, Error> {
    run_tasks(handler, &[name.to_string()], args, &TaskRunOptions {
        standalone,
        verbose_level,
        ..TaskRunOptions::default()
    }).await
}

/// Options for `run_tasks`. Without a selection, the tasks run in the
/// active workspace only.
#[derive(Default)]
pub struct TaskRunOptions<'a> {
    pub selection: Option<WorkspaceSelection<'a>>,
    pub standalone: bool,
    pub verbose_level: u8,
    pub only: bool,
    pub continue_on_error: bool,
}

/// Compute the `(workspace, task)` pairs to run: every selected workspace
/// declaring one of the requested tasks (including through the root
/// `@defaultTask` defaults).
async fn select_targets(project: &Project, selection: &WorkspaceSelection<'_>, names: &[String]) -> Result<Vec<(Ident, String)>, Error> {
    let task_names: Vec<TaskName>
        = names.iter()
            .map(|name| TaskName::new(name).map_err(|_| Error::TaskNameParseError(name.clone())))
            .collect::<Result<_, _>>()?;

    let workspaces
        = selection.select(project).await?;

    let defaults
        = project.workspace_task_defaults();

    let mut targets
        = Vec::new();

    for ident in workspaces {
        let workspace
            = project.workspace_by_ident(&ident)?;

        for task_name in &task_names {
            if project.find_workspace_task(workspace, task_name, &defaults).is_some() {
                targets.push((ident.clone(), task_name.as_str().to_string()));
            }
        }
    }

    Ok(targets)
}

/// The workspaces whose dependencies the tasks of a run may need: those of
/// the targets, and those of the tasks they depend on. Only focused lazy
/// installs care; the others install all the workspaces anyway.
fn task_install_roots(project: &Project, active_workspace: &Ident, targets: &[(Ident, String)], only: bool) -> BTreeSet<Ident> {
    let mut roots
        = BTreeSet::from([active_workspace.clone()]);

    if project.config.settings.lazy_install_mode.value != zpm_config::LazyInstallMode::Focused {
        return roots;
    }

    let task_ids
        = targets.iter()
            .filter_map(|(workspace, name)| Some(TaskId {
                workspace: workspace.clone(),
                task_name: TaskName::new(name).ok()?,
            }))
            .collect::<Vec<_>>();

    roots.extend(task_ids.iter().map(|task_id| task_id.workspace.clone()));

    let workspace_filter
        = only.then(|| task_ids.iter().map(|task_id| task_id.workspace.clone()).collect::<BTreeSet<_>>());

    // Invalid taskfiles are for the daemon to report
    if let Ok(resolution) = project.resolve_tasks(&task_ids, workspace_filter.as_ref()) {
        roots.extend(resolution.resolved.tasks.keys().map(|task_id| task_id.workspace.clone()));
    }

    roots
}

pub async fn run_tasks(
    handler: &mut impl TaskRunHandler,
    names: &[String],
    args: &[String],
    options: &TaskRunOptions<'_>,
) -> Result<ExitStatus, Error> {
    let mut project
        = Project::new(None).await?;

    let workspace
        = project.active_workspace()?;

    let workspace_ident
        = workspace.name.clone();

    let workspace_name
        = workspace.name.to_file_string();

    let targets = match &options.selection {
        None => names.iter()
            .map(|name| (workspace_ident.clone(), name.clone()))
            .collect::<Vec<_>>(),

        Some(selection) => {
            select_targets(&project, selection, names).await?
        },
    };

    // The tasks run in parallel, and each of them may call Yarn; install
    // what they all need now, rather than letting each of them find out
    // that its own workspace is missing from a focused install
    let install_roots
        = task_install_roots(&project, &workspace_ident, &targets, options.only);

    project.lazy_install_workspaces(install_roots, true).await?;

    if targets.is_empty() {
        handler.on_nothing_to_run();
        return Ok(exit_status_from_code(0));
    }

    let task_subscriptions = match &options.selection {
        None => names.iter().map(|name| TaskSubscription {
            name: name.clone(),
            args: args.to_vec(),
            workspace: None,
        }).collect::<Vec<_>>(),

        Some(_) => targets.into_iter().map(|(workspace, name)| TaskSubscription {
            name,
            args: args.to_vec(),
            workspace: Some(workspace.to_file_string()),
        }).collect::<Vec<_>>(),
    };

    let project_cwd
        = project.project_cwd.clone();

    let daemon_handle: Option<StandaloneDaemonHandle>;

    let mut client = if options.standalone {
        let project
            = Arc::new(project);

        let (c, handle)
            = DaemonClient::connect_standalone(project).await?;

        daemon_handle = Some(handle);
        c
    } else {
        daemon_handle = None;
        DaemonClient::connect(&project_cwd).await?
    };

    let context_id
        = Uuid::new_v4().to_string();

    let context_id_for_cancel
        = context_id.clone();

    let config
        = handler.config();

    let name
        = names.join(" ");

    // Nested runs (`yarn tasks run` from a task script) let the daemon know
    // which task is waiting on them
    let push_options = PushTasksOptions {
        only: options.only,
        caller_task_id: match options.standalone {
            true => None,
            false => std::env::var(CURRENT_TASK_ENV_NAME).ok(),
        },
    };

    let mut ctx = TaskRunContext {
        result: client
            .push_tasks_with_subscriptions(
                task_subscriptions,
                None,
                Some(workspace_name),
                config.output_subscription,
                config.status_subscription,
                Some(context_id),
                push_options,
            )
            .await?,
        client,
        target_task_ids: HashSet::new(),
        completed_tasks: HashSet::new(),
        outcome: TaskRunOutcome::default(),
        exit_code: 0,
        is_first_line: true,
        verbose_level: options.verbose_level,
    };

    if ctx.result.task_ids.is_empty() {
        return Err(Error::TaskPushFailed("No tasks enqueued".to_string()));
    }

    for attached in &ctx.result.attached_persistent {
        print_attach_header(attached);
    }

    ctx.target_task_ids
        = ctx.result.task_ids.clone().into_iter().collect();

    handler.on_tasks_pushed(&ctx);

    // Single-task runs keep their historical behavior (only dependents of a
    // failed task are cancelled); multi-workspace runs default to fail-fast.
    let fail_fast
        = !options.continue_on_error && (options.selection.is_some() || names.len() > 1);

    let mut has_cancelled_context
        = false;

    #[cfg(unix)]
    let mut sigint
        = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;

    // CI runners (and `timeout`) stop jobs with SIGTERM; treat it like an
    // interrupt that always cancels the run, even for persistent targets,
    // so no task process outlives the job.
    #[cfg(unix)]
    let mut sigterm
        = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;

    let is_standalone
        = options.standalone;

    loop {
        let notification
            = tokio::select! {
                biased;

                is_sigterm = async {
                    #[cfg(unix)]
                    {
                        tokio::select! {
                            _ = sigint.recv() => false,
                            _ = sigterm.recv() => true,
                        }
                    }

                    #[cfg(not(unix))]
                    {
                        tokio::signal::ctrl_c().await.ok();
                        false
                    }
                } => {
                    // Standalone daemons die with this process, so persistent
                    // tasks can't be detached from; stop them instead.
                    if ctx.has_persistent_target() && !is_standalone && !is_sigterm {
                        handler.on_ctrl_c();

                        println!();

                        if !ctx.is_first_line {
                            println!();
                        }

                        print_detach_footer(&name);

                        ctx.client.close();

                        if let Some(mut handle) = daemon_handle {
                            handle.shutdown().await;
                        }

                        return Ok(exit_status_from_code(0));
                    } else {
                        // Cancel all tasks in this context
                        handler.on_ctrl_c();

                        let _ = ctx.client.cancel_context(&context_id_for_cancel).await;

                        // Persistent tasks live in their own context; stop
                        // the ones we started (the standalone daemon shutdown
                        // below kills them anyway).
                        let persistent_targets: Vec<ContextualTaskId>
                            = ctx.target_task_ids.iter()
                                .filter(|id| is_persistent_task(id))
                                .cloned()
                                .collect();

                        for target in persistent_targets {
                            let _ = ctx.client.stop_task(target.task_id.task_name.as_str(), Some(target.task_id.workspace.to_file_string())).await;
                        }

                        ctx.client.close();

                        if let Some(mut handle) = daemon_handle {
                            handle.shutdown().await;
                        }

                        // Exit with the signal code (128 + SIGINT/SIGTERM)
                        return Ok(exit_status_from_code(if is_sigterm {143} else {130}));
                    }
                }
                n = ctx.client.recv_notification() => n?,
            };

        match notification {
            DaemonNotification::TaskOutputLine { task_id, line, stream, .. } => {
                handler.on_output_line(&mut ctx, &task_id, &line, &stream).await;
            }

            DaemonNotification::TaskStarted { task_id } => {
                let is_target
                    = ctx.is_target(&task_id);

                ctx.outcome.record_started(&task_id);

                handler.on_task_started(&mut ctx, &task_id, is_target).await;
            }

            DaemonNotification::TaskCompleted { task_id, exit_code, .. } => {
                let is_target
                    = ctx.is_target(&task_id);

                ctx.outcome.record_completed(&task_id, exit_code);

                handler
                    .on_task_completed(&mut ctx, &task_id, exit_code, is_target)
                    .await;

                // Turbo semantics: by default the first failure stops the
                // run (running tasks are killed, pending ones cancelled);
                // `--continue` lets independent tasks finish.
                if exit_code != 0 && fail_fast && !has_cancelled_context {
                    has_cancelled_context = true;

                    // The failing task may be a dependency rather than a
                    // target; its exit code is still the one to report
                    if ctx.exit_code == 0 {
                        ctx.exit_code = exit_code;
                    }

                    let _ = ctx.client.cancel_context(&context_id_for_cancel).await;
                }

                ctx.mark_completed(task_id, exit_code);

                if ctx.all_completed() {
                    break;
                }
            }

            DaemonNotification::TaskCancelled { task_id } => {
                let is_target
                    = ctx.is_target(&task_id);

                ctx.outcome.record_cancelled(&task_id);

                handler
                    .on_task_cancelled(&mut ctx, &task_id, is_target)
                    .await;

                ctx.mark_completed(task_id, 1);

                if ctx.all_completed() {
                    break;
                }
            }

            DaemonNotification::TaskWarmUpComplete { .. } => {}
            DaemonNotification::DeclaredTasksChanged { .. } => {}
            DaemonNotification::FileChanged { .. } => {}
        }
    }

    handler.on_finished(&ctx);

    ctx.client.close();

    if let Some(mut handle) = daemon_handle {
        handle.shutdown().await;
    }

    Ok(exit_status_from_code(ctx.exit_code))
}
