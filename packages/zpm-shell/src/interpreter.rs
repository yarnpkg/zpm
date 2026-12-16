use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::ast::*;
use crate::builtins;
use crate::environment::Environment;
use crate::error::ShellError;
use crate::glob;
use crate::io::{self, Handle};
use crate::process::{self, CommandFactory};
use crate::redirections::{Redirection, RedirectionPlan};
use crate::stringify::{format_number, stringify_command_line};
use crate::utils::{js_number, js_parse_int, random_u15};

/// A command implemented by the shell itself. It receives its arguments
/// (without its name) and returns its exit code.
pub type Builtin = Arc<dyn Fn(&[String], &mut BuiltinContext) -> Result<i32, ShellError> + Send + Sync>;

/// Called before running each command; when it returns an exit code, the
/// execution stops and returns it. That's how the caller makes the shell
/// stop when it receives a signal (Ctrl-C) whose own handling prevents the
/// shell from dying with its children.
pub type Interrupt = Arc<dyn Fn() -> Option<i32> + Send + Sync>;

pub struct ExecuteOptions {
    pub cwd: PathBuf,
    pub env: Environment,
    pub stdin: Handle,
    pub stdout: Handle,
    pub stderr: Handle,

    /// Additional builtins; they take precedence over the default ones.
    pub builtins: BTreeMap<String, Builtin>,

    /// Shell variables, which unlike the environment variables aren't
    /// passed to the spawned processes.
    pub variables: BTreeMap<String, String>,

    pub command_factory: Option<CommandFactory>,
    pub interrupt: Option<Interrupt>,
}

impl ExecuteOptions {
    /// Options to run commands in the given folder, with the environment and
    /// standard streams of the current process.
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        ExecuteOptions {
            cwd: cwd.into(),
            env: Environment::from_process(),
            stdin: Handle::inherit_stdin(),
            stdout: Handle::inherit_stdout(),
            stderr: Handle::inherit_stderr(),
            builtins: BTreeMap::new(),
            variables: BTreeMap::new(),
            command_factory: None,
            interrupt: None,
        }
    }

    pub fn with_env(mut self, env: Environment) -> Self {
        self.env = env;
        self
    }

    pub fn with_stdin(mut self, stdin: Handle) -> Self {
        self.stdin = stdin;
        self
    }

    pub fn with_stdout(mut self, stdout: Handle) -> Self {
        self.stdout = stdout;
        self
    }

    pub fn with_stderr(mut self, stderr: Handle) -> Self {
        self.stderr = stderr;
        self
    }

    pub fn with_builtin<F>(mut self, name: impl Into<String>, builtin: F) -> Self where F: Fn(&[String], &mut BuiltinContext) -> Result<i32, ShellError> + Send + Sync + 'static {
        self.builtins.insert(name.into(), Arc::new(builtin));
        self
    }

    pub fn with_variable(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.variables.insert(name.into(), value.into());
        self
    }

    pub fn with_command_factory(mut self, factory: CommandFactory) -> Self {
        self.command_factory = Some(factory);
        self
    }

    pub fn with_interrupt(mut self, interrupt: Interrupt) -> Self {
        self.interrupt = Some(interrupt);
        self
    }
}

pub(crate) struct Context {
    pub args: Vec<String>,
    pub builtins: BTreeMap<String, Builtin>,
    pub command_factory: Option<CommandFactory>,
    pub interrupt: Option<Interrupt>,
}

impl Context {
    fn check_interrupt(&self) -> Result<(), ShellError> {
        match self.interrupt.as_ref().and_then(|interrupt| interrupt()) {
            Some(exit_code) => Err(ShellError::Interrupted(exit_code)),
            None => Ok(()),
        }
    }
}

pub struct ShellState {
    pub cwd: PathBuf,
    pub environment: Environment,
    pub variables: BTreeMap<String, String>,

    pub(crate) stdin: Handle,
    pub(crate) stdout: Handle,
    pub(crate) stderr: Handle,

    /// Set by `exit`, which stops the execution
    pub(crate) exit_code: Option<i32>,

    pub(crate) next_background_job_index: usize,
    pub(crate) background_jobs: Vec<JoinHandle<()>>,
}

impl Clone for ShellState {
    fn clone(&self) -> Self {
        ShellState {
            cwd: self.cwd.clone(),
            environment: self.environment.clone(),
            variables: self.variables.clone(),
            stdin: self.stdin.clone(),
            stdout: self.stdout.clone(),
            stderr: self.stderr.clone(),
            exit_code: self.exit_code,
            next_background_job_index: self.next_background_job_index,
            background_jobs: Vec::new(),
        }
    }
}

pub struct BuiltinContext<'a> {
    pub stdin: Handle,
    pub stdout: Handle,
    pub stderr: Handle,
    pub state: &'a mut ShellState,
    context: &'a Context,
}

impl BuiltinContext<'_> {
    /// The arguments the shell was executed with.
    pub fn shell_args(&self) -> &[String] {
        &self.context.args
    }

    /// Stops the execution if the caller asked for it.
    pub fn check_interrupt(&self) -> Result<(), ShellError> {
        self.context.check_interrupt()
    }

    /// Sleeps for the given duration (forever if `None`), unless the
    /// execution gets interrupted first.
    pub fn sleep(&self, duration: Option<Duration>) -> Result<(), ShellError> {
        const STEP: Duration = Duration::from_millis(20);

        let deadline
            = duration.and_then(|duration| Instant::now().checked_add(duration));

        if self.context.interrupt.is_none()
            && let Some(deadline) = deadline {
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                return Ok(());
            }

        loop {
            self.check_interrupt()?;

            let step = match deadline {
                Some(deadline) => deadline.saturating_duration_since(Instant::now()).min(STEP),
                None => STEP,
            };

            if step.is_zero() {
                return Ok(());
            }

            std::thread::sleep(step);
        }
    }
}

pub(crate) struct Stdio {
    pub stdin: Handle,
    pub stdout: Handle,
    pub stderr: Handle,
}

impl Stdio {
    fn from_state(state: &ShellState) -> Self {
        Stdio {
            stdin: state.stdin.clone(),
            stdout: state.stdout.clone(),
            stderr: state.stderr.clone(),
        }
    }
}

/// Executes a shell command line. The arguments are available through `$0`,
/// `$1`, `$@`, ...; if the command doesn't reference them, they're appended
/// to its last command instead (so `execute("eslint", ["--fix"])` runs
/// `eslint --fix`).
///
/// Returns the exit code of the command line; recoverable errors (unbound
/// variables, missing files, ...) are printed on the standard error and only
/// fail the command that caused them.
pub fn execute(command: &str, args: &[String], options: ExecuteOptions) -> Result<i32, ShellError> {
    if !options.cwd.exists() {
        return Err(ShellError::fatal(format!("Cannot execute command in non-existent directory: \"{}\"", options.cwd.display())));
    }

    let mut ast
        = crate::parse(command)?;

    if !args.is_empty() && !shell_line_uses_args(&ast)
        && let Some(entry) = ast.last_mut()
            && let Command::Command {args: command_args, ..} = last_command_mut(&mut entry.command) {
                command_args.extend(args.iter().map(|arg| {
                    Argument::Value(ValueArgument::text(arg.clone()))
                }));
            }

    let mut builtins
        = builtins::default_builtins();

    builtins.extend(options.builtins);

    let context = Arc::new(Context {
        args: args.to_vec(),
        builtins,
        command_factory: options.command_factory,
        interrupt: options.interrupt,
    });

    let mut environment
        = options.env;

    environment.set("PWD", options.cwd.to_string_lossy());
    environment.set("OLDPWD", "");

    let mut variables
        = options.variables;

    variables.insert("?".to_string(), "0".to_string());

    let mut state = ShellState {
        cwd: options.cwd,
        environment,
        variables,
        stdin: options.stdin,
        stdout: options.stdout,
        stderr: options.stderr,
        exit_code: None,
        next_background_job_index: 1,
        background_jobs: Vec::new(),
    };

    match execute_shell_line(&ast, &mut state, &context) {
        Ok(exit_code) | Err(ShellError::Interrupted(exit_code)) => {
            Ok(exit_code)
        },

        Err(ShellError::Recoverable(message)) => {
            let _ = state.stderr.write_str(&format!("{}\n", message));
            Ok(1)
        },

        Err(error) => {
            Err(error)
        },
    }
}

fn last_command_mut(command_line: &mut CommandLine) -> &mut Command {
    match command_line.then {
        Some(ref mut then) => last_command_mut(&mut then.line),
        None => last_chain_command_mut(&mut command_line.chain),
    }
}

fn last_chain_command_mut(chain: &mut CommandChain) -> &mut Command {
    match chain.then {
        Some(ref mut then) => last_chain_command_mut(&mut then.chain),
        None => &mut chain.command,
    }
}

fn shell_line_uses_args(shell_line: &ShellLine) -> bool {
    shell_line.iter().any(|entry| command_line_uses_args(&entry.command))
}

fn command_line_uses_args(command_line: &CommandLine) -> bool {
    chain_uses_args(&command_line.chain) || command_line.then.as_ref().is_some_and(|then| command_line_uses_args(&then.line))
}

fn chain_uses_args(chain: &CommandChain) -> bool {
    command_uses_args(&chain.command) || chain.then.as_ref().is_some_and(|then| chain_uses_args(&then.chain))
}

fn command_uses_args(command: &Command) -> bool {
    match command {
        Command::Command {args, envs} => {
            envs.iter().any(env_uses_args) || args.iter().any(|arg| match arg {
                Argument::Redirection(redirection) => redirection.args.iter().any(value_uses_args),
                Argument::Value(value) => value_uses_args(value),
            })
        },

        Command::Subshell {subshell: body, args} | Command::Group {group: body, args} => {
            shell_line_uses_args(body) || args.iter().any(|redirection| redirection.args.iter().any(value_uses_args))
        },

        Command::Envs {envs} => {
            envs.iter().any(env_uses_args)
        },
    }
}

fn env_uses_args(env: &EnvSegment) -> bool {
    env.args.iter().any(value_uses_args)
}

fn value_uses_args(value: &ValueArgument) -> bool {
    value.segments.iter().any(|segment| match segment {
        ArgumentSegment::Variable(variable) => variable_uses_args(variable),
        ArgumentSegment::Arithmetic {arithmetic, ..} => arithmetic_uses_args(arithmetic),
        ArgumentSegment::Shell {shell, ..} => shell_line_uses_args(shell),
        ArgumentSegment::Text(_) | ArgumentSegment::Glob(_) => false,
    })
}

fn variable_uses_args(variable: &VariableSegment) -> bool {
    matches!(variable.name.as_str(), "@" | "#" | "*")
        || js_parse_int(&variable.name).is_some_and(f64::is_finite)
        || variable.default_value.iter().flatten().any(value_uses_args)
        || variable.alternative_value.iter().flatten().any(value_uses_args)
}

fn arithmetic_uses_args(arithmetic: &ArithmeticExpression) -> bool {
    match arithmetic {
        ArithmeticExpression::Number(_) => false,
        ArithmeticExpression::Variable(variable) => variable_uses_args(variable),
        ArithmeticExpression::Operation {left, right, ..} => arithmetic_uses_args(left) || arithmetic_uses_args(right),
    }
}

pub(crate) fn execute_shell_line(shell_line: &ShellLine, state: &mut ShellState, context: &Arc<Context>) -> Result<i32, ShellError> {
    let parent_jobs
        = std::mem::take(&mut state.background_jobs);

    let result
        = execute_shell_line_entries(shell_line, state, context);

    // Background jobs end with the command line that started them
    for job in std::mem::replace(&mut state.background_jobs, parent_jobs) {
        if let Err(payload) = job.join() {
            std::panic::resume_unwind(payload);
        }
    }

    result
}

fn execute_shell_line_entries(shell_line: &ShellLine, state: &mut ShellState, context: &Arc<Context>) -> Result<i32, ShellError> {
    let mut right_most_exit_code = 0;

    for entry in shell_line {
        right_most_exit_code = match entry.kind {
            ShellLineType::Sequential => execute_command_line(&entry.command, state, context)?,
            ShellLineType::Background => start_background_job(&entry.command, state, context)?,
        };

        // If the execution aborted (usually through "exit"), we must bail out
        if let Some(exit_code) = state.exit_code {
            return Ok(exit_code);
        }

        // $? always contains the exit code of the right-most command
        state.variables.insert("?".to_string(), right_most_exit_code.to_string());
    }

    Ok(right_most_exit_code)
}

/// Executes a list of command chains linked by `&&` and `||`, which are
/// left-associative (`a && b || c` is `{ a && b; } || c`).
fn execute_command_line(command_line: &CommandLine, state: &mut ShellState, context: &Arc<Context>) -> Result<i32, ShellError> {
    let execute_chain = |chain: &CommandChain, state: &mut ShellState| -> Result<i32, ShellError> {
        context.check_interrupt()?;

        let exit_code = match execute_command_chain(chain, state, context) {
            Ok(exit_code) => exit_code,

            Err(ShellError::Recoverable(message)) => {
                let _ = state.stderr.write_str(&format!("{}\n", message));
                1
            },

            Err(error) => {
                return Err(error);
            },
        };

        state.variables.insert("?".to_string(), exit_code.to_string());
        Ok(exit_code)
    };

    let mut exit_code
        = execute_chain(&command_line.chain, state)?;

    let mut node
        = command_line;

    while let Some(then) = &node.then {
        if let Some(exit_code) = state.exit_code {
            return Ok(exit_code);
        }

        let should_run = match then.kind {
            CommandLineType::And => exit_code == 0,
            CommandLineType::Or => exit_code != 0,
        };

        if should_run {
            exit_code = execute_chain(&then.line.chain, state)?;
        }

        node = &then.line;
    }

    Ok(exit_code)
}

const JOB_COLORS: [(u8, u8, u8); 5] = [
    (0x2E, 0x86, 0xAB),
    (0xA2, 0x3B, 0x72),
    (0xF1, 0x8F, 0x01),
    (0xC7, 0x3E, 0x1D),
    (0xCC, 0xE2, 0xA3),
];

fn colorize(color: (u8, u8, u8), text: &str) -> String {
    format!("\x1b[38;2;{};{};{}m{}\x1b[39m", color.0, color.1, color.2, text)
}

/// Writes what's written to the returned handle into the target, each line
/// being prefixed by the given text.
fn spawn_prefixed_reporter(target: Handle, prefix: String) -> Result<(Handle, JoinHandle<()>), ShellError> {
    let (reader, writer)
        = io::pipe().map_err(ShellError::from_io)?;

    let report_line = move |target: &Handle, line: &[u8]| {
        let mut output = Vec::with_capacity(prefix.len() + line.len() + 2);
        output.extend_from_slice(prefix.as_bytes());
        output.push(b' ');
        output.extend_from_slice(line);

        if !line.ends_with(b"\n") {
            output.push(b'\n');
        }

        let _ = target.write_all(&output);
    };

    let thread = std::thread::Builder::new().name("zpm-shell-reporter".to_string()).spawn(move || {
        let mut pending = Vec::new();
        let mut chunk = vec![0u8; 16 * 1024];

        loop {
            let size = match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(size) => size,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };

            pending.extend_from_slice(&chunk[..size]);

            while let Some(index) = pending.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = pending.drain(..=index).collect();
                report_line(&target, &line);
            }
        }

        if !pending.is_empty() {
            report_line(&target, &pending);
        }
    }).map_err(ShellError::from_io)?;

    Ok((writer, thread))
}

/// Runs a command line (`cmd &`) in the background. In terminals, its output
/// is prefixed by the job number, and its end is reported.
fn start_background_job(command_line: &CommandLine, state: &mut ShellState, context: &Arc<Context>) -> Result<i32, ShellError> {
    context.check_interrupt()?;

    let index
        = state.next_background_job_index;

    state.next_background_job_index += 1;

    let color
        = JOB_COLORS[index % JOB_COLORS.len()];

    let prefix
        = colorize(color, &format!("[{}]", index));

    let mut job_state
        = state.clone();

    let mut reporters
        = Vec::new();

    if state.stdout.is_tty() {
        let (writer, reporter) = spawn_prefixed_reporter(state.stdout.clone(), prefix.clone())?;
        job_state.stdout = writer;
        reporters.push(reporter);
    }

    if state.stderr.is_tty() {
        let (writer, reporter) = spawn_prefixed_reporter(state.stderr.clone(), prefix.clone())?;
        job_state.stderr = writer;
        reporters.push(reporter);
    }

    let command_line
        = command_line.clone();
    let context
        = Arc::clone(context);
    let stdout
        = state.stdout.clone();

    let job = std::thread::Builder::new().name(format!("zpm-shell-job-{}", index)).spawn(move || {
        match execute_command_line(&command_line, &mut job_state, &context) {
            Ok(_) | Err(ShellError::Interrupted(_)) => {},
            Err(error) => {
                let _ = job_state.stderr.write_str(&format!("{}\n", error));
            },
        }

        drop(job_state);

        for reporter in reporters {
            let _ = reporter.join();
        }

        if stdout.is_tty() {
            let _ = stdout.write_str(&format!("Job {}, '{}' has ended\n", prefix, colorize(color, &stringify_command_line(&command_line))));
        }
    }).map_err(ShellError::from_io)?;

    state.background_jobs.push(job);

    Ok(0)
}

enum Action<'a> {
    Noop,
    Command(Vec<String>),
    Subshell(&'a ShellLine),
    Group(&'a ShellLine),
}

struct PreparedCommand<'a> {
    action: Action<'a>,
    redirections: Vec<Redirection>,

    /// The environment of the command, if it has its own (`FOO=bar cmd`)
    environment: Option<Environment>,

    /// Only validates the redirections, then persists `persisted_environment`
    /// into the state (`FOO=bar > file` truncates the file and sets `FOO`)
    validate_only: bool,
    persisted_environment: Vec<(String, String)>,
}

impl<'a> PreparedCommand<'a> {
    fn new(action: Action<'a>, redirections: Vec<Redirection>) -> Self {
        PreparedCommand {
            action,
            redirections,
            environment: None,
            validate_only: false,
            persisted_environment: Vec::new(),
        }
    }
}

/// Executes a list of commands linked by `|` and `|&`. They all run at the
/// same time, each segment but the last one being isolated from the shell
/// state (`cd foo | true` doesn't change the directory).
fn execute_command_chain(chain: &CommandChain, state: &mut ShellState, context: &Arc<Context>) -> Result<i32, ShellError> {
    struct Segment<'a> {
        state: Option<ShellState>,
        command: PreparedCommand<'a>,
        pipe: Option<PipeType>,
    }

    // All the arguments are interpolated before anything runs
    let mut segments
        = Vec::new();

    let mut current
        = Some(chain);

    while let Some(chain) = current {
        let next
            = chain.then.as_deref();

        let mut segment_state
            = next.map(|_| state.clone());

        let command
            = prepare_command(&chain.command, segment_state.as_mut().unwrap_or(&mut *state), context)?;

        segments.push(Segment {
            state: segment_state,
            command,
            pipe: next.map(|then| then.kind),
        });

        current = next.map(|then| &then.chain);
    }

    if segments.len() == 1 {
        let segment = segments.pop().unwrap();
        return run_command(segment.command, Stdio::from_state(state), state, context);
    }

    let mut runs
        = Vec::with_capacity(segments.len());

    let mut next_stdin
        = state.stdin.clone();

    for segment in segments {
        let stdin
            = std::mem::replace(&mut next_stdin, Handle::Null);

        let stdio = match segment.pipe {
            Some(pipe_type) => {
                let (reader, writer)
                    = io::pipe().map_err(ShellError::from_io)?;

                next_stdin = reader;

                let stderr = match pipe_type {
                    PipeType::StdoutAndStderr => writer.clone(),
                    PipeType::Stdout => state.stderr.clone(),
                };

                Stdio {stdin, stdout: writer, stderr}
            },

            None => Stdio {
                stdin,
                stdout: state.stdout.clone(),
                stderr: state.stderr.clone(),
            },
        };

        runs.push((segment.state, segment.command, stdio));
    }

    let (_, last_command, last_stdio)
        = runs.pop().unwrap();

    let results = std::thread::scope(|scope| {
        let threads = runs.into_iter().map(|(segment_state, command, stdio)| {
            let mut segment_state
                = segment_state.expect("Non-final segments have their own state");

            std::thread::Builder::new()
                .name("zpm-shell-pipeline".to_string())
                .spawn_scoped(scope, move || run_command(command, stdio, &mut segment_state, context))
        }).collect::<Vec<_>>();

        let last_result
            = run_command(last_command, last_stdio, state, context);

        let mut results = threads.into_iter().map(|thread| match thread {
            Ok(thread) => thread.join().unwrap_or_else(|payload| std::panic::resume_unwind(payload)),
            Err(error) => Err(ShellError::from_io(error)),
        }).collect::<Vec<_>>();

        results.push(last_result);
        results
    });

    let mut exit_code = 0;
    let mut errors = Vec::new();

    for result in results {
        match result {
            Ok(code) => exit_code = code,
            Err(error) => errors.push(error),
        }
    }

    match ShellError::most_severe(errors) {
        Some(error) => Err(error),
        None => Ok(exit_code),
    }
}

fn prepare_command<'a>(command: &'a Command, state: &mut ShellState, context: &Arc<Context>) -> Result<PreparedCommand<'a>, ShellError> {
    match command {
        Command::Command {args, envs} => {
            let (args, redirections)
                = interpolate_arguments(args, state, context)?;

            if envs.is_empty() {
                return Ok(PreparedCommand::new(Action::Command(args), redirections));
            }

            let environment
                = apply_env_variables(envs, state, context)?;

            let mut prepared
                = PreparedCommand::new(Action::Command(args), redirections);

            if matches!(&prepared.action, Action::Command(args) if args.is_empty()) {
                prepared.validate_only = true;
                prepared.persisted_environment = environment;
            } else {
                let mut command_environment = state.environment.clone();
                command_environment.extend(environment);
                prepared.environment = Some(command_environment);
            }

            Ok(prepared)
        },

        Command::Subshell {subshell, args} => {
            Ok(PreparedCommand::new(Action::Subshell(subshell), interpolate_redirections(args, state, context)?))
        },

        Command::Group {group, args} => {
            Ok(PreparedCommand::new(Action::Group(group), interpolate_redirections(args, state, context)?))
        },

        Command::Envs {envs} => {
            let environment
                = apply_env_variables(envs, state, context)?;

            state.environment.extend(environment);

            Ok(PreparedCommand::new(Action::Noop, Vec::new()))
        },
    }
}

fn run_command(command: PreparedCommand, stdio: Stdio, state: &mut ShellState, context: &Arc<Context>) -> Result<i32, ShellError> {
    let plan
        = RedirectionPlan::new(&command.redirections, &stdio, &state.cwd)?;

    if command.validate_only {
        state.environment.extend(command.persisted_environment);
        return Ok(0);
    }

    let has_inputs
        = plan.has_inputs();

    let (stdio, helpers)
        = plan.into_stdio(stdio)?;

    let result
        = run_action(command.action, command.environment, has_inputs, stdio, state, context);

    // The streams are closed by now, so the helpers are about to finish
    let mut helper_errors = Vec::new();

    for helper in helpers {
        match helper.join() {
            Ok(Ok(())) => {},
            Ok(Err(error)) => helper_errors.push(error),
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }

    let exit_code
        = result?;

    match ShellError::most_severe(helper_errors) {
        Some(error) => Err(error),
        None => Ok(exit_code),
    }
}

fn run_action(action: Action, environment: Option<Environment>, has_inputs: bool, stdio: Stdio, state: &mut ShellState, context: &Arc<Context>) -> Result<i32, ShellError> {
    match action {
        Action::Noop => {
            Ok(0)
        },

        // Commands with only redirections (`< file`, `> file`) copy their
        // inputs (if any) to their output
        Action::Command(args) if args.is_empty() => {
            if has_inputs {
                stdio.stdin.copy_to(&stdio.stdout)
                    .map_err(ShellError::from_io)?;
            }

            Ok(0)
        },

        Action::Command(args) => match environment {
            Some(environment) => {
                let mut command_state = state.clone();
                command_state.environment = environment;
                run_program(&args, stdio, &mut command_state, context)
            },

            None => {
                run_program(&args, stdio, state, context)
            },
        },

        Action::Subshell(shell_line) => {
            let mut subshell_state = state.clone();
            subshell_state.stdin = stdio.stdin;
            subshell_state.stdout = stdio.stdout;
            subshell_state.stderr = stdio.stderr;

            execute_shell_line(shell_line, &mut subshell_state, context)
        },

        Action::Group(shell_line) => {
            let previous_stdin = std::mem::replace(&mut state.stdin, stdio.stdin);
            let previous_stdout = std::mem::replace(&mut state.stdout, stdio.stdout);
            let previous_stderr = std::mem::replace(&mut state.stderr, stdio.stderr);

            let result
                = execute_shell_line(shell_line, state, context);

            state.stdin = previous_stdin;
            state.stdout = previous_stdout;
            state.stderr = previous_stderr;

            result
        },
    }
}

fn run_program(args: &[String], stdio: Stdio, state: &mut ShellState, context: &Arc<Context>) -> Result<i32, ShellError> {
    let (name, args)
        = args.split_first().expect("Commands have a name");

    if let Some(builtin) = context.builtins.get(name) {
        let mut builtin_context = BuiltinContext {
            stdin: stdio.stdin,
            stdout: stdio.stdout,
            stderr: stdio.stderr,
            state,
            context,
        };

        return builtin(args, &mut builtin_context);
    }

    let mut environment
        = state.environment.clone();

    if environment.contains("PWD") {
        environment.set("PWD", state.cwd.to_string_lossy());
    }

    process::run_process(name, args, stdio, &state.cwd, &environment, context.command_factory.as_ref())
}

fn apply_env_variables(envs: &[EnvSegment], state: &mut ShellState, context: &Arc<Context>) -> Result<Vec<(String, String)>, ShellError> {
    envs.iter().map(|env| {
        Ok((env.name.clone(), interpolate_values(&env.args, state, context)?.join(" ")))
    }).collect()
}

/// Accumulates the words produced by the interpolation of arguments.
#[derive(Default)]
struct Words {
    words: Vec<String>,
    current: Option<String>,
}

impl Words {
    fn push(&mut self, text: &str) {
        self.current.get_or_insert_with(String::new).push_str(text);
    }

    fn close(&mut self) {
        if let Some(word) = self.current.take() {
            self.words.push(word);
        }
    }

    /// Pushes a value that isn't quoted, and is thus split into multiple
    /// words; leading and trailing whitespace end the current word.
    fn push_unquoted(&mut self, raw: &str) {
        let is_separator
            = |c: char| matches!(c, ' ' | '\r' | '\n' | '\t');

        let parts = raw.split(is_separator)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();

        if raw.starts_with(is_separator) {
            self.close();
        }

        let Some((last, rest)) = parts.split_last() else {
            return;
        };

        for part in rest {
            self.push(part);
            self.close();
        }

        self.push(last);

        if raw.ends_with(is_separator) {
            self.close();
        }
    }

    fn finish(mut self) -> Vec<String> {
        self.close();
        self.words
    }
}

fn interpolate_arguments(args: &[Argument], state: &mut ShellState, context: &Arc<Context>) -> Result<(Vec<String>, Vec<Redirection>), ShellError> {
    let mut words
        = Words::default();

    let mut redirections
        = Vec::new();

    for arg in args {
        match arg {
            Argument::Redirection(redirection) => {
                for target in interpolate_values(&redirection.args, state, context)? {
                    redirections.push(Redirection {
                        kind: redirection.subtype,
                        fd: redirection.fd,
                        target,
                    });
                }
            },

            Argument::Value(value) => {
                interpolate_value_argument(value, state, context, &mut words)?;
            },
        }
    }

    Ok((words.finish(), redirections))
}

fn interpolate_redirections(args: &[RedirectArgument], state: &mut ShellState, context: &Arc<Context>) -> Result<Vec<Redirection>, ShellError> {
    let mut redirections
        = Vec::new();

    for redirection in args {
        for target in interpolate_values(&redirection.args, state, context)? {
            redirections.push(Redirection {
                kind: redirection.subtype,
                fd: redirection.fd,
                target,
            });
        }
    }

    Ok(redirections)
}

fn interpolate_values(values: &[ValueArgument], state: &mut ShellState, context: &Arc<Context>) -> Result<Vec<String>, ShellError> {
    let mut words
        = Words::default();

    for value in values {
        interpolate_value_argument(value, state, context, &mut words)?;
    }

    Ok(words.finish())
}

/// Interpolates the value of `${FOO:-value}`, where empty arguments stand for
/// whitespace (so that it can separate words in the result).
fn interpolate_value(values: &[ValueArgument], state: &mut ShellState, context: &Arc<Context>) -> Result<String, ShellError> {
    let mut parts
        = Vec::with_capacity(values.len());

    for value in values {
        parts.push(interpolate_values(std::slice::from_ref(value), state, context)?.join(" "));
    }

    Ok(parts.join(" "))
}

fn interpolate_value_argument(value: &ValueArgument, state: &mut ShellState, context: &Arc<Context>, words: &mut Words) -> Result<(), ShellError> {
    let mut is_glob
        = false;

    for segment in &value.segments {
        match segment {
            ArgumentSegment::Text(text) => {
                words.push(text);
            },

            ArgumentSegment::Glob(pattern) => {
                words.push(pattern);
                is_glob = true;
            },

            ArgumentSegment::Shell {shell, quoted} => {
                let raw
                    = execute_buffered_subshell(shell, state, context)?;

                if *quoted {
                    words.push(&raw);
                } else {
                    words.push_unquoted(&raw);
                }
            },

            ArgumentSegment::Variable(variable) => {
                match evaluate_variable(variable, state, context)? {
                    Expansion::Text(raw) => {
                        if variable.quoted {
                            words.push(&raw);
                        } else {
                            words.push_unquoted(&raw);
                        }
                    },

                    // Each argument is a separate word, but the first one and
                    // the last one are part of the surrounding ones
                    Expansion::Args(args) => {
                        let last = args.len().saturating_sub(1);

                        for (index, arg) in args.iter().enumerate() {
                            if variable.quoted {
                                words.push(arg);
                            } else {
                                words.push_unquoted(arg);
                            }

                            if index != last {
                                words.close();
                            }
                        }
                    },
                }
            },

            ArgumentSegment::Arithmetic {arithmetic, ..} => {
                words.push(&format_number(evaluate_arithmetic(arithmetic, state, context, 0)?));
            },
        }
    }

    words.close();

    if is_glob {
        let pattern = words.words.pop()
            .expect("Expected a glob pattern to have been set");

        let matches
            = glob::match_pattern(&pattern, &state.cwd);

        if matches.is_empty() {
            let brace_expansion_notice = match glob::is_brace_expansion(&pattern) {
                true => ". Note: Brace expansion of arbitrary strings isn't currently supported. For more details, please read this issue: https://github.com/yarnpkg/berry/issues/22",
                false => "",
            };

            return Err(ShellError::recoverable(format!("No matches found: \"{}\"{}", pattern, brace_expansion_notice)));
        }

        words.words.extend(matches);
    }

    Ok(())
}

/// Runs `$(...)`, returning its output without its trailing newlines.
fn execute_buffered_subshell(shell_line: &ShellLine, state: &ShellState, context: &Arc<Context>) -> Result<String, ShellError> {
    let (reader, writer)
        = io::pipe().map_err(ShellError::from_io)?;

    let collector = std::thread::Builder::new()
        .name("zpm-shell-substitution".to_string())
        .spawn(move || reader.read_to_end())
        .map_err(ShellError::from_io)?;

    let mut subshell_state
        = state.clone();

    subshell_state.stdout = writer;

    let result
        = execute_shell_line(shell_line, &mut subshell_state, context);

    drop(subshell_state);

    let output = collector.join()
        .unwrap_or_else(|payload| std::panic::resume_unwind(payload))
        .map_err(ShellError::from_io)?;

    result?;

    let output
        = String::from_utf8_lossy(&output);

    Ok(output.trim_end_matches(['\r', '\n']).to_string())
}

enum Expansion {
    Text(String),
    Args(Vec<String>),
}

fn evaluate_variable(variable: &VariableSegment, state: &mut ShellState, context: &Arc<Context>) -> Result<Expansion, ShellError> {
    match variable.name.as_str() {
        "$" => return Ok(Expansion::Text(std::process::id().to_string())),
        "#" => return Ok(Expansion::Text(context.args.len().to_string())),
        "@" => return Ok(Expansion::Args(context.args.clone())),
        "*" => return Ok(Expansion::Text(context.args.join(" "))),
        "PPID" => return Ok(Expansion::Text(process::parent_pid().to_string())),
        "RANDOM" => return Ok(Expansion::Text(random_u15().to_string())),
        _ => {},
    }

    let arg_index
        = js_parse_int(&variable.name).filter(|index| index.is_finite());

    let mut raw = match arg_index {
        Some(index) => {
            match index >= 0.0 {
                true => context.args.get(index as usize).cloned(),
                false => None,
            }
        },

        None => {
            state.variables.get(&variable.name).cloned()
                .or_else(|| state.environment.get(&variable.name).map(str::to_string))
        },
    };

    let is_empty
        = |raw: &Option<String>| raw.as_deref().is_none_or(str::is_empty);

    if variable.assign && is_empty(&raw) {
        if let Some(index) = arg_index {
            return Err(ShellError::recoverable(format!("Cannot assign to argument #{}", format_number(index))));
        }

        let value
            = interpolate_value(variable.default_value.as_deref().unwrap_or_default(), state, context)?;

        state.variables.insert(variable.name.clone(), value.clone());
        raw = Some(value);
    } else if let Some(default_value) = &variable.default_value && is_empty(&raw) {
        raw = Some(interpolate_value(default_value, state, context)?);
    } else if let Some(alternative_value) = &variable.alternative_value {
        raw = Some(match is_empty(&raw) {
            true => String::new(),
            false => interpolate_value(alternative_value, state, context)?,
        });
    }

    match raw {
        Some(raw) => Ok(Expansion::Text(raw)),
        None => Err(ShellError::recoverable(match arg_index {
            Some(index) => format!("Unbound argument #{}", format_number(index)),
            None => format!("Unbound variable \"{}\"", variable.name),
        })),
    }
}

const MAX_ARITHMETIC_INDIRECTIONS: usize = 100;

fn evaluate_arithmetic(arithmetic: &ArithmeticExpression, state: &mut ShellState, context: &Arc<Context>, depth: usize) -> Result<f64, ShellError> {
    match arithmetic {
        ArithmeticExpression::Number(value) => {
            // ZSH allows non-integers, while bash throws at the parser level
            if value.fract() != 0.0 || !value.is_finite() {
                return Err(ShellError::fatal(format!("Invalid number: \"{}\", only integers are allowed", format_number(*value))));
            }

            Ok(*value)
        },

        // Variables may contain numbers, or the names of other variables
        ArithmeticExpression::Variable(variable) => {
            if depth >= MAX_ARITHMETIC_INDIRECTIONS {
                return Err(ShellError::fatal(format!("Too many indirections while evaluating \"{}\"", variable.name)));
            }

            let mut quoted_variable = variable.clone();
            quoted_variable.quoted = true;

            let text = match evaluate_variable(&quoted_variable, state, context)? {
                Expansion::Text(text) => text,
                Expansion::Args(args) => args.join(" "),
            };

            let number
                = js_number(&text);

            match number.is_nan() {
                true => evaluate_arithmetic(&ArithmeticExpression::Variable(VariableSegment::new(text)), state, context, depth + 1),
                false => evaluate_arithmetic(&ArithmeticExpression::Number(number), state, context, depth + 1),
            }
        },

        ArithmeticExpression::Operation {operator, left, right} => {
            let left
                = evaluate_arithmetic(left, state, context, depth)?;
            let right
                = evaluate_arithmetic(right, state, context, depth)?;

            Ok(match operator {
                ArithmeticOperator::Addition => left + right,
                ArithmeticOperator::Subtraction => left - right,
                ArithmeticOperator::Multiplication => left * right,
                ArithmeticOperator::Division => {
                    if right == 0.0 {
                        return Err(ShellError::recoverable("Division by zero"));
                    }

                    (left / right).trunc()
                },
            })
        },
    }
}
