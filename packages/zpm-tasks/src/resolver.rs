use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::Serialize;
use zpm_primitives::{Ident, IdentGlob};
use zpm_utils::scc_tarjan_pearce;

use crate::ast::{Dependency, TaskFile, TaskId};
use crate::error::Error;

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

    let mut task_data: HashMap<TaskId, Vec<(TaskId, bool, usize)>>
        = HashMap::new();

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

    let sorted: Vec<TaskId>
        = sccs.into_iter().map(|mut scc| scc.pop().unwrap()).collect();

    let mut happens_before: BTreeMap<TaskId, BTreeSet<TaskId>>
        = BTreeMap::new();

    for task_id in sorted.iter() {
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
    use crate::ast::{Include, Task, TaskName};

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
}
