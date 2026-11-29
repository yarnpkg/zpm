use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use zpm_primitives::Ident;
use zpm_tasks::{ResolvedTasks, Task, TaskId, TaskName};
use zpm_utils::{DataType, FromFileString, ToFileString};

use super::{
    super::{
        ipc::LONG_LIVED_CONTEXT_ID,
        presentation::prefix_colors,
        scheduler::{ContextualTaskId, PreparedTask},
    },
    context_registry::ContextRegistry,
};

use crate::{
    error::Error,
    project::Project,
};

pub const LONG_LIVED_ATTRIBUTE: &str = "long-lived";

pub fn is_long_lived_task(task: &Task) -> bool {
    task.attributes.iter().any(|attr| attr.name == LONG_LIVED_ATTRIBUTE)
}

/// A long-lived task that the tasks of a push depend on. There's a single
/// instance of it for the project, in the long-lived context, whatever
/// needs it; the push doesn't schedule it in its own context.
#[derive(Debug)]
pub struct LongLivedDependency {
    pub task_id: TaskId,
    /// The tasks that the dependency lists naming the long-lived task order
    /// before it. It waits for them when the push is what starts it.
    pub after: Vec<ContextualTaskId>,
}

impl LongLivedDependency {
    /// `prerequisites` are those the resolution of a push into `context_id`
    /// gave to the long-lived task: the tasks ordered before it.
    fn new(task_id: TaskId, prerequisites: Vec<TaskId>, mut after: Vec<ContextualTaskId>, context_id: &str) -> Self {
        after.extend(prerequisites.into_iter().map(|prerequisite| {
            ContextualTaskId::new(prerequisite, context_id.to_string())
        }));

        Self {task_id, after}
    }
}

/// Core task execution state
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    /// Task is prepared but not yet running
    Pending,
    /// Script has exited, waiting for subtasks to complete
    WaitingForSubtasks { exit_code: i32 },
    /// Task completed successfully
    Completed,
    /// Task failed (script failure or process-level failure)
    Failed,
    /// Task was cancelled because a dependency failed
    Cancelled,
}

impl TaskState {
    pub fn is_terminal(&self) -> bool {
        matches!(self, TaskState::Completed | TaskState::Failed | TaskState::Cancelled)
    }

    pub fn is_script_finished(&self) -> bool {
        matches!(
            self,
            TaskState::WaitingForSubtasks { .. } | TaskState::Completed | TaskState::Failed | TaskState::Cancelled
        )
    }
}

/// Task information including state and metadata
#[derive(Debug, Clone)]
pub struct TaskInfo {
    /// Current execution state
    pub state: TaskState,
    /// Whether this task was explicitly requested (vs. being a dependency)
    pub is_target: bool,
    /// For long-lived tasks: has the warm-up period completed?
    pub warm_up_complete: bool,
    /// Exit code of the first subtask that failed while this task's script
    /// was still running; the task fails with it once its script exits.
    pub subtask_failure_exit_code: Option<i32>,
}

impl Default for TaskInfo {
    fn default() -> Self {
        Self {
            state: TaskState::Pending,
            is_target: false,
            warm_up_complete: false,
            subtask_failure_exit_code: None,
        }
    }
}

/// Owns the dependency/scheduling data and the task state machine.
/// Only modified by the coordinator event loop — no locks needed.
pub struct TaskGraph {
    /// Unified task state tracking
    pub tasks: HashMap<ContextualTaskId, TaskInfo>,
    /// Parent-child subtask relationships
    pub subtasks: HashMap<ContextualTaskId, HashSet<ContextualTaskId>>,
    /// Reverse index: child → set of parents (for O(1) parent lookup)
    pub parents: HashMap<ContextualTaskId, HashSet<ContextualTaskId>>,
    /// Prepared task execution info
    pub prepared: BTreeMap<ContextualTaskId, PreparedTask>,
    /// Task whose script started the run of a context (a nested `yarn tasks
    /// run`). It's blocked until that context completes, so it doesn't hold
    /// a concurrency slot meanwhile.
    pub context_callers: HashMap<String, ContextualTaskId>,
    /// What the tasks of each context wait for, as resolved from disk by the
    /// push that scheduled them there. It belongs to the context: the same
    /// task can wait for other things in another run, because its taskfile
    /// was edited in between, because of `--only`, or because the order of
    /// a dependency list (`x: a b` makes `b` wait for `a`) only holds for
    /// the runs of the task that declares it.
    pub context_prerequisites: HashMap<String, BTreeMap<TaskId, Vec<TaskId>>>,
    /// Prerequisites located in another context than the task waiting for
    /// them, on top of those of its own context: the long-lived tasks it
    /// depends on and, for a long-lived task started by a run, the tasks
    /// of that run ordered before it.
    pub cross_context_prerequisites: HashMap<ContextualTaskId, Vec<ContextualTaskId>>,
}

impl TaskGraph {
    /// The prerequisites of a task in the given context.
    pub fn prerequisites_of(&self, task_id: &TaskId, context_id: &str) -> Option<&Vec<TaskId>> {
        self.context_prerequisites.get(context_id)
            .and_then(|prerequisites| prerequisites.get(task_id))
    }

    pub fn new() -> Self {
        Self {
            tasks: HashMap::new(),
            subtasks: HashMap::new(),
            parents: HashMap::new(),
            prepared: BTreeMap::new(),
            context_callers: HashMap::new(),
            context_prerequisites: HashMap::new(),
            cross_context_prerequisites: HashMap::new(),
        }
    }

    pub fn add_task(
        &mut self,
        project: &Project,
        task_name: &str,
        parent_task_id: Option<&str>,
        args: Vec<String>,
        workspace_override: Option<&str>,
        context_id: Option<&str>,
        only: Option<&BTreeSet<Ident>>,
        context_registry: &mut ContextRegistry,
    ) -> Result<(ContextualTaskId, Vec<ContextualTaskId>, Vec<LongLivedDependency>), Error> {
        let task_name = TaskName::new(task_name)
            .map_err(|_| Error::TaskNameParseError(task_name.to_string()))?;

        let workspace = if let Some(ws_name) = workspace_override {
            let ident = Ident::new(ws_name);
            project.workspace_by_ident(&ident)?
        } else {
            project.active_workspace()?
        };

        let task_id = TaskId {
            workspace: workspace.name.clone(),
            task_name,
        };

        let ctx_id = if let Some(ctx) = context_id {
            ctx.to_string()
        } else if let Some(parent_str) = parent_task_id {
            ContextualTaskId::from_file_string(parent_str)
                .map(|id| id.context_id)
                .map_err(|_| Error::MissingContextId)?
        } else {
            return Err(Error::MissingContextId);
        };

        let ctx_task_id = ContextualTaskId::new(task_id.clone(), ctx_id.clone());

        // If the task already has an entry in this context (any state,
        // including terminal), skip re-adding. This prevents duplicate
        // pushes of already-completed tasks within the same context.
        //
        // For long-lived task restarts, the coordinator must remove the
        // stale entry before add_task (see `prepare_long_lived_restart`).
        if self.tasks.contains_key(&ctx_task_id) {
            // Still register the parent-child link even for duplicate pushes
            if let Some(parent_str) = parent_task_id {
                if let Some(parent_ctx_id) = self.parse_contextual_task_id(project, parent_str) {
                    self.subtasks
                        .entry(parent_ctx_id.clone())
                        .or_default()
                        .insert(ctx_task_id.clone());
                    self.parents
                        .entry(ctx_task_id.clone())
                        .or_default()
                        .insert(parent_ctx_id);
                }
            }
            return Ok((ctx_task_id, vec![], vec![]));
        }

        let resolve_result
            = project.resolve_tasks_detached(std::slice::from_ref(&task_id), only, is_long_lived_task)?;

        let long_lived
            = Self::find_long_lived_dependencies(&resolve_result.resolved, std::slice::from_ref(&task_id));

        let resolved_tasks
            = self.prepare_tasks(project, resolve_result.resolved)?;

        let mut long_lived_dependencies: Vec<LongLivedDependency> = Vec::new();
        let mut resolved_ctx_task_ids: Vec<ContextualTaskId> = Vec::new();

        for (tid, prereqs, prepared) in resolved_tasks {
            let (prereqs, cross_context_prereqs)
                = Self::split_prerequisites(prereqs, &long_lived);

            if long_lived.contains(&tid) {
                long_lived_dependencies.push(LongLivedDependency::new(tid, prereqs, cross_context_prereqs, &ctx_id));
                continue;
            }

            let ctx_tid = ContextualTaskId::new(tid, ctx_id.clone());

            // A task still pending or running in this context keeps what it
            // was scheduled with; the push only depends on it. Otherwise it
            // runs (again, in a context reused by several pushes) with what
            // this push resolved.
            let is_alive
                = self.prepared.contains_key(&ctx_tid) && !self.is_terminal(&ctx_tid);

            self.clear_task_state(&ctx_tid);

            if !is_alive {
                self.schedule_task(&ctx_tid, prereqs, prepared, context_registry);
                self.set_cross_context_prerequisites(&ctx_tid, cross_context_prereqs);
            }

            resolved_ctx_task_ids.push(ctx_tid);
        }

        // Register the parent-child link AFTER clear_task_state calls,
        // which would otherwise wipe the parent entry we just added.
        if let Some(parent_str) = parent_task_id {
            if let Some(parent_ctx_id) = self.parse_contextual_task_id(project, parent_str) {
                self.subtasks
                    .entry(parent_ctx_id.clone())
                    .or_default()
                    .insert(ctx_task_id.clone());
                self.parents
                    .entry(ctx_task_id.clone())
                    .or_default()
                    .insert(parent_ctx_id);
            }
        }

        self.set_as_target(&ctx_task_id);

        if !args.is_empty() {
            if let Some(task) = self.prepared.get_mut(&ctx_task_id) {
                task.args = args;
            }
        }

        Ok((ctx_task_id, resolved_ctx_task_ids, long_lived_dependencies))
    }

    /// Add a batch of tasks (typically the same task across many workspaces)
    /// in a single context, resolved as one deduplicated graph. Unlike
    /// `add_task`, the targets aren't long-lived-aware and never attach to
    /// running instances; callers handle these cases before batching.
    pub fn add_tasks_batch(
        &mut self,
        project: &Project,
        targets: &[(TaskId, Vec<String>)],
        context_id: &str,
        only: bool,
        context_registry: &mut ContextRegistry,
    ) -> Result<(Vec<ContextualTaskId>, Vec<ContextualTaskId>, Vec<LongLivedDependency>), Error> {
        let root_tasks: Vec<TaskId>
            = targets.iter()
                .map(|(task_id, _)| task_id.clone())
                .collect();

        let workspace_filter: Option<BTreeSet<Ident>>
            = only.then(|| root_tasks.iter().map(|task_id| task_id.workspace.clone()).collect());

        let resolve_result
            = project.resolve_tasks_detached(&root_tasks, workspace_filter.as_ref(), is_long_lived_task)?;

        let long_lived
            = Self::find_long_lived_dependencies(&resolve_result.resolved, &root_tasks);

        let resolved_tasks
            = self.prepare_tasks(project, resolve_result.resolved)?;

        let mut long_lived_dependencies: Vec<LongLivedDependency>
            = Vec::new();

        let mut resolved_ctx_task_ids: Vec<ContextualTaskId>
            = Vec::new();

        for (tid, prereqs, prepared) in resolved_tasks {
            let (prereqs, cross_context_prereqs)
                = Self::split_prerequisites(prereqs, &long_lived);

            if long_lived.contains(&tid) {
                long_lived_dependencies.push(LongLivedDependency::new(tid, prereqs, cross_context_prereqs, context_id));
                continue;
            }

            let ctx_tid
                = ContextualTaskId::new(tid, context_id.to_string());

            if self.tasks.contains_key(&ctx_tid) {
                continue;
            }

            if !self.prepared.contains_key(&ctx_tid) {
                self.schedule_task(&ctx_tid, prereqs, prepared, context_registry);
                self.set_cross_context_prerequisites(&ctx_tid, cross_context_prereqs);
            }

            resolved_ctx_task_ids.push(ctx_tid);
        }

        let mut target_ctx_ids
            = Vec::with_capacity(targets.len());

        for (task_id, _) in targets {
            let ctx_task_id
                = ContextualTaskId::new(task_id.clone(), context_id.to_string());

            self.set_as_target(&ctx_task_id);
            target_ctx_ids.push(ctx_task_id);
        }

        for ((_, args), ctx_task_id) in targets.iter().zip(target_ctx_ids.iter()) {
            if args.is_empty() {
                continue;
            }

            if let Some(task) = self.prepared.get_mut(ctx_task_id) {
                task.args = args.clone();
            }
        }

        Ok((target_ctx_ids, resolved_ctx_task_ids, long_lived_dependencies))
    }

    /// The long-lived tasks that a resolution lists as dependencies. The
    /// roots are what the push schedules itself, long-lived or not.
    fn find_long_lived_dependencies(resolved: &ResolvedTasks, root_tasks: &[TaskId]) -> BTreeSet<TaskId> {
        resolved.tasks.keys()
            .filter(|task_id| {
                resolved.task_files.get(&task_id.workspace)
                    .and_then(|task_file| task_file.tasks.get(task_id.task_name.as_str()))
                    .is_some_and(is_long_lived_task)
            })
            .filter(|task_id| !root_tasks.contains(task_id))
            .cloned()
            .collect()
    }

    /// Split the prerequisites of a task between the ones scheduled along
    /// with it, in its own context, and the long-lived ones, which are
    /// waited for in theirs.
    fn split_prerequisites(prerequisites: Vec<TaskId>, long_lived: &BTreeSet<TaskId>) -> (Vec<TaskId>, Vec<ContextualTaskId>) {
        let (cross_context, same_context): (Vec<TaskId>, Vec<TaskId>)
            = prerequisites.into_iter()
                .partition(|task_id| long_lived.contains(task_id));

        let cross_context
            = cross_context.into_iter()
                .map(|task_id| ContextualTaskId::new(task_id, LONG_LIVED_CONTEXT_ID.to_string()))
                .collect();

        (same_context, cross_context)
    }

    fn set_cross_context_prerequisites(&mut self, task_id: &ContextualTaskId, prerequisites: Vec<ContextualTaskId>) {
        if prerequisites.is_empty() {
            self.cross_context_prerequisites.remove(task_id);
        } else {
            self.cross_context_prerequisites.insert(task_id.clone(), prerequisites);
        }
    }

    /// Make a task also wait for tasks of other contexts.
    pub fn add_cross_context_prerequisites(&mut self, task_id: &ContextualTaskId, prerequisites: Vec<ContextualTaskId>) {
        if !prerequisites.is_empty() {
            self.cross_context_prerequisites
                .entry(task_id.clone())
                .or_default()
                .extend(prerequisites);
        }
    }

    /// The prerequisites of a task that are located in other contexts.
    pub fn cross_context_prerequisites_of(&self, task_id: &ContextualTaskId) -> &[ContextualTaskId] {
        self.cross_context_prerequisites.get(task_id)
            .map(|prerequisites| prerequisites.as_slice())
            .unwrap_or_default()
    }

    /// Build what the tasks of a resolution need to run, from the taskfiles
    /// the resolution itself read. A task that can't be prepared is an error
    /// raised before anything is scheduled: left unprepared it would never
    /// start, and the run waiting for it would never end.
    fn prepare_tasks(
        &self,
        project: &Project,
        resolved: ResolvedTasks,
    ) -> Result<Vec<(TaskId, Vec<TaskId>, PreparedTask)>, Error> {
        let colors: Vec<&DataType> = prefix_colors().take(5).collect();
        let mut color_index = self.prepared.len();

        let mut resolved_tasks
            = Vec::with_capacity(resolved.tasks.len());

        for (task_id, prerequisites) in resolved.tasks {
            let task
                = resolved.task_files.get(&task_id.workspace)
                    .and_then(|task_file| task_file.tasks.get(task_id.task_name.as_str()))
                    .ok_or_else(|| Error::TaskNotFound {
                        workspace: task_id.workspace.clone(),
                        task_name: task_id.task_name.as_str().to_string(),
                    })?;

            let workspace
                = project.workspace_by_ident(&task_id.workspace)?;

            let script = task.script.join("\n");
            let mut env = BTreeMap::new();

            env.insert(
                "npm_lifecycle_event".to_string(),
                task_id.task_name.as_str().to_string(),
            );

            let color = colors[color_index % colors.len()];
            color_index += 1;

            let prefix = color.colorize(&format!(
                "[{}:{}]: ",
                task_id.workspace.to_file_string(),
                task_id.task_name.as_str()
            ));

            let is_long_lived = task.attributes.iter().any(|attr| attr.name == LONG_LIVED_ATTRIBUTE);

            let prepared = PreparedTask {
                script,
                cwd: workspace.path.clone(),
                env,
                prefix,
                args: vec![],
                is_long_lived,
            };

            resolved_tasks.push((task_id, prerequisites, prepared));
        }

        Ok(resolved_tasks)
    }

    /// Schedule a task in a context, with the prerequisites and the
    /// definition resolved by the push scheduling it. They replace those of
    /// a previous instance of the task that finished in the same context.
    fn schedule_task(
        &mut self,
        ctx_task_id: &ContextualTaskId,
        prerequisites: Vec<TaskId>,
        prepared: PreparedTask,
        context_registry: &mut ContextRegistry,
    ) {
        self.context_prerequisites
            .entry(ctx_task_id.context_id.clone())
            .or_default()
            .insert(ctx_task_id.task_id.clone(), prerequisites);

        self.prepared.insert(ctx_task_id.clone(), prepared);

        context_registry.increment(&ctx_task_id.context_id);
    }

    pub fn clear_task_state(&mut self, task_id: &ContextualTaskId) {
        self.tasks.remove(task_id);
        // Remove forward subtask links and their reverse parent entries
        if let Some(children) = self.subtasks.remove(task_id) {
            for child in &children {
                if let Some(parents) = self.parents.get_mut(child) {
                    parents.remove(task_id);
                }
            }
        }
        self.parents.remove(task_id);
    }

    pub fn get_state(&self, task_id: &ContextualTaskId) -> TaskState {
        self.tasks
            .get(task_id)
            .map(|info| info.state)
            .unwrap_or(TaskState::Pending)
    }

    pub fn is_completed(&self, task_id: &ContextualTaskId) -> bool {
        matches!(self.get_state(task_id), TaskState::Completed)
    }

    #[allow(dead_code)]
    pub fn is_failed(&self, task_id: &ContextualTaskId) -> bool {
        matches!(self.get_state(task_id), TaskState::Failed)
    }

    #[allow(dead_code)]
    pub fn is_cancelled(&self, task_id: &ContextualTaskId) -> bool {
        matches!(self.get_state(task_id), TaskState::Cancelled)
    }

    pub fn is_failed_or_cancelled(&self, task_id: &ContextualTaskId) -> bool {
        matches!(
            self.get_state(task_id),
            TaskState::Failed | TaskState::Cancelled
        )
    }

    pub fn is_terminal(&self, task_id: &ContextualTaskId) -> bool {
        self.get_state(task_id).is_terminal()
    }

    pub fn is_script_finished(&self, task_id: &ContextualTaskId) -> bool {
        self.get_state(task_id).is_script_finished()
    }

    pub fn is_warm_up_complete(&self, task_id: &ContextualTaskId) -> bool {
        self.tasks
            .get(task_id)
            .map(|info| info.warm_up_complete)
            .unwrap_or(false)
    }

    #[allow(dead_code)]
    pub fn is_target(&self, task_id: &ContextualTaskId) -> bool {
        self.tasks
            .get(task_id)
            .map(|info| info.is_target)
            .unwrap_or(false)
    }

    pub fn get_waiting_exit_code(&self, task_id: &ContextualTaskId) -> Option<i32> {
        match self.tasks.get(task_id)?.state {
            TaskState::WaitingForSubtasks { exit_code } => Some(exit_code),
            _ => None,
        }
    }

    pub fn is_task_fully_completed(&self, task_id: &ContextualTaskId) -> bool {
        if !self.is_script_finished(task_id) {
            return false;
        }

        if let Some(task_subtasks) = self.subtasks.get(task_id) {
            task_subtasks.iter().all(|s| self.is_completed(s) && !self.is_failed_or_cancelled(s))
        } else {
            true
        }
    }

    pub fn is_long_lived(&self, task_id: &ContextualTaskId) -> bool {
        self.prepared
            .get(task_id)
            .map(|p| p.is_long_lived)
            .unwrap_or(false)
    }

    pub fn has_failed_subtask(&self, task_id: &ContextualTaskId) -> bool {
        if let Some(subtasks) = self.subtasks.get(task_id) {
            subtasks.iter().any(|s| self.is_failed_or_cancelled(s))
        } else {
            false
        }
    }

    pub fn get_subtask_failure_exit_code(&self, task_id: &ContextualTaskId) -> Option<i32> {
        self.tasks
            .get(task_id)
            .and_then(|info| info.subtask_failure_exit_code)
    }

    /// Only the first failure is kept, as when the task is already waiting
    /// for its subtasks (the first failure fails it).
    pub fn record_subtask_failure(&mut self, task_id: &ContextualTaskId, exit_code: i32) {
        self.ensure_task_info(task_id).subtask_failure_exit_code.get_or_insert(exit_code);
    }

    pub fn find_parents(&self, task_id: &ContextualTaskId) -> Vec<ContextualTaskId> {
        self.parents
            .get(task_id)
            .map(|parents| parents.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn should_spawn_task(&self, task_id: &ContextualTaskId) -> bool {
        !self.is_terminal(task_id)
    }

    fn ensure_task_info(&mut self, task_id: &ContextualTaskId) -> &mut TaskInfo {
        self.tasks.entry(task_id.clone()).or_default()
    }

    pub fn set_as_target(&mut self, task_id: &ContextualTaskId) {
        self.ensure_task_info(task_id).is_target = true;
    }

    pub fn mark_script_finished_with_code(&mut self, task_id: &ContextualTaskId, exit_code: i32) {
        self.ensure_task_info(task_id).state = TaskState::WaitingForSubtasks { exit_code };
    }

    pub fn try_complete_task(&mut self, task_id: &ContextualTaskId) -> bool {
        if self.is_task_fully_completed(task_id) {
            self.ensure_task_info(task_id).state = TaskState::Completed;
            true
        } else {
            false
        }
    }

    pub fn mark_completed(&mut self, task_id: &ContextualTaskId) {
        self.ensure_task_info(task_id).state = TaskState::Completed;
    }

    pub fn mark_failed(&mut self, task_id: &ContextualTaskId) {
        self.ensure_task_info(task_id).state = TaskState::Failed;
    }

    pub fn mark_cancelled(&mut self, task_id: &ContextualTaskId) {
        self.ensure_task_info(task_id).state = TaskState::Cancelled;
    }

    pub fn mark_warm_up_complete(&mut self, task_id: &ContextualTaskId) {
        self.ensure_task_info(task_id).warm_up_complete = true;
    }

    /// Remove all state for a closed task (used by output buffer eviction).
    pub fn evict_closed_task(&mut self, task_id: &ContextualTaskId) {
        self.tasks.remove(task_id);
        self.prepared.remove(task_id);
        self.cross_context_prerequisites.remove(task_id);
        if let Some(children) = self.subtasks.remove(task_id) {
            for child in &children {
                if let Some(parents) = self.parents.get_mut(child) {
                    parents.remove(task_id);
                }
            }
        }
        self.parents.remove(task_id);
    }

    fn parse_contextual_task_id(&self, project: &Project, task_id_str: &str) -> Option<ContextualTaskId> {
        let ctx_task_id = ContextualTaskId::from_file_string(task_id_str).ok()?;

        // Validate that the workspace exists in the project
        let workspace = project.workspace_by_ident(&ctx_task_id.task_id.workspace).ok()?;

        Some(ContextualTaskId::new(
            TaskId {
                workspace: workspace.name.clone(),
                task_name: ctx_task_id.task_id.task_name,
            },
            ctx_task_id.context_id,
        ))
    }

    pub fn tasks_count(&self) -> usize {
        self.tasks.len()
    }

    pub fn prepared_count(&self) -> usize {
        self.prepared.len()
    }

    pub fn subtasks_count(&self) -> usize {
        self.subtasks.len()
    }
}

