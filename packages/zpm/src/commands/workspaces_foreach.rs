use std::{collections::{BTreeMap, BTreeSet}, io::{StdoutLock, Write}, ops::ControlFlow, process::{ExitCode, ExitStatus, Stdio}, sync::{Arc, atomic::{AtomicBool, Ordering}}, time::Instant};

use clipanion::{cli, prelude::*};
use futures::{StreamExt, stream::FuturesUnordered};
use zpm_macro_enum::zpm_enum;
use zpm_primitives::Ident;
use zpm_utils::{DataType, Path, ToFileString, ToHumanString, Unit};

use crate::{
    algos::scc_tarjan_pearce, commands::{PartialYarnCli, YarnCli}, error::Error, project::Project, script::read_output_lines, workspace_glob::WorkspaceGlob, workspace_selection::{FollowedDependencies, WorkspaceSelection}
};

/// An SCC island containing workspaces that can be run together,
/// along with external dependencies that must complete first.
#[derive(Debug)]
pub struct TopologicalIsland {
    /// Workspaces in this SCC (can be run in any order within the island)
    pub idents: Vec<Ident>,
    /// Dependencies from other islands that must complete before this island can start
    pub depends_on: BTreeSet<Ident>,
}

/// Selection result that can either be a simple list or topologically ordered islands
pub enum Selection {
    List(Vec<Ident>),
    Topological(Vec<TopologicalIsland>),
}

#[zpm_enum]
#[derive(Debug)]
#[derive_variants(Debug)]
pub enum Limit {
    #[pattern(r"^(?<limit>\d+)$")]
    #[to_file_string(|params| format!("{}", params.limit))]
    #[to_print_string(|params| format!("{}", params.limit))]
    Fixed {
        limit: usize,
    },

    #[literal("unlimited")]
    Unlimited,
}


/// Run a command in multiple workspaces
///
/// This command selects workspaces from the project and runs the given command in each of them. Workspaces can be selected explicitly, by dependency
/// relationship, by change detection, or by include/exclude patterns:
///
/// - `-A,--all` selects every workspace of the project.
///
/// - `-R,--recursive` selects the current workspace and its transitive workspace dependencies (or, combined with `--since`, the changed
///   workspaces and their transitive dependents).
///
/// - `-W,--worktree` selects the current workspace and the workspaces nested in it through its `workspaces` field, recursively.
///
/// - `--from` selects the workspaces matching the given glob patterns (idents or paths) instead of the current workspace, as starting point for
///   `-R,--recursive` and `-W,--worktree`.
///
/// - `--since` selects the workspaces changed since the given ref, or since the refs listed in `changesetBaseRefs` when no ref is given.
///
/// - `--include` and `--exclude` keep or drop the workspaces matching the given glob patterns, and `--no-private` drops private workspaces.
///
/// By default commands run sequentially. Use `-p,--parallel` to run them concurrently (up to `-j,--jobs` at a time, or `-j unlimited`), and
/// `-i,--interlaced` to print their output as it is produced rather than once each command exits. With `-t,--topological`, a command only starts
/// once it has finished in the workspaces the current one depends on (through the dependency kinds set by `--followed-dependencies`);
/// `--topological-dev` always takes both `dependencies` and `devDependencies` into account.
///
/// The lines the commands write to their standard output and to their standard error are both printed on the standard output of
/// `yarn workspaces foreach`, with the same prefix.
///
/// The `-v,--verbose` flag can be passed up to twice: once to prefix output lines with the originating workspace's name, and again to include
/// start/finish/timing log lines. Maximum verbosity is enabled by default in terminal environments.
///
/// Use `-n,--dry-run` to print the workspaces the command would run in, in order, without running it.
///
/// When both `--follow-dependents` and `--follow-dependencies` are set, the dependents are added first and the dependencies are then
/// followed from the whole resulting set, so the selection contains everything needed to build each dependent (equivalent to pnpm's
/// `--filter '...{pkg}...'`).
///
/// If the command is `run` and the script doesn't exist in a workspace, that workspace is skipped.
///
/// ## Examples
///
/// Run the `build` script in every workspace
///
/// `yarn workspaces foreach -A run build`
///
/// Run the `build` script in every workspace, in parallel, building workspace dependencies first
///
/// `yarn workspaces foreach -Apt run build`
///
/// Run the `build` script in two workspaces and all their dependencies, building dependencies first
///
/// `yarn workspaces foreach -Rpt --from '{workspace-a,workspace-b}' run build`
///
/// Publish all public workspaces
///
/// `yarn workspaces foreach -A --no-private npm publish --tolerate-republish`
///
#[cli::command(proxy)]
#[cli::path("workspaces", "foreach")]
#[cli::category("Workspace commands")]
pub struct WorkspacesForeach {
    /// Run the command in every workspace
    #[cli::option("-A,--all", default = false)]
    all: bool,

    /// Start selection from workspaces matching these patterns
    #[cli::option("--from", default = vec![])]
    from: Vec<WorkspaceGlob>,

    /// Select workspaces changed since a ref, or since the configured base refs when no ref is provided
    #[cli::option("--since")]
    since: Option<Option<String>>,

    /// Compare against this ref rather than the working tree when used with `--since`
    #[cli::option("--head")]
    head: Option<String>,

    /// Include workspace dependencies of the selected workspaces
    #[cli::option("-R,--recursive", default = false)]
    recursive: bool,

    /// Include the workspaces nested in the selected workspaces
    #[cli::option("-W,--worktree", default = false)]
    worktree: bool,

    /// Follow dependencies when expanding the workspace selection
    #[cli::option("--follow-dependencies", default = false)]
    follow_dependencies: bool,

    /// Follow dependents when expanding the workspace selection
    #[cli::option("--follow-dependents", default = false)]
    follow_dependents: bool,

    /// Dependency kinds followed by `--follow-dependencies`
    #[cli::option("--followed-dependencies", default = FollowedDependencies::All)]
    followed_dependencies: FollowedDependencies,

    /// Include only workspaces matching these patterns
    #[cli::option("--include", default = vec![])]
    include: Vec<WorkspaceGlob>,

    /// Exclude workspaces matching these patterns
    #[cli::option("--exclude", default = vec![])]
    exclude: Vec<WorkspaceGlob>,

    /// Run commands in parallel
    #[cli::option("-p,--parallel", default = false)]
    is_parallel: bool,

    /// Print output from parallel commands as it is produced
    #[cli::option("-i,--interlaced", default = false)]
    is_interlaced: bool,

    /// Maximum number of parallel jobs, or `unlimited`
    #[cli::option("-j,--jobs", default = FixedLimit {limit: 10}.into())]
    jobs: Limit,

    /// Run workspaces in topological order
    #[cli::option("-t,--topological", default = false)]
    is_topological: bool,

    /// Run workspaces in topological order, taking both regular and dev dependencies into account
    #[cli::option("--topological-dev", default = false)]
    is_topological_dev: bool,

    /// Increase output verbosity; can be repeated
    #[cli::option("-v,--verbose", default = if zpm_utils::is_terminal() {2} else {0}, counter)]
    verbose_level: u8,

    /// Include private workspaces
    #[cli::option("--private", default = true)]
    private: bool,

    /// Print the workspaces the command would run in, without running it
    #[cli::option("-n,--dry-run", default = false)]
    dry_run: bool,

    /// Command to run in each selected workspace
    command: String,

    /// Arguments to pass to the command
    args: Vec<String>,
}

impl WorkspacesForeach {
    pub async fn execute(&self) -> Result<ExitCode, Error> {
        if let Limit::Fixed(params) = &self.jobs {
            if params.limit < 1 {
                return Err(Error::InvalidOptionMin {
                    option: "jobs".to_string(),
                    min: 1,
                    value: params.limit as i64,
                });
            }
        }

        let mut project
            = Project::new(None).await?;

        project.lazy_install().await?;

        let mut args
            = vec![self.command.clone()];

        args.extend(self.args.clone());

        let selection
            = self.selection(&project, args.clone()).await?;

        if self.dry_run {
            return self.execute_dry_run(&project, selection);
        }

        match selection {
            Selection::List(idents) => {
                self.execute_list(&project, idents, args).await
            },

            Selection::Topological(islands) => {
                self.execute_topological(&project, islands, args).await
            },
        }
    }

    fn prefix_colors() -> impl Iterator<Item = &'static DataType> {
        static COLORS: [DataType; 5] = [
            DataType::Custom(46, 134, 171),
            DataType::Custom(162, 59, 114),
            DataType::Custom(241, 143, 1),
            DataType::Custom(199, 62, 29),
            DataType::Custom(204, 226, 163),
        ];

        COLORS.iter().cycle()
    }

    fn prefix_for_ident(&self, ident: &Ident, color: &DataType) -> String {
        color.colorize(&format!("[{}]: ", ident.to_file_string()))
    }

    fn jobs(&self) -> usize {
        if self.is_parallel {
            match &self.jobs {
                Limit::Fixed(params) => params.limit.max(1),
                Limit::Unlimited => usize::MAX,
            }
        } else {
            1
        }
    }

    fn is_interlaced(&self) -> bool {
        self.is_parallel && (self.is_interlaced || self.jobs() == 1)
    }

    fn workspace_selection(&self) -> WorkspaceSelection<'_> {
        WorkspaceSelection {
            all: self.all,
            from: &self.from,
            since: &self.since,
            head: &self.head,
            recursive: self.recursive,
            worktree: self.worktree,
            follow_dependencies: self.follow_dependencies,
            follow_dependents: self.follow_dependents,
            followed_dependencies: &self.followed_dependencies,
            include: &self.include,
            exclude: &self.exclude,
            private: self.private,
        }
    }

    fn print_epilogue(&self, project: &Project, start: Instant, task_count: usize) {
        if self.verbose_level >= 2 && project.config.settings.enable_timers.value {
            let duration
                = start.elapsed();

            println!();
            println!("Completed {} tasks in {}", DataType::Number.colorize(&format!("{}", task_count)), Unit::duration(duration.as_secs_f64()).to_print_string());
        }
    }

    fn execute_dry_run(&self, project: &Project, selection: Selection) -> Result<ExitCode, Error> {
        let idents = match selection {
            Selection::List(idents) => idents,
            Selection::Topological(islands) => islands.into_iter().flat_map(|island| island.idents).collect(),
        };

        for ident in idents {
            let workspace
                = project.workspace_by_ident(&ident)?;

            let rel_path = match workspace.rel_path.is_empty() {
                true => ".".to_string(),
                false => workspace.rel_path.to_file_string(),
            };

            println!("- {}", rel_path);
            println!("  {}", workspace.locator_path().to_print_string());
        }

        Ok(ExitCode::SUCCESS)
    }

    async fn execute_list(&self, project: &Project, idents: Vec<Ident>, args: Vec<String>) -> Result<ExitCode, Error> {
        let mut color_it
            = Self::prefix_colors();

        let start_time
            = Instant::now();

        let task_count
            = idents.len();

        let mut futs: FuturesUnordered<tokio::task::JoinHandle<Result<ExitStatus, Error>>>
            = FuturesUnordered::new();

        let mut exit_code
            = ExitCode::SUCCESS;

        let is_first_printed_task
            = Arc::new(AtomicBool::new(true));

        for ident in idents {
            let task = Task {
                prefix: self.prefix_for_ident(&ident, color_it.next().unwrap()),

                cwd: project.workspace_by_ident(&ident)?.path.clone(),
                args: args.clone(),

                enable_timers: project.config.settings.enable_timers.value,
                verbose_level: self.verbose_level,
                is_interlaced: self.is_interlaced(),

                is_first_printed_task: is_first_printed_task.clone(),
            };

            if futs.len() == self.jobs() {
                if let Some(result) = futs.next().await {
                    if !result??.success() {
                        exit_code = ExitCode::FAILURE;
                    }
                }
            }

            let handle = tokio::spawn(async move {
                task.run().await
            });

            futs.push(handle);
        }

        while let Some(result) = futs.next().await {
            if !result??.success() {
                exit_code = ExitCode::FAILURE;
            }
        }

        self.print_epilogue(project, start_time, task_count);

        Ok(exit_code)
    }

    async fn execute_topological(&self, project: &Project, mut islands: Vec<TopologicalIsland>, args: Vec<String>) -> Result<ExitCode, Error> {
        let start_time
            = Instant::now();

        let task_count
            = islands.iter().map(|island| island.idents.len()).sum::<usize>();

        let mut color_it
            = Self::prefix_colors();

        let is_first_printed_task
            = Arc::new(AtomicBool::new(true));

        // Track completed idents
        let mut completed: BTreeSet<Ident>
            = BTreeSet::new();

        let mut in_flight: FuturesUnordered<tokio::task::JoinHandle<Result<_, Error>>>
            = FuturesUnordered::new();

        let mut processing: BTreeSet<Ident>
            = BTreeSet::new();

        let mut exit_code
            = ExitCode::SUCCESS;

        loop {
            while in_flight.len() < self.jobs() {
                let next_ident
                    = self.find_next_schedulable(&islands, &completed, &processing);

                let Some(ident)
                    = next_ident
                else {
                    break;
                };

                processing.insert(ident.clone());

                let task = Task {
                    prefix: self.prefix_for_ident(&ident, color_it.next().unwrap()),

                    cwd: project.workspace_by_ident(&ident)?.path.clone(),
                    args: args.clone(),

                    enable_timers: project.config.settings.enable_timers.value,
                    verbose_level: self.verbose_level,
                    is_interlaced: self.is_interlaced(),

                    is_first_printed_task: is_first_printed_task.clone(),
                };

                let handle = tokio::spawn(async move {
                    Ok((task.run().await?, ident))
                });

                in_flight.push(handle);
            }

            // If no jobs are in flight and we couldn't schedule any, we're done
            if in_flight.is_empty() {
                break;
            }

            // Wait for at least one job to complete
            if let Some(result) = in_flight.next().await {
                let (status, ident)
                    = result??;

                if status.success() {
                    processing.remove(&ident);
                    completed.insert(ident.clone());

                    // Remove completed ident from islands to speed up future searches
                    self.remove_completed_from_islands(&mut islands, &ident);
                } else {
                    exit_code = ExitCode::FAILURE;
                }
            }
        }

        self.print_epilogue(project, start_time, task_count);

        Ok(exit_code)
    }

    /// Find the next schedulable ident from ready islands.
    /// An island is ready when all its depends_on idents are completed.
    fn find_next_schedulable(&self, islands: &[TopologicalIsland], completed: &BTreeSet<Ident>, processing: &BTreeSet<Ident>) -> Option<Ident> {
        for island in islands {
            // Check if all dependencies are completed
            if !island.depends_on.iter().all(|dep| completed.contains(dep)) {
                continue;
            }

            // Find first ident in this island that's not yet processing or completed
            for ident in &island.idents {
                if !completed.contains(ident) && !processing.contains(ident) {
                    return Some(ident.clone());
                }
            }
        }

        None
    }

    /// Remove a completed ident from all islands to speed up future searches.
    fn remove_completed_from_islands(&self, islands: &mut Vec<TopologicalIsland>, completed_ident: &Ident) {
        for island in islands.iter_mut() {
            island.idents.retain(|i| i != completed_ident);
            island.depends_on.remove(completed_ident);
        }

        islands.retain(|island| {
            !island.idents.is_empty()
        });
    }

    async fn selection(&self, project: &Project, args: Vec<String>) -> Result<Selection, Error> {
        let mut selection
            = self.workspace_selection().select(project).await?;

        let mut scriptless
            = BTreeSet::new();

        if let Some((script_name, binaries_only)) = self.script_name(args) {
            selection.retain(|ident| {
                let workspace
                    = project.workspace_by_ident(ident)
                        .expect("We should only be selecting workspaces, so this should never fail");

                let locator
                    = workspace.locator();

                if project.package_visible_binaries(&locator).map_or(false, |map| map.contains_key(&script_name)) {
                    return true;
                }

                if !binaries_only && project.find_package_script(&locator, &script_name).is_ok() {
                    if std::env::var("npm_lifecycle_event") == Ok(script_name.clone()) && project.active_package().ok() == Some(locator) {
                        return false;
                    }

                    return true;
                }

                if self.is_topological || self.is_topological_dev {
                    scriptless.insert(ident.clone());
                }

                false
            });
        }

        if self.is_topological || self.is_topological_dev {
            Ok(Selection::Topological(self.topological_sort(project, &selection, &scriptless)))
        } else {
            Ok(Selection::List(selection.into_iter().collect()))
        }
    }

    fn topological_sort(&self, project: &Project, selection: &BTreeSet<Ident>, scriptless: &BTreeSet<Ident>) -> Vec<TopologicalIsland> {
        // Build dependency graph for selected workspaces only
        let mut graph: BTreeMap<Ident, BTreeSet<Ident>>
            = BTreeMap::new();

        for ident in selection {
            let workspace
                = project.workspace_by_ident(ident)
                    .expect("We should only be selecting workspaces");

            // Get dependencies that are also in the selection
            let followed_dependencies = match self.is_topological_dev {
                true => &FollowedDependencies::All,
                false => &self.followed_dependencies,
            };

            // A skipped script must not break the ordering between two runnable
            // workspaces. Follow each selected scriptless intermediate at most once.
            let mut pending
                = followed_dependencies.of(workspace);

            let mut visited
                = BTreeSet::new();

            let mut deps
                = BTreeSet::new();

            while let Some(dep) = pending.pop_first() {
                if selection.contains(&dep) {
                    deps.insert(dep);
                } else if scriptless.contains(&dep) && visited.insert(dep.clone()) {
                    let intermediate
                        = project.workspace_by_ident(&dep)
                            .expect("Scriptless workspaces belong to the selection");

                    pending.extend(followed_dependencies.of(intermediate));
                }
            }

            graph.insert(ident.clone(), deps);
        }

        // SCC returns components in reverse topological order (dependencies first)
        let sccs
            = scc_tarjan_pearce(&graph);

        // Build islands with their external dependencies
        sccs.into_iter()
            .map(|scc_idents| {
                let scc_set: BTreeSet<Ident>
                    = scc_idents.iter().cloned().collect();

                // External dependencies are deps that are not in this SCC
                let mut depends_on: BTreeSet<Ident>
                    = BTreeSet::new();

                for ident in &scc_idents {
                    if let Some(deps) = graph.get(ident) {
                        for dep in deps {
                            // Only include if it's external to this SCC
                            if !scc_set.contains(dep) {
                                depends_on.insert(dep.clone());
                            }
                        }
                    }
                }

                TopologicalIsland {
                    idents: scc_idents,
                    depends_on,
                }
            })
            .collect()
    }

    fn script_name(&self, args: Vec<String>) -> Option<(String, bool)> {
        let builder
            = YarnCli::build_cli()
                .expect("Expected the CLI to be available since we're running in a command");

        let nested_environment
            = self.cli_environment.clone()
                .with_argv(args);

        let cli_parse
            = YarnCli::parse_args(&builder, &nested_environment);

        if let Ok(clipanion::core::SelectionResult::Command(_, _, PartialYarnCli::Run(params))) = cli_parse {
            let binaries_only
                = params.binaries_only
                    .unwrap_or(false);

            if let Some(name) = params.name {
                return Some((name, binaries_only));
            }
        }

        None
    }
}

struct Task {
    pub prefix: String,

    pub cwd: Path,
    pub args: Vec<String>,

    pub enable_timers: bool,
    pub is_interlaced: bool,
    pub verbose_level: u8,

    pub is_first_printed_task: Arc<AtomicBool>,
}

impl Task {
    fn write_ln(&mut self, writer: &mut StdoutLock<'_>, str: &str) {
        let result = if self.verbose_level >= 1 {
            writeln!(writer, "{}{}", self.prefix, str)
        } else {
            writeln!(writer, "{}", str)
        };

        match result {
            Ok(()) => {},

            // The reader went away (`yarn workspaces foreach ... | head`);
            // nobody can see the remaining output, so stop like a process
            // killed by SIGPIPE would, minus the panic.
            Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => {
                std::process::exit(0);
            },

            Err(err) => {
                panic!("Failed to write to stdout: {}", err);
            },
        }
    }

    fn write_prologue(&mut self, writer: &mut StdoutLock<'_>) {
        if self.verbose_level >= 2 {
            self.write_ln(writer, "Process started");
        }
    }

    fn write_epilogue(&mut self, writer: &mut StdoutLock<'_>, start: Instant, status: ExitStatus) -> Result<ExitStatus, Error> {
        let duration
            = start.elapsed();

        let status_string = match status.code() {
            Some(code) => format!("exit code {}", DataType::Number.colorize(&format!("{}", code))),
            None => "exit code unknown".to_string(),
        };

        if self.verbose_level >= 2 {
            if self.enable_timers {
                self.write_ln(writer, &format!("Process exited ({status_string}), completed in {duration}", duration = Unit::duration(duration.as_secs_f64()).to_print_string()));
            } else {
                self.write_ln(writer, &format!("Process exited ({status_string})"));
            }
        }

        Ok(status)
    }

    /// Hands each line the child writes to `on_line`. Both of its output
    /// streams are read: what a command prints on stderr is usually what
    /// explains why it failed.
    async fn read_lines(child: &mut tokio::process::Child, mut on_line: impl FnMut(String)) -> Result<(), Error> {
        let child_stdout
            = child.stdout.take()
                .expect("Child did not have a handle to stdout");
        let child_stderr
            = child.stderr.take()
                .expect("Child did not have a handle to stderr");

        let mut read_error
            = None;

        read_output_lines(child_stdout, child_stderr, |_, line| match line {
            Ok(line) => {
                on_line(line);
                ControlFlow::Continue(())
            },

            Err(err) => {
                read_error = Some(err);
                ControlFlow::Break(())
            },
        }).await;

        match read_error {
            Some(err) => Err(err.into()),
            None => Ok(()),
        }
    }

    pub async fn run(mut self) -> Result<ExitStatus, Error> {
        let start
            = Instant::now();

        let mut child
            = tokio::process::Command::new(Path::current_exe().unwrap().to_path_buf())
                .args(self.args.clone())
                .current_dir(self.cwd.to_path_buf())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;

        if self.is_interlaced {
            self.write_prologue(&mut std::io::stdout().lock());

            Self::read_lines(&mut child, |line| {
                self.write_ln(&mut std::io::stdout().lock(), &line);
            }).await?;

            let status
                = child.wait().await?;

            self.write_epilogue(&mut std::io::stdout().lock(), start, status)
        } else {
            let mut lines
                = Vec::new();

            Self::read_lines(&mut child, |line| {
                lines.push(line);
            }).await?;

            let status
                = child.wait().await?;

            let mut writer
                = std::io::stdout().lock();

            if self.verbose_level >= 2 && !self.is_first_printed_task.swap(false, Ordering::Relaxed) {
                println!();
            }

            self.write_prologue(&mut writer);

            for line in lines {
                self.write_ln(&mut writer, &line);
            }

            self.write_epilogue(&mut writer, start, status)
        }
    }
}
