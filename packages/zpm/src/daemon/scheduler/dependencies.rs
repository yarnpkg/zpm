use std::collections::HashSet;

use zpm_tasks::TaskId;

use super::state::ContextualTaskId;
use crate::daemon::coordinator_state::{
    TaskGraph,
    TaskState,
};

/// Borrowed `(task, context)` key, letting the scheduler look up task states
/// without allocating a `ContextualTaskId` for every prerequisite check.
type TaskKey<'a> = (&'a TaskId, &'a str);

/// Find tasks that are ready to execute.
/// A task is ready when all its prerequisites are completed: those of its
/// own context and, if any, those it has in other contexts (the long-lived
/// tasks it depends on, which live in a context of their own).
/// For long-lived prerequisites, being "warmed up" counts as ready for dependents.
///
/// At most `task_concurrency` processes run at once, across all contexts.
/// Long-lived tasks, script-less tasks, and tasks blocked on a nested run
/// (see `TaskGraph::context_callers`) don't count toward the limit.
///
/// This runs after every state-changing coordinator command, so it must stay
/// cheap on large graphs: the set of satisfied tasks is computed once per
/// pass, and prerequisites are checked against it without allocating.
pub fn find_ready_tasks(
    graph: &TaskGraph,
    running: &HashSet<ContextualTaskId>,
    task_concurrency: usize,
) -> Vec<ContextualTaskId> {
    let mut ready = Vec::new();

    // Tasks whose dependents may start: completed ones, and long-lived ones
    // once warmed up.
    let mut satisfied: HashSet<TaskKey<'_>>
        = HashSet::new();

    for (ctx_task_id, info) in &graph.tasks {
        let is_satisfied = match info.state {
            TaskState::Completed => true,
            TaskState::Failed | TaskState::Cancelled => false,
            _ => info.warm_up_complete && graph.is_long_lived(ctx_task_id),
        };

        if is_satisfied {
            satisfied.insert((&ctx_task_id.task_id, ctx_task_id.context_id.as_str()));
        }
    }

    let blocked_callers: HashSet<&ContextualTaskId>
        = graph.context_callers.values().collect();

    let running_count
        = running.iter()
            .filter(|id| !graph.is_long_lived(id) && !blocked_callers.contains(id))
            .count();

    let mut available_slots
        = task_concurrency.max(1).saturating_sub(running_count);

    for (ctx_task_id, prepared) in &graph.prepared {
        // Skip if already completed, failed, finished, or running
        let task_state = graph.get_state(ctx_task_id);
        if task_state.is_terminal()
            || task_state.is_script_finished()
            || running.contains(ctx_task_id)
        {
            continue;
        }

        let takes_slot
            = !prepared.script.is_empty() && !prepared.is_long_lived;

        if takes_slot && available_slots == 0 {
            continue;
        }

        let Some(prerequisites) = graph.prerequisites_of(&ctx_task_id.task_id, &ctx_task_id.context_id) else {
            continue;
        };

        let context_id
            = ctx_task_id.context_id.as_str();

        let all_prereqs_ready = prerequisites.iter()
            .all(|prereq| satisfied.contains(&(prereq, context_id)));

        if !all_prereqs_ready {
            continue;
        }

        let all_cross_context_prereqs_ready = graph.cross_context_prerequisites_of(ctx_task_id).iter()
            .all(|prereq| satisfied.contains(&(&prereq.task_id, prereq.context_id.as_str())));

        if !all_cross_context_prereqs_ready {
            continue;
        }

        if takes_slot {
            available_slots -= 1;
        }

        ready.push(ctx_task_id.clone());
    }

    ready
}

/// Find tasks that should be marked as failed because a prerequisite failed.
pub fn find_tasks_to_fail(
    graph: &TaskGraph,
    running: &HashSet<ContextualTaskId>,
) -> Vec<ContextualTaskId> {
    let failed: HashSet<TaskKey<'_>>
        = graph.tasks.iter()
            .filter(|(_, info)| matches!(info.state, TaskState::Failed | TaskState::Cancelled))
            .map(|(ctx_task_id, _)| (&ctx_task_id.task_id, ctx_task_id.context_id.as_str()))
            .collect();

    // Happy path: nothing failed, nothing to propagate
    if failed.is_empty() {
        return Vec::new();
    }

    let mut to_fail = Vec::new();

    for ctx_task_id in graph.prepared.keys() {
        // Skip if already completed, failed, script finished (e.g. waiting for subtasks), or running
        let task_state = graph.get_state(ctx_task_id);
        if task_state.is_terminal() || task_state.is_script_finished() || running.contains(ctx_task_id) {
            continue;
        }

        let Some(prerequisites) = graph.prerequisites_of(&ctx_task_id.task_id, &ctx_task_id.context_id) else {
            continue;
        };

        let context_id
            = ctx_task_id.context_id.as_str();

        // Check if any prerequisite failed or was cancelled (in the same context)
        let any_prereq_failed = prerequisites.iter()
            .any(|prereq| failed.contains(&(prereq, context_id)));

        let any_cross_context_prereq_failed = graph.cross_context_prerequisites_of(ctx_task_id).iter()
            .any(|prereq| failed.contains(&(&prereq.task_id, prereq.context_id.as_str())));

        if any_prereq_failed || any_cross_context_prereq_failed {
            to_fail.push(ctx_task_id.clone());
        }
    }

    to_fail
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use zpm_primitives::Ident;
    use zpm_tasks::TaskName;
    use zpm_utils::Path;

    use super::*;
    use crate::daemon::scheduler::PreparedTask;

    fn task_id(name: &str) -> TaskId {
        TaskId {
            workspace: Ident::new("test-package"),
            task_name: TaskName::new(name).unwrap(),
        }
    }

    /// Schedule a task in a context, waiting for the given tasks there.
    fn schedule(graph: &mut TaskGraph, context_id: &str, name: &str, prerequisites: &[&str]) -> ContextualTaskId {
        let ctx_task_id
            = ContextualTaskId::new(task_id(name), context_id.to_string());

        graph.context_prerequisites
            .entry(context_id.to_string())
            .or_default()
            .insert(task_id(name), prerequisites.iter().map(|name| task_id(name)).collect());

        graph.prepared.insert(ctx_task_id.clone(), PreparedTask {
            script: "true".to_string(),
            cwd: Path::new(),
            env: BTreeMap::new(),
            prefix: String::new(),
            args: vec![],
            is_long_lived: false,
        });

        ctx_task_id
    }

    #[test]
    fn prerequisites_only_apply_to_the_context_that_resolved_them() {
        let mut graph
            = TaskGraph::new();

        // A run of `x: a b` orders `b` after `a`; a run of `b` alone doesn't
        // schedule `a`, and must not wait for it
        let a_in_first
            = schedule(&mut graph, "first", "a", &[]);
        let b_in_first
            = schedule(&mut graph, "first", "b", &["a"]);
        let b_in_second
            = schedule(&mut graph, "second", "b", &[]);

        schedule(&mut graph, "first", "x", &["a", "b"]);

        let ready
            = find_ready_tasks(&graph, &HashSet::new(), 10);

        assert_eq!(ready, vec![a_in_first.clone(), b_in_second.clone()]);

        graph.mark_failed(&a_in_first);

        let to_fail
            = find_tasks_to_fail(&graph, &HashSet::new());

        assert!(to_fail.contains(&b_in_first));
        assert!(!to_fail.contains(&b_in_second));
    }
}
