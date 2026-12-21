use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use serde::Serialize;
use zpm_primitives::{Ident, IdentGlob};
use zpm_utils::scc_tarjan_pearce;

use crate::ast::{Dependency, Task, TaskFile, TaskId};
use crate::attributes::check_attributes;
use crate::error::{Error, OrderConstraint};

#[derive(Debug, Clone, Serialize)]
pub struct ResolvedTasks {
    pub tasks: BTreeMap<TaskId, Vec<TaskId>>,
    pub task_files: BTreeMap<Ident, TaskFile>,
}

pub fn resolve<F, G, D>(
    root_task: &TaskId,
    get_task_file: F,
    resolve_ident_glob: G,
    is_dependency: D,
) -> Result<ResolvedTasks, Error>
where
    F: Fn(&Ident, Option<&str>) -> Result<Option<TaskFile>, Error>,
    G: Fn(&IdentGlob, &Ident) -> Result<Vec<Ident>, Error>,
    D: Fn(&Ident, &Ident) -> bool,
{
    resolve_many(std::slice::from_ref(root_task), get_task_file, resolve_ident_glob, is_dependency)
}

/// Resolve multiple root tasks at once into a single deduplicated graph
/// (used when running a task across many workspaces).
///
/// `get_task_file` returns `Ok(None)` for a workspace that has no taskfile
/// (at the given path, when there is one), and fails for a workspace that
/// doesn't exist: the former only means that the workspace has no tasks.
///
/// `resolve_ident_glob` returns the workspaces that a `pattern:task`
/// dependency of the given workspace refers to. A pattern with wildcards
/// selects among the workspaces whose tasks can be depended on; one without
/// names a workspace, and the callback fails if its tasks can't be.
pub fn resolve_many<F, G, D>(
    root_tasks: &[TaskId],
    get_task_file: F,
    resolve_ident_glob: G,
    is_dependency: D,
) -> Result<ResolvedTasks, Error>
where
    F: Fn(&Ident, Option<&str>) -> Result<Option<TaskFile>, Error>,
    G: Fn(&IdentGlob, &Ident) -> Result<Vec<Ident>, Error>,
    D: Fn(&Ident, &Ident) -> bool,
{
    resolve_many_detached(root_tasks, get_task_file, resolve_ident_glob, is_dependency, |_| false)
}

/// Like `resolve_many`, but the tasks matching `is_detached` only bring
/// their own dependencies when they are roots. Such tasks run as instances
/// shared between runs, each started on its own: as the dependency of
/// another task they are listed in the graph, ordered after the siblings
/// preceding them, but what they depend on is left to the resolution that
/// has them as roots. Cycles are still detected through them.
pub fn resolve_many_detached<F, G, D, S>(
    root_tasks: &[TaskId],
    get_task_file: F,
    resolve_ident_glob: G,
    is_dependency: D,
    is_detached: S,
) -> Result<ResolvedTasks, Error>
where
    F: Fn(&Ident, Option<&str>) -> Result<Option<TaskFile>, Error>,
    G: Fn(&IdentGlob, &Ident) -> Result<Vec<Ident>, Error>,
    D: Fn(&Ident, &Ident) -> bool,
    S: Fn(&Task) -> bool,
{
    let load_task_file_with_includes = |workspace: &Ident, task_files_cache: &mut BTreeMap<Ident, TaskFile>| -> Result<(), Error> {
        if task_files_cache.contains_key(workspace) {
            return Ok(());
        }

        let Some(mut tf) = get_task_file(workspace, None)? else {
            return Ok(());
        };

        for include in &tf.includes.clone() {
            if !is_dependency(workspace, &include.ident) {
                return Err(Error::IncludeNotDependency {
                    workspace: workspace.clone(),
                    include_ident: include.ident.clone(),
                });
            }

            let included_tf
                = get_task_file(&include.ident, include.path.as_deref())?
                    .ok_or_else(|| Error::IncludeLoadError {
                    workspace: include.ident.clone(),
                    path: include.path.clone().unwrap_or_else(|| "taskfile".to_string()),
                })?;

            for (task_name, task) in included_tf.tasks {
                tf.tasks.entry(task_name).or_insert(task);
            }
        }

        task_files_cache.insert(workspace.clone(), tf);
        Ok(())
    };

    let mut task_data: BTreeMap<TaskId, Vec<(TaskId, bool, usize)>>
        = BTreeMap::new();

    let mut graph: BTreeMap<TaskId, BTreeSet<TaskId>>
        = BTreeMap::new();

    let mut to_visit: Vec<TaskId>
        = Vec::new();

    let mut visited: HashSet<TaskId>
        = HashSet::new();

    let mut task_files: BTreeMap<Ident, TaskFile>
        = BTreeMap::new();

    to_visit.extend(root_tasks.iter().rev().cloned());

    while let Some(task_id) = to_visit.pop() {
        if visited.contains(&task_id) {
            continue;
        }
        visited.insert(task_id.clone());

        load_task_file_with_includes(&task_id.workspace, &mut task_files)?;

        // A workspace without taskfile has no entry: it has no tasks
        let task
            = task_files
            .get(&task_id.workspace)
            .and_then(|task_file| task_file.tasks.get(task_id.task_name.as_str()))
            .ok_or_else(|| Error::TaskNotFound {
                workspace: task_id.workspace.clone(),
                task_name: task_id.task_name.clone(),
            })?;

        check_attributes(&task_id, task)?;

        let dependencies
            = task.dependencies.clone();

        // Each entry is (task, parallel, group). Tasks expanded from a single
        // glob dependency (such as `*:build`) share a group: they form one
        // barrier together, since ordering them against each other would
        // contradict their own dependency edges (and deadlock on diamonds).
        let mut deps_with_parallel: Vec<(TaskId, bool, usize)>
            = Vec::new();

        let mut all_deps: BTreeSet<TaskId>
            = BTreeSet::new();

        for (group, dep) in dependencies.iter().enumerate() {
            match dep {
                Dependency::Local { name, parallel } => {
                    let dep_id = TaskId {
                        workspace: task_id.workspace.clone(),
                        task_name: name.clone(),
                    };
                    deps_with_parallel.push((dep_id.clone(), *parallel, group));
                    all_deps.insert(dep_id.clone());
                    if !visited.contains(&dep_id) {
                        to_visit.push(dep_id);
                    }
                }
                Dependency::External { ident_glob, task_name, parallel } => {
                    let matching_workspaces
                        = resolve_ident_glob(ident_glob, &task_id.workspace)?;

                    // A glob selects, among the workspaces it matches, the
                    // ones that have the task. A reference without wildcard
                    // names one task, which has to exist just like a local
                    // dependency (visiting it reports it otherwise).
                    let is_glob
                        = ident_glob.as_ident().is_none();

                    for ws in matching_workspaces {
                        if is_glob {
                            if !task_files.contains_key(&ws) {
                                if load_task_file_with_includes(&ws, &mut task_files).is_err() {
                                    continue;
                                }
                            }

                            let has_task
                                = task_files.get(&ws)
                                    .map_or(false, |ws_task_file| ws_task_file.tasks.contains_key(task_name.as_str()));

                            if !has_task {
                                continue;
                            }
                        }

                        let dep_id = TaskId {
                            workspace: ws.clone(),
                            task_name: task_name.clone(),
                        };

                        // A glob can match a task that the list already
                        // names (`pkg:build *:build`); it keeps its first
                        // position rather than being ordered after itself
                        if all_deps.contains(&dep_id) {
                            continue;
                        }

                        deps_with_parallel.push((dep_id.clone(), *parallel, group));
                        all_deps.insert(dep_id.clone());
                        if !visited.contains(&dep_id) {
                            to_visit.push(dep_id);
                        }
                    }
                }
            }
        }

        task_data.insert(task_id.clone(), deps_with_parallel);
        graph.insert(task_id, all_deps);
    }

    let sccs
        = scc_tarjan_pearce(&graph);

    for scc in &sccs {
        if scc.len() > 1 {
            return Err(Error::CycleDetected(scc.clone()));
        }

        if scc.len() == 1 {
            let task_id = &scc[0];
            if let Some(deps) = graph.get(task_id) {
                if deps.contains(task_id) {
                    return Err(Error::CycleDetected(scc.clone()));
                }
            }
        }
    }

    let detached: HashSet<TaskId>
        = graph.keys()
            .filter(|task_id| {
                task_files.get(&task_id.workspace)
                    .and_then(|task_file| task_file.tasks.get(task_id.task_name.as_str()))
                    .is_some_and(|task| is_detached(task))
            })
            .filter(|task_id| !root_tasks.contains(task_id))
            .cloned()
            .collect();

    // The tasks of this graph: what the roots reach without going through
    // a detached task
    let mut included: HashSet<TaskId>
        = HashSet::new();

    let mut to_include: Vec<&TaskId>
        = root_tasks.iter().collect();

    while let Some(task_id) = to_include.pop() {
        if !included.insert(task_id.clone()) || detached.contains(task_id) {
            continue;
        }

        if let Some(deps) = graph.get(task_id) {
            to_include.extend(deps.iter());
        }
    }

    // The lists of the detached tasks are ordered by the resolutions that
    // have them as roots
    task_data.retain(|task_id, _| included.contains(task_id) && !detached.contains(task_id));

    // On top of waiting for its dependencies, each task waits for the ones
    // listed before it by the tasks that depend on it sequentially
    let mut happens_before: BTreeMap<TaskId, BTreeSet<TaskId>>
        = BTreeMap::new();

    for task_id in graph.keys().filter(|task_id| included.contains(*task_id)) {
        happens_before.insert(task_id.clone(), BTreeSet::new());
    }

    for (task_id, deps_with_parallel) in &task_data {
        let phases
            = build_dependency_phases(deps_with_parallel.clone());

        let mut barrier: BTreeSet<TaskId>
            = BTreeSet::new();

        for phase in &phases {
            for dep in phase {
                if let Some(entry) = happens_before.get_mut(dep) {
                    entry.extend(barrier.clone());
                }
            }

            barrier.extend(phase.iter().cloned());
        }

        if let Some(entry) = happens_before.get_mut(task_id) {
            entry.extend(barrier);
        }
    }

    // The dependencies have no cycle, so one in what the tasks wait for
    // comes from a list whose order contradicts the rest of the graph;
    // none of these tasks could ever start.
    let sccs
        = scc_tarjan_pearce(&happens_before);

    if let Some(scc) = sccs.iter().find(|scc| scc.len() > 1) {
        return Err(explain_order_conflict(scc, &graph, &happens_before, &task_data));
    }

    let sorted: Vec<TaskId>
        = sccs.into_iter().map(|mut scc| scc.pop().unwrap()).collect();

    for task_id in sorted.iter() {
        let direct_deps: BTreeSet<TaskId>
            = happens_before.get(task_id).cloned().unwrap_or_default();

        let mut all_deps
            = BTreeSet::new();

        for dep in &direct_deps {
            all_deps.insert(dep.clone());
            if let Some(dep_deps) = happens_before.get(dep) {
                all_deps.extend(dep_deps.clone());
            }
        }

        happens_before.insert(task_id.clone(), all_deps);
    }

    let tasks: BTreeMap<TaskId, Vec<TaskId>>
        = happens_before
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect();

    Ok(ResolvedTasks { tasks, task_files })
}

/// Describe a cycle between tasks that wait for each other because of the
/// order of a sequential list: find such a list, and why its order can't be
/// followed.
fn explain_order_conflict(
    cycle: &[TaskId],
    graph: &BTreeMap<TaskId, BTreeSet<TaskId>>,
    happens_before: &BTreeMap<TaskId, BTreeSet<TaskId>>,
    task_data: &BTreeMap<TaskId, Vec<(TaskId, bool, usize)>>,
) -> Error {
    let depends_on = |task: &TaskId, dependency: &TaskId| {
        graph.get(task).map_or(false, |deps| deps.contains(dependency))
    };

    // Find a task whose dependencies are listed in an order that puts a
    // matching (first, second) pair of them one after the other
    let find_list = |is_candidate: &dyn Fn(&TaskId, &TaskId) -> bool| {
        for (task_id, deps_with_parallel) in task_data {
            let mut barrier: Vec<TaskId>
                = Vec::new();

            for phase in build_dependency_phases(deps_with_parallel.clone()) {
                for second in &phase {
                    if let Some(first) = barrier.iter().find(|first| is_candidate(first, second)) {
                        return Some((task_id.clone(), first.clone(), second.clone()));
                    }
                }

                barrier.extend(phase);
            }
        }

        None
    };

    // The cycle goes through an order that only comes from a list
    let conflict
        = find_list(&|first, second| cycle.contains(first) && cycle.contains(second) && !depends_on(second, first));

    let Some((task, first, second)) = conflict else {
        return Error::CycleDetected(cycle.to_vec());
    };

    // `second` waits for `first` then; follow what the tasks wait for from
    // `first` to `second` to tell why it can't
    let mut previous: BTreeMap<TaskId, TaskId>
        = BTreeMap::new();

    let mut queue
        = VecDeque::from([first.clone()]);

    while let Some(current) = queue.pop_front() {
        if current == second {
            break;
        }

        for next in happens_before.get(&current).into_iter().flatten() {
            if cycle.contains(next) && *next != first && !previous.contains_key(next) {
                previous.insert(next.clone(), current.clone());
                queue.push_back(next.clone());
            }
        }
    }

    let mut constraints
        = Vec::new();

    let mut after
        = second.clone();

    while let Some(current) = previous.get(&after) {
        let listed_by = match depends_on(current, &after) {
            true => None,
            false => find_list(&|first, second| *first == after && second == current).map(|(task_id, _, _)| task_id),
        };

        constraints.push(OrderConstraint {
            task: current.clone(),
            after: after.clone(),
            listed_by,
        });

        after = current.clone();
    }

    constraints.reverse();

    Error::OrderConflict { task, first, second, constraints }
}

fn build_dependency_phases(deps: Vec<(TaskId, bool, usize)>) -> Vec<Vec<TaskId>> {
    if deps.is_empty() {
        return Vec::new();
    }

    let mut phases: Vec<Vec<TaskId>>
        = Vec::new();

    let mut current_parallel_group: Vec<TaskId>
        = Vec::new();

    let mut previous_group
        = None;

    for (task_id, parallel, group) in deps {
        if parallel {
            current_parallel_group.push(task_id);
        } else {
            if !current_parallel_group.is_empty() {
                phases.push(std::mem::take(&mut current_parallel_group));
            }

            // Sequential siblings expanded from the same dependency share a
            // phase rather than being chained in arbitrary (alphabetical) order
            match phases.last_mut() {
                Some(last) if previous_group == Some(group) => {
                    last.push(task_id);
                },

                _ => {
                    phases.push(vec![task_id]);
                },
            }
        }

        previous_group
            = Some(group);
    }

    if !current_parallel_group.is_empty() {
        phases.push(current_parallel_group);
    }

    phases
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Attribute, Include, Task, TaskName};
    use crate::attributes::{is_persistent_task, PERSISTENT_ATTRIBUTE};

    fn task_name(name: &str) -> TaskName {
        TaskName::new(name).unwrap()
    }

    fn make_task(deps: Vec<(&str, bool)>) -> Task {
        Task {
            attributes: Vec::new(),
            dependencies: deps
                .into_iter()
                .map(|(d, parallel)| Dependency::Local {
                    name: task_name(d),
                    parallel,
                })
                .collect(),
            script: Vec::new(),
        }
    }

    fn make_simple_task(deps: Vec<&str>) -> Task {
        make_task(deps.into_iter().map(|d| (d, false)).collect())
    }

    fn task_id(ws: &Ident, name: &str) -> TaskId {
        TaskId {
            workspace: ws.clone(),
            task_name: task_name(name),
        }
    }

    fn single_workspace_getter(
        ws: Ident,
        task_file: TaskFile,
    ) -> impl Fn(&Ident, Option<&str>) -> Result<Option<TaskFile>, Error> {
        move |ident, _path| {
            if *ident == ws {
                Ok(Some(task_file.clone()))
            } else {
                Err(Error::WorkspaceNotFound(ident.clone()))
            }
        }
    }

    fn no_external_deps(_: &IdentGlob, _: &Ident) -> Result<Vec<Ident>, Error> {
        Ok(vec![])
    }

    fn no_includes(_workspace: &Ident, _include_ident: &Ident) -> bool {
        false
    }

    fn make_task_file(tasks: BTreeMap<TaskName, Task>) -> TaskFile {
        TaskFile {
            includes: Vec::new(),
            tasks,
        }
    }

    #[test]
    fn test_resolve_simple_task() {
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("build"), make_simple_task(vec![]));
        let task_file = make_task_file(tasks);

        let ws = Ident::new("my-package");
        let result = resolve(
            &task_id(&ws, "build"),
            single_workspace_getter(ws.clone(), task_file),
            no_external_deps,
            no_includes,
        )
        .unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&ws, "build"), vec![]);

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_resolve_with_sequential_dependencies() {
        // c: a b (sequential)
        // Result: a: [], b: [a], c: [a, b]
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("c"), make_simple_task(vec!["a", "b"]));
        tasks.insert(task_name("a"), make_simple_task(vec![]));
        tasks.insert(task_name("b"), make_simple_task(vec![]));
        let task_file = make_task_file(tasks);

        let ws = Ident::new("my-package");
        let result = resolve(
            &task_id(&ws, "c"),
            single_workspace_getter(ws.clone(), task_file),
            no_external_deps,
            no_includes,
        )
        .unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&ws, "a"), vec![]);
        expected.insert(task_id(&ws, "b"), vec![task_id(&ws, "a")]);
        expected.insert(task_id(&ws, "c"), vec![task_id(&ws, "a"), task_id(&ws, "b")]);

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_resolve_with_parallel_dependencies() {
        // e: a b& c& d
        // Result: a: [], b: [a], c: [a], d: [a, b, c], e: [a, b, c, d]
        let mut tasks = BTreeMap::new();
        tasks.insert(
            task_name("e"),
            make_task(vec![("a", false), ("b", true), ("c", true), ("d", false)]),
        );
        tasks.insert(task_name("a"), make_simple_task(vec![]));
        tasks.insert(task_name("b"), make_simple_task(vec![]));
        tasks.insert(task_name("c"), make_simple_task(vec![]));
        tasks.insert(task_name("d"), make_simple_task(vec![]));
        let task_file = make_task_file(tasks);

        let ws = Ident::new("my-package");
        let result = resolve(
            &task_id(&ws, "e"),
            single_workspace_getter(ws.clone(), task_file),
            no_external_deps,
            no_includes,
        )
        .unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&ws, "a"), vec![]);
        expected.insert(task_id(&ws, "b"), vec![task_id(&ws, "a")]);
        expected.insert(task_id(&ws, "c"), vec![task_id(&ws, "a")]);
        expected.insert(
            task_id(&ws, "d"),
            vec![task_id(&ws, "a"), task_id(&ws, "b"), task_id(&ws, "c")],
        );
        expected.insert(
            task_id(&ws, "e"),
            vec![
                task_id(&ws, "a"),
                task_id(&ws, "b"),
                task_id(&ws, "c"),
                task_id(&ws, "d"),
            ],
        );

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_resolve_all_parallel() {
        // build: lint& typecheck& (both parallel)
        // Result: lint: [], typecheck: [], build: [lint, typecheck]
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("build"), make_task(vec![("lint", true), ("typecheck", true)]));
        tasks.insert(task_name("lint"), make_simple_task(vec![]));
        tasks.insert(task_name("typecheck"), make_simple_task(vec![]));
        let task_file = make_task_file(tasks);

        let ws = Ident::new("my-package");
        let result = resolve(
            &task_id(&ws, "build"),
            single_workspace_getter(ws.clone(), task_file),
            no_external_deps,
            no_includes,
        )
        .unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&ws, "lint"), vec![]);
        expected.insert(task_id(&ws, "typecheck"), vec![]);
        expected.insert(
            task_id(&ws, "build"),
            vec![task_id(&ws, "lint"), task_id(&ws, "typecheck")],
        );

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_resolve_chain() {
        // deploy: build, build: lint
        // Result: lint: [], build: [lint], deploy: [build, lint]
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("deploy"), make_simple_task(vec!["build"]));
        tasks.insert(task_name("build"), make_simple_task(vec!["lint"]));
        tasks.insert(task_name("lint"), make_simple_task(vec![]));
        let task_file = make_task_file(tasks);

        let ws = Ident::new("my-package");
        let result = resolve(
            &task_id(&ws, "deploy"),
            single_workspace_getter(ws.clone(), task_file),
            no_external_deps,
            no_includes,
        )
        .unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&ws, "lint"), vec![]);
        expected.insert(task_id(&ws, "build"), vec![task_id(&ws, "lint")]);
        expected.insert(
            task_id(&ws, "deploy"),
            vec![task_id(&ws, "build"), task_id(&ws, "lint")],
        );

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_detect_cycle() {
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("a"), make_simple_task(vec!["b"]));
        tasks.insert(task_name("b"), make_simple_task(vec!["c"]));
        tasks.insert(task_name("c"), make_simple_task(vec!["a"]));
        let task_file = make_task_file(tasks);

        let ws = Ident::new("my-package");
        let result = resolve(
            &task_id(&ws, "a"),
            single_workspace_getter(ws.clone(), task_file),
            no_external_deps,
            no_includes,
        );

        match result {
            Err(Error::CycleDetected(cycle)) => {
                assert_eq!(cycle.len(), 3);
                let names: Vec<_> = cycle.iter().map(|t| t.task_name.as_str()).collect();
                assert!(names.contains(&"a"));
                assert!(names.contains(&"b"));
                assert!(names.contains(&"c"));
            }
            _ => panic!("Expected CycleDetected error"),
        }
    }

    #[test]
    fn test_detect_self_referential_cycle() {
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("a"), make_simple_task(vec!["a"]));
        let task_file = make_task_file(tasks);

        let ws = Ident::new("my-package");
        let result = resolve(
            &task_id(&ws, "a"),
            single_workspace_getter(ws.clone(), task_file),
            no_external_deps,
            no_includes,
        );

        match result {
            Err(Error::CycleDetected(cycle)) => {
                assert_eq!(cycle.len(), 1);
                assert_eq!(cycle[0].task_name, "a");
            }
            _ => panic!("Expected CycleDetected error"),
        }
    }

    fn resolve_local(tasks: Vec<(&str, Vec<(&str, bool)>)>, root: &str) -> Result<ResolvedTasks, Error> {
        let ws = Ident::new("my-package");

        let tasks: BTreeMap<TaskName, Task>
            = tasks.into_iter().map(|(name, deps)| (task_name(name), make_task(deps))).collect();

        resolve(
            &task_id(&ws, root),
            single_workspace_getter(ws.clone(), make_task_file(tasks)),
            no_external_deps,
            no_includes,
        )
    }

    #[test]
    fn test_order_contradicting_dependency() {
        // The list wants b then a, but b itself needs a
        let ws = Ident::new("my-package");

        let result = resolve_local(vec![
            ("build", vec![("b", false), ("a", false)]),
            ("b", vec![("a", false)]),
            ("a", vec![]),
        ], "build");

        match result {
            Err(Error::OrderConflict { task, first, second, constraints }) => {
                assert_eq!(task, task_id(&ws, "build"));
                assert_eq!(first, task_id(&ws, "b"));
                assert_eq!(second, task_id(&ws, "a"));

                assert_eq!(constraints, vec![OrderConstraint {
                    task: task_id(&ws, "b"),
                    after: task_id(&ws, "a"),
                    listed_by: None,
                }]);
            }
            _ => panic!("Expected OrderConflict error"),
        }
    }

    #[test]
    fn test_order_contradicting_transitive_dependency() {
        // The list wants c then a, but c needs b, which needs a
        let ws = Ident::new("my-package");

        let error = resolve_local(vec![
            ("build", vec![("c", false), ("a", false)]),
            ("c", vec![("b", false)]),
            ("b", vec![("a", false)]),
            ("a", vec![]),
        ], "build").unwrap_err();

        match &error {
            Error::OrderConflict { constraints, .. } => {
                assert_eq!(constraints, &vec![
                    OrderConstraint { task: task_id(&ws, "c"), after: task_id(&ws, "b"), listed_by: None },
                    OrderConstraint { task: task_id(&ws, "b"), after: task_id(&ws, "a"), listed_by: None },
                ]);
            }
            _ => panic!("Expected OrderConflict error"),
        }

        assert_eq!(
            error.to_string(),
            "Task 'my-package:build' lists 'my-package:c' before 'my-package:a', but 'my-package:c' depends on 'my-package:b' and 'my-package:b' depends on 'my-package:a'",
        );
    }

    #[test]
    fn test_order_contradicting_another_list() {
        // x wants a then b, y wants b then a
        let error = resolve_local(vec![
            ("build", vec![("x", true), ("y", true)]),
            ("x", vec![("a", false), ("b", false)]),
            ("y", vec![("b", false), ("a", false)]),
            ("a", vec![]),
            ("b", vec![]),
        ], "build").unwrap_err();

        assert_eq!(
            error.to_string(),
            "Task 'my-package:x' lists 'my-package:a' before 'my-package:b', but 'my-package:y' lists 'my-package:b' before 'my-package:a'",
        );
    }

    #[test]
    fn test_order_repeating_dependency() {
        // The list wants a then b, which b needs anyway
        let ws = Ident::new("my-package");

        let result = resolve_local(vec![
            ("build", vec![("a", false), ("b", false)]),
            ("b", vec![("a", false)]),
            ("a", vec![]),
        ], "build").unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&ws, "a"), vec![]);
        expected.insert(task_id(&ws, "b"), vec![task_id(&ws, "a")]);
        expected.insert(task_id(&ws, "build"), vec![task_id(&ws, "a"), task_id(&ws, "b")]);

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_order_is_transitive() {
        // b waits for z because of the list, hence for what z depends on
        let ws = Ident::new("my-package");

        let result = resolve_local(vec![
            ("build", vec![("z", false), ("b", false)]),
            ("z", vec![("z1", false)]),
            ("z1", vec![("z2", false)]),
            ("z2", vec![]),
            ("b", vec![]),
        ], "build").unwrap();

        assert_eq!(
            result.tasks[&task_id(&ws, "b")],
            vec![task_id(&ws, "z"), task_id(&ws, "z1"), task_id(&ws, "z2")],
        );
    }

    #[test]
    fn test_glob_matching_a_named_dependency() {
        // `lib:build *:build`: the glob matches lib again, which must not
        // end up waiting for itself
        let app = Ident::new("app");
        let lib = Ident::new("lib");
        let other = Ident::new("other");

        let external = |glob: &str| Dependency::External {
            ident_glob: IdentGlob::new(glob).unwrap(),
            task_name: task_name("build"),
            parallel: false,
        };

        let mut app_tasks = BTreeMap::new();
        app_tasks.insert(task_name("build"), Task {
            attributes: Vec::new(),
            dependencies: vec![external("lib"), external("*")],
            script: Vec::new(),
        });

        let mut dep_tasks = BTreeMap::new();
        dep_tasks.insert(task_name("build"), make_simple_task(vec![]));

        let app_task_file = make_task_file(app_tasks);
        let dep_task_file = make_task_file(dep_tasks);

        let result = resolve(
            &task_id(&app, "build"),
            |ident, _path| match *ident == app {
                true => Ok(Some(app_task_file.clone())),
                false => Ok(Some(dep_task_file.clone())),
            },
            |glob, _context| Ok(vec![lib.clone(), other.clone()].into_iter().filter(|ident| glob.check(ident)).collect()),
            no_includes,
        )
        .unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&lib, "build"), vec![]);
        expected.insert(task_id(&other, "build"), vec![task_id(&lib, "build")]);
        expected.insert(task_id(&app, "build"), vec![task_id(&lib, "build"), task_id(&other, "build")]);

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_task_not_found() {
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("build"), make_simple_task(vec![]));
        let task_file = make_task_file(tasks);

        let ws = Ident::new("my-package");
        let result = resolve(
            &task_id(&ws, "nonexistent"),
            single_workspace_getter(ws.clone(), task_file),
            no_external_deps,
            no_includes,
        );

        assert!(matches!(result, Err(Error::TaskNotFound { .. })));
    }

    #[test]
    fn test_workspace_not_found() {
        let ws = Ident::new("my-package");
        let result = resolve(
            &task_id(&ws, "build"),
            |ident, _| Err(Error::WorkspaceNotFound(ident.clone())),
            no_external_deps,
            no_includes,
        );

        assert!(matches!(result, Err(Error::WorkspaceNotFound(_))));
    }

    fn external_dependency(glob: &str, name: &str) -> Dependency {
        Dependency::External {
            ident_glob: IdentGlob::new(glob).unwrap(),
            task_name: task_name(name),
            parallel: false,
        }
    }

    /// An `app` workspace whose `build` task has the given dependency, and a
    /// `lib` workspace that only declares a `build` task.
    fn resolve_app_build(dependency: Dependency) -> Result<ResolvedTasks, Error> {
        let app = Ident::new("app");
        let lib = Ident::new("lib");

        let mut app_tasks = BTreeMap::new();
        app_tasks.insert(task_name("build"), Task {
            attributes: Vec::new(),
            dependencies: vec![dependency],
            script: Vec::new(),
        });

        let mut lib_tasks = BTreeMap::new();
        lib_tasks.insert(task_name("build"), make_simple_task(vec![]));

        let app_task_file = make_task_file(app_tasks);
        let lib_task_file = make_task_file(lib_tasks);

        resolve(
            &task_id(&app, "build"),
            |ident, _path| match ident.as_str() {
                "app" => Ok(Some(app_task_file.clone())),
                "lib" => Ok(Some(lib_task_file.clone())),
                _ => Err(Error::WorkspaceNotFound(ident.clone())),
            },
            |glob, _context| Ok(vec![lib.clone()].into_iter().filter(|ident| glob.check(ident)).collect()),
            no_includes,
        )
    }

    #[test]
    fn test_workspace_reference() {
        let app = Ident::new("app");
        let lib = Ident::new("lib");

        let result = resolve_app_build(external_dependency("lib", "build")).unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&lib, "build"), vec![]);
        expected.insert(task_id(&app, "build"), vec![task_id(&lib, "build")]);

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_workspace_reference_to_missing_task() {
        // `lib:compile` names a task that `lib` doesn't have
        let result = resolve_app_build(external_dependency("lib", "compile"));

        match result {
            Err(Error::TaskNotFound { workspace, task_name }) => {
                assert_eq!(workspace, Ident::new("lib"));
                assert_eq!(task_name, "compile");
            }
            _ => panic!("Expected TaskNotFound error"),
        }
    }

    #[test]
    fn test_glob_reference_skips_workspaces_without_the_task() {
        // `*:compile` matches `lib`, which is skipped for lack of the task
        let app = Ident::new("app");

        let result = resolve_app_build(external_dependency("*", "compile")).unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&app, "build"), vec![]);

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_unusable_workspace_reference() {
        let ws = Ident::new("app");

        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("build"), Task {
            attributes: Vec::new(),
            dependencies: vec![external_dependency("other", "build")],
            script: Vec::new(),
        });

        let result = resolve(
            &task_id(&ws, "build"),
            single_workspace_getter(ws.clone(), make_task_file(tasks)),
            |glob, context| Err(Error::DependencyNotListed {
                workspace: context.clone(),
                dependency: glob.as_ident().unwrap(),
            }),
            no_includes,
        );

        assert!(matches!(result, Err(Error::DependencyNotListed { .. })));
    }

    #[test]
    fn test_workspace_without_taskfile() {
        // The workspace exists but has no taskfile: the task is what's missing
        let ws = Ident::new("my-package");
        let result = resolve(&task_id(&ws, "build"), |_, _| Ok(None), no_external_deps, no_includes);

        match result {
            Err(Error::TaskNotFound { workspace, task_name }) => {
                assert_eq!(workspace, ws);
                assert_eq!(task_name, "build");
            }
            _ => panic!("Expected TaskNotFound error"),
        }
    }

    #[test]
    fn test_include_without_taskfile() {
        // Including a workspace that has nothing to include stays an error
        let ws = Ident::new("my-package");
        let lib = Ident::new("my-lib");

        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("build"), make_simple_task(vec![]));

        let task_file = TaskFile {
            includes: vec![Include { ident: lib.clone(), path: None }],
            tasks,
        };

        let result = resolve(
            &task_id(&ws, "build"),
            |ident, _| Ok((*ident == ws).then(|| task_file.clone())),
            no_external_deps,
            |_, _| true,
        );

        assert!(matches!(result, Err(Error::IncludeLoadError { .. })));
    }

    #[test]
    fn test_diamond_dependency() {
        // build: lint typecheck (sequential)
        // lint: common
        // typecheck: common
        // Result: common: [], lint: [common], typecheck: [common, lint], build: [common, lint, typecheck]
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("build"), make_simple_task(vec!["lint", "typecheck"]));
        tasks.insert(task_name("lint"), make_simple_task(vec!["common"]));
        tasks.insert(task_name("typecheck"), make_simple_task(vec!["common"]));
        tasks.insert(task_name("common"), make_simple_task(vec![]));
        let task_file = make_task_file(tasks);

        let ws = Ident::new("my-package");
        let result = resolve(
            &task_id(&ws, "build"),
            single_workspace_getter(ws.clone(), task_file),
            no_external_deps,
            no_includes,
        )
        .unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&ws, "common"), vec![]);
        expected.insert(task_id(&ws, "lint"), vec![task_id(&ws, "common")]);
        expected.insert(
            task_id(&ws, "typecheck"),
            vec![task_id(&ws, "common"), task_id(&ws, "lint")],
        );
        expected.insert(
            task_id(&ws, "build"),
            vec![
                task_id(&ws, "common"),
                task_id(&ws, "lint"),
                task_id(&ws, "typecheck"),
            ],
        );

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_dependency_phases_grouping() {
        // Test the build_dependency_phases function directly
        let ws = Ident::new("pkg");

        // a b& c& d -> phases [[a], [b, c], [d]]
        let deps = vec![
            (task_id(&ws, "a"), false, 1),
            (task_id(&ws, "b"), true, 2),
            (task_id(&ws, "c"), true, 3),
            (task_id(&ws, "d"), false, 4),
        ];

        let phases = build_dependency_phases(deps);

        assert_eq!(
            phases,
            vec![
                vec![task_id(&ws, "a")],
                vec![task_id(&ws, "b"), task_id(&ws, "c")],
                vec![task_id(&ws, "d")],
            ]
        );
    }

    #[test]
    fn test_dependency_phases_all_parallel() {
        let ws = Ident::new("pkg");

        // a& b& c& -> phases [[a, b, c]]
        let deps = vec![
            (task_id(&ws, "a"), true, 1),
            (task_id(&ws, "b"), true, 2),
            (task_id(&ws, "c"), true, 3),
        ];

        let phases = build_dependency_phases(deps);

        assert_eq!(
            phases,
            vec![vec![task_id(&ws, "a"), task_id(&ws, "b"), task_id(&ws, "c")]]
        );
    }

    #[test]
    fn test_dependency_phases_all_sequential() {
        let ws = Ident::new("pkg");

        // a b c -> phases [[a], [b], [c]]
        let deps = vec![
            (task_id(&ws, "a"), false, 1),
            (task_id(&ws, "b"), false, 2),
            (task_id(&ws, "c"), false, 3),
        ];

        let phases = build_dependency_phases(deps);

        assert_eq!(
            phases,
            vec![
                vec![task_id(&ws, "a")],
                vec![task_id(&ws, "b")],
                vec![task_id(&ws, "c")],
            ]
        );
    }

    #[test]
    fn test_dependency_phases_group_sequential_siblings() {
        let ws = Ident::new("pkg");

        // `*:build` expanding to several workspaces must not chain them
        // against each other: they share one phase
        let deps = vec![
            (task_id(&ws, "a"), false, 1),
            (task_id(&ws, "b"), false, 1),
            (task_id(&ws, "c"), false, 2),
        ];

        let phases = build_dependency_phases(deps);

        assert_eq!(
            phases,
            vec![
                vec![task_id(&ws, "a"), task_id(&ws, "b")],
                vec![task_id(&ws, "c")],
            ]
        );
    }

    fn make_task_with_attribute(name: &str, deps: Vec<&str>) -> Task {
        Task {
            attributes: vec![Attribute {name: name.to_string(), value: None}],
            ..make_simple_task(deps)
        }
    }

    fn make_detached_task(deps: Vec<&str>) -> Task {
        make_task_with_attribute(PERSISTENT_ATTRIBUTE, deps)
    }

    fn resolve_detached(ws: &Ident, root: &str, tasks: BTreeMap<TaskName, Task>) -> Result<ResolvedTasks, Error> {
        resolve_many_detached(
            &[task_id(ws, root)],
            single_workspace_getter(ws.clone(), make_task_file(tasks)),
            no_external_deps,
            no_includes,
            is_persistent_task,
        )
    }

    #[test]
    fn test_detached_dependency_is_listed_without_its_dependencies() {
        // e2e: dev ; dev (detached): build
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("e2e"), make_simple_task(vec!["dev"]));
        tasks.insert(task_name("dev"), make_detached_task(vec!["build"]));
        tasks.insert(task_name("build"), make_simple_task(vec![]));

        let ws = Ident::new("my-package");
        let result = resolve_detached(&ws, "e2e", tasks).unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&ws, "dev"), vec![]);
        expected.insert(task_id(&ws, "e2e"), vec![task_id(&ws, "dev")]);

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_detached_root_brings_its_dependencies() {
        // dev (detached): build db ; db (detached): migrate
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("dev"), make_detached_task(vec!["build", "db"]));
        tasks.insert(task_name("db"), make_detached_task(vec!["migrate"]));
        tasks.insert(task_name("build"), make_simple_task(vec![]));
        tasks.insert(task_name("migrate"), make_simple_task(vec![]));

        let ws = Ident::new("my-package");
        let result = resolve_detached(&ws, "dev", tasks).unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&ws, "build"), vec![]);
        expected.insert(task_id(&ws, "db"), vec![task_id(&ws, "build")]);
        expected.insert(task_id(&ws, "dev"), vec![task_id(&ws, "build"), task_id(&ws, "db")]);

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_detached_dependency_keeps_the_order_of_its_siblings() {
        // e2e: build dev check ; dev (detached): build generate
        // `build` is needed by `e2e` itself; `generate` only by `dev`
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("e2e"), make_simple_task(vec!["build", "dev", "check"]));
        tasks.insert(task_name("dev"), make_detached_task(vec!["build", "generate"]));
        tasks.insert(task_name("build"), make_simple_task(vec![]));
        tasks.insert(task_name("generate"), make_simple_task(vec![]));
        tasks.insert(task_name("check"), make_simple_task(vec![]));

        let ws = Ident::new("my-package");
        let result = resolve_detached(&ws, "e2e", tasks).unwrap();

        let mut expected = BTreeMap::new();
        expected.insert(task_id(&ws, "build"), vec![]);
        expected.insert(task_id(&ws, "dev"), vec![task_id(&ws, "build")]);
        expected.insert(task_id(&ws, "check"), vec![task_id(&ws, "build"), task_id(&ws, "dev")]);
        expected.insert(task_id(&ws, "e2e"), vec![task_id(&ws, "build"), task_id(&ws, "check"), task_id(&ws, "dev")]);

        assert_eq!(result.tasks, expected);
    }

    #[test]
    fn test_detect_cycle_through_detached_tasks() {
        // e2e: dev ; dev (detached): db ; db (detached): dev
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("e2e"), make_simple_task(vec!["dev"]));
        tasks.insert(task_name("dev"), make_detached_task(vec!["db"]));
        tasks.insert(task_name("db"), make_detached_task(vec!["dev"]));

        let ws = Ident::new("my-package");
        let result = resolve_detached(&ws, "e2e", tasks);

        assert!(matches!(result, Err(Error::CycleDetected(_))));
    }

    #[test]
    fn test_reject_renamed_attribute() {
        // e2e: dev ; dev (@long-lived): build
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("e2e"), make_simple_task(vec!["dev"]));
        tasks.insert(task_name("dev"), make_task_with_attribute("long-lived", vec!["build"]));
        tasks.insert(task_name("build"), make_simple_task(vec![]));

        let ws = Ident::new("my-package");

        // Whether the task is the one being run or a dependency of it
        for root in ["dev", "e2e"] {
            let result = resolve_detached(&ws, root, tasks.clone());

            assert!(matches!(&result, Err(Error::RenamedAttribute { task, name, new_name }) if *task == task_id(&ws, "dev") && name == "long-lived" && new_name == PERSISTENT_ATTRIBUTE), "{}", root);
        }
    }

    #[test]
    fn test_reject_unknown_attribute() {
        let mut tasks = BTreeMap::new();
        tasks.insert(task_name("build"), make_task_with_attribute("parallel", vec![]));

        let ws = Ident::new("my-package");
        let result = resolve_detached(&ws, "build", tasks);

        assert!(matches!(&result, Err(Error::UnknownAttribute { task, name }) if *task == task_id(&ws, "build") && name == "parallel"));
    }
}
