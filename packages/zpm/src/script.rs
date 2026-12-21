use std::{collections::BTreeMap, ffi::OsStr, io::Read, ops::ControlFlow, process::{ExitStatus, Output}, sync::{Arc, LazyLock}};

use serde::{Deserialize, Serialize};
use zpm_parsers::JsonDocument;
use zpm_primitives::Locator;
use zpm_utils::{exit_status_from_code, FromFileString, Hash64, Path, ToFileString, PATH_LIST_SEPARATOR, to_shell_line};
use regex::Regex;
use tokio::{io::{AsyncBufReadExt, BufReader}, process::{ChildStderr, ChildStdout, Command}};

use crate::{
    daemon::Stream,
    error::Error,
    project::Project,
    shims::{make_cmd_shim, make_sh_shim},
    trust::{ensure_project_trusted, ProjectTrustReason},
};

static CJS_LOADER_MATCHER: LazyLock<Regex> = LazyLock::new(|| regex::Regex::new(r#"\s*--require\s+(?:"[^"]*\.pnp\.c?js"|\S*\.pnp\.c?js)\s*"#).unwrap());
static ESM_LOADER_MATCHER: LazyLock<Regex> = LazyLock::new(|| regex::Regex::new(r#"\s*--experimental-loader\s+(?:"[^"]*\.pnp\.loader\.mjs"|\S*\.pnp\.loader\.mjs)\s*"#).unwrap());
static PACKAGE_MAP_MATCHER: LazyLock<Regex> = LazyLock::new(|| regex::Regex::new(r#"\s*--experimental-package-map(?:=|\s+)(?:"[^"]*"|'[^']*'|\S+)\s*"#).unwrap());
static JS_EXTENSION: LazyLock<Regex> = LazyLock::new(|| regex::Regex::new(r"\.[cm]?[jt]sx?$").unwrap());

fn make_python_entry_point_snippet(binary_name: &str, package_path: &Path, module: &str, object: &str) -> String {
    let binary_name
        = serde_json::to_string(binary_name).expect("expected valid binary name");
    let package_path
        = serde_json::to_string(&package_path.to_file_string()).expect("expected valid package path");
    let module
        = serde_json::to_string(module).expect("expected valid python module");
    let object
        = serde_json::to_string(object).expect("expected valid python object");

    let snippet = format!(
        "import importlib, sys\nsys.path.insert(0, {package_path})\nmodule = importlib.import_module({module})\nentry = module\nfor part in {object}.split('.'):\n    entry = getattr(entry, part)\nsys.argv[0] = {binary_name}\nsys.exit(entry())"
    );

    // The snippet ends up inside `.cmd` shims on Windows, which can't
    // contain multi-line arguments
    if cfg!(windows) {
        format!("exec({})", serde_json::to_string(&snippet).expect("expected valid python snippet"))
    } else {
        snippet
    }
}

/// The specifier used to register the PnP ESM loader. Node only accepts
/// URLs there on Windows, as `C:` would be interpreted as a protocol.
fn get_esm_loader_specifier(loader_path: &Path) -> String {
    #[cfg(windows)]
    if let Ok(url) = url::Url::from_file_path(loader_path.to_path_buf()) {
        return url.to_string();
    }

    quote_path_if_needed(&loader_path.to_native_string())
}

fn quote_path_if_needed(path: &str) -> String {
    if path.chars().any(char::is_whitespace) {
        serde_json::to_string(path).expect("expected valid path")
    } else {
        path.to_string()
    }
}

fn make_executable_wrapper(bin_dir: &Path, name: &str, argv0: &str, args: &[String]) -> Result<(), Error> {
    if cfg!(windows) {
        // cmd and PowerShell find the `.cmd` file through PATHEXT, whereas Git
        // Bash (which runs the scripts) looks for an extension-less script.
        bin_dir
            .with_join_str(format!("{}.cmd", name))
            .fs_write_text(make_cmd_shim(argv0, args))?;

        bin_dir
            .with_join_str(name)
            .fs_write_text(make_sh_shim(argv0, args))?;
    } else {
        bin_dir
            .with_join_str(name)
            .fs_write_text(make_sh_shim(argv0, args))?
            .fs_set_mode(0o755)?;
    }

    Ok(())
}

/// The shell used to run scripts. On Windows, it's the bash shipped with Git
/// for Windows (or any other bash found in the `PATH`), since cmd doesn't
/// understand the POSIX syntax used by package scripts.
fn get_script_shell() -> Result<String, Error> {
    #[cfg(windows)]
    {
        crate::shims::windows::find_bash()
            .map(|bash| bash.to_native_string())
            .ok_or(Error::ScriptShellNotFound)
    }

    #[cfg(not(windows))]
    {
        Ok("bash".to_string())
    }
}

pub(crate) fn is_node_script(p: Path) -> bool {
    if let Some(ext) = p.extname() {
        return JS_EXTENSION.is_match(ext);
    }

    let Ok(file) = std::fs::File::open(p.to_path_buf()) else {
        return true;
    };

    let mut buf
        = Vec::with_capacity(64);

    let read_result
        = file.take(buf.capacity() as u64)
            .read_to_end(&mut buf);

    if read_result.is_err() {
        return true;
    }

    let magic_bytes = buf.get(0..4)
        .and_then(|data| data.try_into().ok())
        .map(|bytes| u32::from_be_bytes(bytes));

    if let Some(magic) = magic_bytes {
        match magic {
            // OSX Universal Binary
            // Mach-O
            // ELF
            0xcafebabe | 0xcffaedfe | 0x7f454c46
                => return false,

            // DOS MZ Executable
            n if (n & 0xffff0000) == 0x4d5a0000
                => return false,

            _ => (),
        }
    }

    if buf.starts_with(b"#!") {
        let shebang_line
            = buf.iter()
                .position(|&b| b == b'\n')
                .map(|pos| &buf[..pos]);

        if let Some(line) = shebang_line {
            return line.ends_with(b"node");
        }
    }

    true
}

fn get_self_path() -> Result<Path, Error> {
    let self_path = std::env::var("YARNSW_EXEC_PATH")
        .ok()
        .map(|path| Path::from_file_string(&path))
        .unwrap_or_else(|| Path::current_exe())?;

    Ok(self_path)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinaryKind {
    Default,
    Node,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Binary {
    Path {
        path: Path,
        kind: BinaryKind,
    },

    /// A binary of a lazy package that hasn't been downloaded yet; calling
    /// it downloads the package first (cf the `lazy` module)
    Lazy {
        project_cwd: Path,
        locator: Locator,
        name: String,
    },
    PythonEntryPoint {
        name: String,
        package_path: Path,
        module: String,
        object: String,
    },
}

impl Binary {
    pub fn new_path(project: &Project, path_rel: Path) -> Self {
        let path_abs = project.project_cwd
            .with_join(&path_rel);

        let kind = match is_node_script(path_abs.clone()) {
            true => BinaryKind::Node,
            false => BinaryKind::Default,
        };

        Self::Path {
            path: path_abs,
            kind,
        }
    }

    pub fn new_python(name: String, package_path: Path, module: String, object: String) -> Self {
        Self::PythonEntryPoint {
            name,
            package_path,
            module,
            object,
        }
    }
}

/// The arguments of the Yarn command that downloads a lazy package and
/// runs one of its binaries (`yarn debug run-lazy-binary`).
fn lazy_binary_args(project_cwd: &Path, locator: &Locator, name: &str) -> Vec<String> {
    vec![
        "debug".to_string(),
        "run-lazy-binary".to_string(),
        project_cwd.to_file_string(),
        locator.to_file_string(),
        name.to_string(),
    ]
}

#[derive(Serialize)]
pub struct ScriptBinary {
    pub name: String,
    pub argv0: String,
    pub args: Vec<String>,
}

#[derive(Default, Serialize)]
pub struct ScriptBinaries {
    pub binaries: Vec<ScriptBinary>,
}

impl ScriptBinaries {
    pub fn new() -> Self {
        Self {
            binaries: Vec::new(),
        }
    }

    pub fn with_standard(mut self) -> Result<Self, Error> {
        let self_path = get_self_path()?
            .to_file_string();

        self.binaries.push(ScriptBinary {
            name: "run".to_string(),
            argv0: self_path.clone(),
            args: vec!["run".to_string()],
        });

        self.binaries.push(ScriptBinary {
            name: "yarn".to_string(),
            argv0: self_path.clone(),
            args: vec![],
        });

        self.binaries.push(ScriptBinary {
            name: "yarnpkg".to_string(),
            argv0: self_path.clone(),
            args: vec![],
        });

        self.binaries.push(ScriptBinary {
            name: "node-gyp".to_string(),
            argv0: self_path.clone(),
            args: vec!["run".to_string(), "--top-level".to_string(), "node-gyp".to_string()],
        });

        Ok(self)
    }

    pub fn with_package(mut self, binaries: &BTreeMap<String, Binary>, relative_to: &Path) -> Result<Self, Error> {
        for (name, binary) in binaries {
            match binary {
                Binary::Path {path, kind} => {
                    let binary_path_abs = relative_to
                        .with_join(path);

                    if *kind == BinaryKind::Node {
                        self.binaries.push(ScriptBinary {
                            name: name.clone(),
                            argv0: "node".to_string(),
                            args: vec![binary_path_abs.to_file_string()],
                        });
                    } else {
                        // Windows ignores shebangs, so we must spawn the interpreter ourselves
                        #[cfg(windows)]
                        if let Some((program, mut interpreter_args)) = crate::shims::get_windows_interpreter(&binary_path_abs) {
                            interpreter_args.push(binary_path_abs.to_file_string());

                            self.binaries.push(ScriptBinary {
                                name: name.clone(),
                                argv0: program,
                                args: interpreter_args,
                            });

                            continue;
                        }

                        self.binaries.push(ScriptBinary {
                            name: name.clone(),
                            argv0: binary_path_abs.to_file_string(),
                            args: vec![],
                        });
                    }
                },

                Binary::Lazy {project_cwd, locator, name: binary_name} => {
                    self.binaries.push(ScriptBinary {
                        name: name.clone(),
                        argv0: get_self_path()?.to_file_string(),
                        args: lazy_binary_args(project_cwd, locator, binary_name),
                    });
                },

                Binary::PythonEntryPoint {
                    name: entry_name,
                    package_path,
                    module,
                    object,
                } => {
                    debug_assert_eq!(entry_name, name);

                    self.binaries.push(ScriptBinary {
                        name: name.clone(),
                        argv0: "python".to_string(),
                        args: vec![
                            "-c".to_string(),
                            make_python_entry_point_snippet(name, package_path, module, object),
                        ],
                    });
                },
            }
        }

        Ok(self)
    }
}

#[derive(Debug)]
pub enum ScriptResult {
    Success(Output),
    Failure(Output, String, String),
}

impl ScriptResult {
    pub fn new_success() -> Self {
        Self::Success(Output {
            status: exit_status_from_code(0),
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }

    pub fn new(output: Output, cmd: &std::process::Command) -> Self {
        if output.status.success() {
            Self::Success(output)
        } else {
            Self::Failure(output, cmd.get_program().to_str().unwrap().to_string(), to_shell_line(cmd).unwrap())
        }
    }

    pub fn success(&self) -> bool {
        matches!(self, Self::Success(_))
    }

    pub fn ok(self) -> Result<Self, Error> {
        match self {
            Self::Success(_) => {
                Ok(self)
            },

            Self::Failure(output, program, shell_line) => {
                if let Ok(temp_dir) = Path::temp_dir() {
                    let log_path = temp_dir
                        .with_join_str("error.log");

                    let stdout
                        = String::from_utf8_lossy(&output.stdout);
                    let stderr
                        = String::from_utf8_lossy(&output.stderr);

                    // open a fd and write stdout/err into it
                    let log_write = log_path
                        .fs_write_text(format!("=== COMMAND ===\n\n{}\n\n=== STDOUT ===\n\n{}\n=== STDERR ===\n\n{}", shell_line, stdout, stderr));

                    if log_write.is_ok() {
                        Err(Error::ChildProcessFailedWithLog(program, log_path))
                    } else {
                        Err(Error::ChildProcessFailed(program))
                    }
                } else {
                    Err(Error::ChildProcessFailed(program))
                }
            },
        }
    }

    pub fn output(self) -> Output {
        match self {
            Self::Success(output) => output,
            Self::Failure(output, _, _) => output,
        }
    }

    pub fn stdout_text(self) -> Result<String, Error> {
        let output
            = self.output();

        let text
            = String::from_utf8(output.stdout)?
                .trim()
                .to_string();

        Ok(text)
    }
}

impl From<ScriptResult> for ExitStatus {
    fn from(val: ScriptResult) -> Self {
        match val {
            ScriptResult::Success(output) => output.status,
            ScriptResult::Failure(output, _, _) => output.status,
        }
    }
}

/// Target output mode for script execution.
#[derive(Clone, Debug, Default)]
pub enum TargetOutput {
    /// Inherit stdout/stderr from parent process (direct to terminal).
    Inherit,
    /// Buffer all stdout/stderr and return in ScriptResult (default).
    #[default]
    Buffers,
}

/// A running script process with piped output.
pub struct RunningScript {
    pub child: tokio::process::Child,
    program: String,

    /// Lets the script be killed along with everything it spawned, which
    /// also happens if the script is dropped without being released first
    #[cfg(windows)]
    job: zpm_utils::WindowsProcessJob,
}

impl RunningScript {
    /// Wait for the script to complete and return the result.
    pub async fn wait(mut self) -> Result<ScriptResult, Error> {
        let status = self.child.wait().await?;
        let output = Output {
            status,
            stdout: Vec::new(),
            stderr: Vec::new(),
        };

        let program
            = self.program.clone();

        self.release();

        Ok(if status.success() {
            ScriptResult::Success(output)
        } else {
            ScriptResult::Failure(output, program.clone(), program)
        })
    }

    /// Resolves once the script has been forcefully terminated, along with
    /// everything it spawned.
    #[cfg(windows)]
    pub async fn killed(&self) {
        self.job.killed().await
    }

    /// To call once the script is over: the processes it may have left in
    /// the background keep running. They're in its process group on POSIX,
    /// so they can still be signaled; Windows has no handle on them anymore.
    pub fn release(self) {
        #[cfg(windows)]
        self.job.release();
    }
}

/// Reads what a child process writes to its stdout and stderr, line by line
/// and as it comes, until both pipes are closed or `on_line` breaks.
///
/// Lines of one stream are reported in the order they were written. Two
/// pipes don't tell how their contents interleave, so lines of different
/// streams are reported in the order they became readable: the order a
/// terminal would have shown, unless the child wrote to both streams
/// before we got to read either.
///
/// A stream that can't be read (typically because it isn't valid UTF-8) is
/// reported once, then treated as closed.
pub async fn read_output_lines<F>(stdout: ChildStdout, stderr: ChildStderr, mut on_line: F) where F: FnMut(Stream, std::io::Result<String>) -> ControlFlow<()> {
    let mut stdout_lines
        = BufReader::new(stdout).lines();
    let mut stderr_lines
        = BufReader::new(stderr).lines();

    let mut is_stdout_open
        = true;
    let mut is_stderr_open
        = true;

    while is_stdout_open || is_stderr_open {
        let (stream, line) = tokio::select! {
            line = stdout_lines.next_line(), if is_stdout_open => (Stream::Stdout, line),
            line = stderr_lines.next_line(), if is_stderr_open => (Stream::Stderr, line),
        };

        let is_open = match stream {
            Stream::Stdout => &mut is_stdout_open,
            Stream::Stderr => &mut is_stderr_open,
        };

        let Some(line) = line.transpose() else {
            *is_open = false;
            continue;
        };

        if line.is_err() {
            *is_open = false;
        }

        if on_line(stream, line).is_break() {
            return;
        }
    }
}

pub struct ScriptEnvironment {
    cwd: Path,
    binaries: ScriptBinaries,
    env: BTreeMap<String, Option<String>>,
    node_args: Vec<String>,
    target_output: TargetOutput,
    stdin: Option<String>,
    signal_delegation: bool,
    trust_check_enabled: bool,
    trust_check_project_cwd: Option<Path>,
    venv_bin: Option<Path>,
    global_folder: Option<Path>,
}

impl ScriptEnvironment {
    pub fn new() -> Result<Self, Error> {
        let mut value = Self {
            cwd: Path::current_dir().unwrap(),
            binaries: ScriptBinaries::new().with_standard()?,
            env: BTreeMap::new(),
            node_args: Vec::new(),
            target_output: TargetOutput::default(),
            stdin: None,
            signal_delegation: false,
            trust_check_enabled: false,
            trust_check_project_cwd: None,
            venv_bin: None,
            global_folder: None,
        };

        if let Ok(val) = std::env::var("YARNSW_DETECTED_ROOT") {
            value.env.insert("YARNSW_DETECTED_ROOT".to_string(), Some(val));
        }

        // The scripts we run while installing (builds, ...) may call Yarn
        // on the project; they mustn't wait for the install lock we hold
        if let Some(val) = crate::install_lock::env_value() {
            value.env.insert(crate::install_lock::INSTALL_LOCK_ENV_NAME.to_string(), Some(val));
        }

        let self_path
            = get_self_path()?;

        value.env.insert("npm_execpath".to_string(), Some(self_path.to_native_string()));
        value.env.insert("npm_config_user_agent".to_string(), Some(format!("yarn/{}", zpm_switch::get_bin_version())));

        Ok(value)
    }

    // fn prepend_env(&mut self, key: &str, separator: char, value: &str) {
    //     let current = self.env.entry(key.to_string())
    //         .or_insert(std::env::var(key).unwrap_or_default());

    //     if !current.is_empty() {
    //         current.insert(0, separator);
    //     }

    //     current.insert_str(0, value);
    // }

    fn append_env(&mut self, key: &str, separator: char, value: &str) {
        let current = self.env.entry(key.to_string())
            .or_insert_with(|| std::env::var(key).ok());

        match current {
            Some(existing) => {
                if !existing.is_empty() {
                    existing.push(separator);
                }
                existing.push_str(value);
            },

            None => {
                *current = Some(value.to_string());
            },
        }
    }

    pub fn with_env(mut self, env: BTreeMap<String, String>) -> Self {
        for (key, value) in env {
            self.env.insert(key, Some(value));
        }
        self
    }

    pub fn with_env_variable(mut self, key: &str, value: &str) -> Self {
        self.env.insert(key.to_string(), Some(value.to_string()));
        self
    }

    pub fn delete_env_variable(mut self, key: &str) -> Self {
        self.env.insert(key.to_string(), None);
        self
    }

    pub fn with_node_args(mut self, args: Vec<String>) -> Self {
        self.node_args = args;
        self
    }

    pub fn enable_shell_forwarding(mut self) -> Self {
        self.target_output = TargetOutput::Inherit;
        self
    }

    pub fn with_stdin(mut self, stdin: Option<String>) -> Self {
        self.stdin = stdin;
        self
    }

    /// Enables signal delegation mode.
    ///
    /// When enabled, SIGINT and SIGTERM are ignored in the parent process
    /// while waiting for child processes to complete. This allows the child
    /// to handle the signals and exit gracefully, with its exit code properly
    /// propagated.
    pub fn enable_signal_delegation(mut self) -> Self {
        self.signal_delegation = true;
        self
    }

    pub fn enable_trust_check(mut self) -> Self {
        self.trust_check_enabled = true;
        self
    }

    pub fn with_project(mut self, project: &Project) -> Self {
        self.remove_pnp_loader();

        // Inject environment variables from .env files
        for (key, value) in &project.config.env_files {
            self.env.insert(key.clone(), Some(value.clone()));
        }

        if let Some(pnp_path) = project.pnp_path().if_exists() {
            self.append_env("NODE_OPTIONS", ' ', &format!("--require {}", quote_path_if_needed(&pnp_path.to_native_string())));
        }

        if let Some(pnp_loader_path) = project.pnp_loader_path().if_exists() {
            self.append_env("NODE_OPTIONS", ' ', &format!("--experimental-loader {}", get_esm_loader_specifier(&pnp_loader_path)));
        }

        self.refresh_package_map(project);

        self.env.insert("PROJECT_CWD".to_string(), Some(project.project_cwd.to_native_string()));
        self.env.insert("INIT_CWD".to_string(), Some(project.project_cwd.with_join(&project.shell_cwd).to_native_string()));
        self.env.insert("CACHE_CWD".to_string(), Some(project.preferred_cache_path().to_native_string()));
        self.trust_check_project_cwd = Some(project.project_cwd.clone());
        self.global_folder = Some(project.config.settings.global_folder.value.clone());

        self
    }

    fn remove_pnp_loader(&mut self) {
        let current = self.env.get("NODE_OPTIONS")
            .and_then(|opt| opt.clone())
            .or_else(|| std::env::var("NODE_OPTIONS").ok());

        let Some(current) = current else {
            return;
        };

        let updated = CJS_LOADER_MATCHER.replace_all(&current, " ");
        let updated = ESM_LOADER_MATCHER.replace_all(&updated, " ");
        let updated = PACKAGE_MAP_MATCHER.replace_all(&updated, " ");
        let updated = updated.trim();

        if current != updated {
            // When set to an empty string, some tools consider it as explicitly
            // set to the empty value, and do not set their own value.
            if updated.is_empty() {
                self.env.insert("NODE_OPTIONS".to_string(), None);
            } else {
                self.env.insert("NODE_OPTIONS".to_string(), Some(updated.to_string()));
            }
        }
    }

    fn refresh_package_map(&mut self, project: &Project) {
        self.remove_package_map();

        if !project.config.settings.node_experimental_package_map.value {
            return;
        }

        let cwd_rel_path = if self.cwd.is_absolute() {
            self.cwd.forward_relative_to(&project.project_cwd)
        } else {
            Some(self.cwd.clone())
        };

        let package_map_workspace = cwd_rel_path
            .as_ref()
            .and_then(|cwd_rel_path| project.try_island_by_rel_path(cwd_rel_path, zpm_config::IslandLinker::NodeModules));

        if package_map_workspace.is_none()
            && project.config.settings.node_linker.value == zpm_config::NodeLinker::Pnp
        {
            return;
        }

        if let Some(package_map_path) = project.package_map_path(package_map_workspace).if_exists() {
            self.append_env("NODE_OPTIONS", ' ', &format!("--experimental-package-map={}", quote_path_if_needed(&package_map_path.to_native_string())));
        }
    }

    fn remove_package_map(&mut self) {
        let current = self.env.get("NODE_OPTIONS")
            .and_then(|opt| opt.clone())
            .or_else(|| std::env::var("NODE_OPTIONS").ok());

        let Some(current) = current else {
            return;
        };

        let updated = PACKAGE_MAP_MATCHER.replace_all(&current, " ");
        let updated = updated.trim();

        if current != updated {
            if updated.is_empty() {
                self.env.insert("NODE_OPTIONS".to_string(), None);
            } else {
                self.env.insert("NODE_OPTIONS".to_string(), Some(updated.to_string()));
            }
        }
    }

    pub fn without_pnp_loader(mut self) -> Self {
        self.remove_pnp_loader();
        self
    }

    async fn ensure_trusted(&self) -> Result<(), Error> {
        if !self.trust_check_enabled {
            return Ok(());
        }

        let Some(project_cwd) = &self.trust_check_project_cwd else {
            return Ok(());
        };

        ensure_project_trusted(project_cwd, ProjectTrustReason::InstallScripts).await
    }

    pub fn with_standard_binaries(mut self) -> Self {
        self.binaries = ScriptBinaries::new().with_standard().unwrap();
        self
    }

    fn attach_package_variables(&mut self, project: &Project, locator: &Locator) -> Result<(), Error> {
        let install_state = project.install_state.as_ref()
            .ok_or(Error::InstallStateNotFound)?;

        let resolution = project.package_resolution_tree(locator)?.locator_resolutions.get(locator)
            .expect("Expected active package to have a resolution tree");

        // TODO (but do we really need to do this?): We may return the wrong
        // location when a same package is hoisted in multiple places, since
        // we only return the first one we find.
        //
        let package_location_rel = install_state.locations_by_package.get(locator)
            .expect("Expected the package to be installed");

        let manifest_location_abs = project.project_cwd
            .with_join(package_location_rel)
            .with_join_str("package.json");

        self.env.insert("npm_package_name".to_string(), Some(locator.ident.to_file_string()));
        self.env.insert("npm_package_version".to_string(), Some(resolution.version.to_file_string()));
        self.env.insert("npm_package_json".to_string(), Some(manifest_location_abs.to_native_string()));

        Ok(())
    }

    pub fn with_package(mut self, project: &Project, locator: &Locator) -> Result<Self, Error> {
        let install_state = project.install_state
            .as_ref()
            .ok_or(Error::InstallStateNotFound)?;

        let package_cwd_rel = install_state.locations_by_package.get(locator)
            .expect("Expected the package to be installed");

        self.cwd = project.project_cwd
            .with_join(package_cwd_rel);

        self.attach_package_variables(project, locator)?;
        self.refresh_package_map(project);
        self.attach_venv(project, package_cwd_rel);

        let binaries
            = project.package_visible_binaries(locator)?;

        self.binaries = self.binaries
            .with_package(&binaries, &project.project_cwd)?;

        Ok(self)
    }

    /// Workspaces of venv islands run their scripts within their venv, so
    /// `python`, `pytest`, etc. resolve to the venv's binaries.
    fn attach_venv(&mut self, project: &Project, package_cwd_rel: &Path) {
        let Some(workspace) = project.try_island_by_rel_path(package_cwd_rel, zpm_config::IslandLinker::Venv) else {
            return;
        };

        let venv
            = crate::linker::venv::workspace_venv_path(&workspace.path);

        if !venv.with_join_str("bin").fs_exists() {
            return;
        }

        self.env.insert("VIRTUAL_ENV".to_string(), Some(venv.to_native_string()));
        self.venv_bin = Some(venv.with_join_str("bin"));
    }

    pub fn with_cwd(mut self, cwd: Path) -> Self {
        self.cwd = cwd;
        self
    }

    /// Where the binary wrappers are stored: the project's global folder when
    /// we have one, the default global folder otherwise. The wrappers are
    /// cheap to recreate, so we fallback to the temporary folder when there's
    /// no home directory to compute the default from.
    fn binaries_root(&self) -> Result<Path, Error> {
        if let Some(global_folder) = &self.global_folder {
            return Ok(global_folder.clone());
        }

        let context = zpm_config::ConfigurationContext {
            env: std::env::vars().collect(),
            user_cwd: None,
            project_cwd: None,
            package_cwd: None,
        };

        let global_folder
            = zpm_config::compute_global_folder(&context);

        if global_folder.is_empty() {
            return Ok(Path::temp_root_dir()?.with_join_str("zpm"));
        }

        Ok(global_folder)
    }

    fn install_binaries(&mut self) -> Result<Path, Error> {
        let hash
            = Hash64::from_string(&JsonDocument::to_string(&self.binaries)?);
        let dir_name
            = format!("binaries/zpm-{}", hash.to_file_string());

        let dir = self.binaries_root()?
            .with_join_str(&dir_name);

        if !dir.fs_exists() {
            let temp_dir
                = Path::temp_dir()?;

            temp_dir
                .fs_create_dir_all()?;

            for binary in &self.binaries.binaries {
                make_executable_wrapper(&temp_dir, &binary.name, &binary.argv0, &binary.args)?;
            }

            dir
                .fs_create_parent()?;

            temp_dir
                .fs_concurrent_move(&dir)?;
        }

        Ok(dir)
    }

    /// Installs the binaries, and returns the folder containing them along
    /// with the `PATH` that lets the processes we spawn find them.
    fn prepare_path(&mut self) -> Result<(Path, String), Error> {
        let bin_dir = self.install_binaries()?;

        let bin_dir_str
            = bin_dir.to_native_string();

        let env_path = self.env.get("PATH")
            .cloned()
            .unwrap_or_else(|| std::env::var("PATH").ok())
            .unwrap_or_default();

        let mut next_env_path = match env_path.is_empty() {
            true => bin_dir_str,
            false => format!("{}{}{}", bin_dir_str, PATH_LIST_SEPARATOR, env_path),
        };

        if let Some(venv_bin) = &self.venv_bin {
            next_env_path = format!("{}{}{}", venv_bin.to_native_string(), PATH_LIST_SEPARATOR, next_env_path);
        }

        Ok((bin_dir, next_env_path))
    }

    /// Prepares a command with the current environment settings.
    fn prepare_command(&mut self, program: &str, args: &[String]) -> Result<(Command, Path), Error> {
        let (bin_dir, next_env_path)
            = self.prepare_path()?;

        let bin_dir_str
            = bin_dir.to_native_string();

        // Rust only looks for `.exe` files when resolving programs on Windows,
        // so we resolve them ourselves to also find `.cmd` files (our shims,
        // but also tools like npm or pnpm).
        #[cfg(windows)]
        let mut cmd = match crate::shims::windows::resolve_program(program, &next_env_path) {
            Some(resolved_program) => Command::new(resolved_program),
            None => Command::new(program),
        };

        #[cfg(not(windows))]
        let mut cmd = Command::new(program);

        cmd.current_dir(self.cwd.to_path_buf());

        for (key, value) in &self.env {
            match value {
                Some(val) => {
                    cmd.env(key, val);
                },
                None => {
                    cmd.env_remove(key);
                },
            };
        }

        cmd.env("PATH", next_env_path);
        cmd.env("BERRY_BIN_FOLDER", bin_dir_str);

        // The MSYS bash doesn't parse its command line like other programs do
        #[cfg(windows)]
        if crate::shims::is_posix_shell(cmd.as_std().get_program().as_ref()) {
            for arg in args {
                cmd.raw_arg(crate::shims::msys_quote_arg(arg));
            }
        } else {
            cmd.args(args);
        }

        #[cfg(not(windows))]
        cmd.args(args);

        if self.stdin.is_some() {
            cmd.stdin(std::process::Stdio::piped());
        }

        Ok((cmd, bin_dir))
    }

    pub async fn run_exec<I, S>(&mut self, program: &str, args: I) -> Result<ScriptResult, Error> where I: IntoIterator<Item = S>, S: AsRef<str> {
        self.ensure_trusted().await?;

        let args = args.into_iter()
            .map(|arg| arg.as_ref().to_string())
            .collect::<Vec<_>>();

        let (mut cmd, _) = self.prepare_command(program, &args)?;

        // Configure stdout/stderr based on target_output
        match &self.target_output {
            TargetOutput::Inherit => {
                // Output goes directly to terminal
            },
            TargetOutput::Buffers => {
                cmd.stdout(std::process::Stdio::piped());
                cmd.stderr(std::process::Stdio::piped());
            },
        }

        let mut child = cmd.spawn()
            .map_err(|e| Error::SpawnFailed { name: program.to_string(), path: self.cwd.clone(), error: Arc::new(Box::new(e)) })?;

        // The input is written while the output is being read: a process
        // that answers as it reads (`git cat-file --batch`, say) stops
        // reading once nobody drains what it writes, and writing the whole
        // input upfront would then wait forever for it to resume.
        let stdin_writer = match (&self.stdin, child.stdin.take()) {
            (Some(stdin), Some(mut child_stdin)) => {
                let stdin
                    = stdin.clone().into_bytes();

                Some(tokio::spawn(async move {
                    use tokio::io::AsyncWriteExt;

                    // The process is free to exit without reading everything
                    let _ = child_stdin.write_all(&stdin).await;
                }))
            },

            _ => None,
        };

        // If signal delegation is enabled, ignore SIGINT/SIGTERM while waiting
        // for the child. This allows the child to handle signals and exit gracefully.
        #[cfg(any(unix, windows))]
        let _guard = if self.signal_delegation {
            Some(zpm_utils::IgnoreSignals::new())
        } else {
            None
        };

        let output = match &self.target_output {
            TargetOutput::Inherit => {
                Output {
                    status: child.wait().await.unwrap(),
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                }
            },
            TargetOutput::Buffers => {
                child.wait_with_output().await.unwrap()
            },
        };

        if let Some(stdin_writer) = stdin_writer {
            let _ = stdin_writer.await;
        }

        Ok(ScriptResult::new(output, cmd.as_std()))
    }

    /// Spawns a command and returns the running process with piped stdout/stderr.
    /// Use this when you need to read output incrementally (e.g., for interlaced task output).
    pub async fn spawn_exec<I, S>(&mut self, program: &str, args: I) -> Result<RunningScript, Error> where I: IntoIterator<Item = S>, S: AsRef<str> {
        self.ensure_trusted().await?;

        let args = args.into_iter()
            .map(|arg| arg.as_ref().to_string())
            .collect::<Vec<_>>();

        let (mut cmd, _) = self.prepare_command(program, &args)?;

        cmd.stdout(std::process::Stdio::piped());
        cmd.stderr(std::process::Stdio::piped());

        // Put the child in its own process group so we can kill the entire group if needed
        #[cfg(unix)]
        cmd.process_group(0);

        // Windows has no process groups; a job fills the same role, as long
        // as the child joins it before spawning processes of its own, hence
        // why it starts suspended
        #[cfg(windows)]
        {
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;
            cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | zpm_utils::WindowsProcessJob::CREATION_FLAGS);
        }

        let mut child = cmd.spawn()
            .map_err(|e| Error::SpawnFailed { name: program.to_string(), path: self.cwd.clone(), error: Arc::new(Box::new(e)) })?;

        #[cfg(windows)]
        let job = match (child.id(), child.raw_handle()) {
            (Some(pid), Some(handle)) => zpm_utils::WindowsProcessJob::track(pid, handle),
            _ => Err(std::io::Error::other("The process exited before it was resumed")),
        }.map_err(|e| Error::SpawnFailed { name: program.to_string(), path: self.cwd.clone(), error: Arc::new(Box::new(e)) })?;

        if let Some(stdin) = &self.stdin {
            if let Some(mut child_stdin) = child.stdin.take() {
                use tokio::io::AsyncWriteExt;
                child_stdin.write_all(stdin.as_bytes()).await.unwrap();
            }
        }

        Ok(RunningScript {
            child,
            program: program.to_string(),

            #[cfg(windows)]
            job,
        })
    }

    pub async fn run_binary<I, S>(&mut self, binary: &Binary, args: I) -> Result<ScriptResult, Error> where I: IntoIterator<Item = S>, S: AsRef<str> {
        match binary {
            Binary::Path {path, kind: BinaryKind::Node} => {
                let mut node_args = self.node_args.clone();

                node_args.push(path.to_file_string());
                node_args.extend(args.into_iter().map(|arg| arg.as_ref().to_string()));

                self.run_exec("node", node_args).await
            },

            Binary::Path {path, kind: BinaryKind::Default} => {
                // Windows ignores shebangs, so we must spawn the interpreter ourselves
                #[cfg(windows)]
                if let Some((program, mut interpreter_args)) = crate::shims::get_windows_interpreter(path) {
                    interpreter_args.push(path.to_native_string());
                    interpreter_args.extend(args.into_iter().map(|arg| arg.as_ref().to_string()));

                    return self.run_exec(&program, interpreter_args).await;
                }

                self.run_exec(&path.to_native_string(), args).await
            },

            Binary::Lazy {project_cwd, locator, name} => {
                let mut lazy_args
                    = lazy_binary_args(project_cwd, locator, name);

                lazy_args.extend(args.into_iter().map(|arg| arg.as_ref().to_string()));

                self.run_exec(&get_self_path()?.to_native_string(), lazy_args).await
            },

            Binary::PythonEntryPoint {name, package_path, module, object} => {
                let mut python_args = vec![
                    "-c".to_string(),
                    make_python_entry_point_snippet(name, package_path, module, object),
                ];

                python_args.extend(args.into_iter().map(|arg| arg.as_ref().to_string()));

                self.run_exec("python", &python_args).await
            },
        }
    }

    /// Runs a script through the portable shell, which behaves the same on
    /// every platform. The arguments are available as `$0`, `$1`, `$@`, ...;
    /// scripts that don't reference them get them appended to their last
    /// command instead.
    pub async fn run_script<I, S>(&mut self, script: &str, args: I) -> Result<ScriptResult, Error> where I: IntoIterator<Item = S>, S: AsRef<OsStr> + ToString {
        self.ensure_trusted().await?;

        let args = args.into_iter()
            .map(|arg| arg.to_string())
            .collect::<Vec<_>>();

        let (bin_dir, next_env_path)
            = self.prepare_path()?;

        // The options start from the environment of our process
        let mut options
            = zpm_shell::ExecuteOptions::new(self.cwd.to_path_buf());

        for (key, value) in &self.env {
            match value {
                Some(value) => options.env.set(key, value),
                None => { options.env.remove(key); },
            }
        }

        options.env.set("PATH", next_env_path);
        options.env.set("BERRY_BIN_FOLDER", bin_dir.to_native_string());

        options.cwd
            = get_logical_cwd(&self.cwd, options.env.get("PWD"));

        let spawn_error = |error: std::io::Error| {
            Error::SpawnFailed {name: script.to_string(), path: self.cwd.clone(), error: Arc::new(Box::new(error))}
        };

        #[cfg(windows)]
        {
            options = options
                .with_command_factory(Arc::new(make_windows_command));
        }

        // Written from a thread of its own, since the script may only read its
        // input as it writes its output (see `run_exec`)
        let stdin_writer = match &self.stdin {
            Some(input) => {
                let (reader, writer)
                    = zpm_shell::pipe().map_err(spawn_error)?;

                options = options
                    .with_stdin(reader);

                let input
                    = input.clone().into_bytes();

                Some(std::thread::spawn(move || {
                    // The script is free to exit without reading everything
                    let _ = writer.write_all(&input);
                }))
            },

            // The options default to our own streams
            None => None,
        };

        let output_readers = match self.target_output {
            TargetOutput::Inherit => None,

            TargetOutput::Buffers => {
                let (stdout_reader, stdout_writer)
                    = zpm_shell::pipe().map_err(spawn_error)?;
                let (stderr_reader, stderr_writer)
                    = zpm_shell::pipe().map_err(spawn_error)?;

                options = options
                    .with_stdout(stdout_writer)
                    .with_stderr(stderr_writer);

                let read_all = |reader: zpm_shell::Handle| {
                    std::thread::spawn(move || reader.read_to_end().unwrap_or_default())
                };

                Some((read_all(stdout_reader), read_all(stderr_reader)))
            },
        };

        // The shell keeps running the commands it spawns even when we receive
        // a signal, so they get the chance to exit gracefully; it only skips
        // the commands that follow.
        let signals
            = self.signal_delegation.then(|| Arc::new(zpm_utils::InterceptSignals::new()));

        if let Some(signals) = &signals {
            let signals
                = signals.clone();

            options = options
                .with_interrupt(Arc::new(move || signals.received().map(|signal| 128 + signal)));
        }

        let stderr
            = options.stderr.clone();

        let script_owned
            = script.to_string();

        let output = tokio::task::spawn_blocking(move || {
            let exit_code = match zpm_shell::execute(&script_owned, &args, options) {
                Ok(exit_code) => exit_code,

                Err(error) => {
                    let message = match error {
                        zpm_shell::ShellError::Syntax(error) => format!("Syntax error in the script: {}\n", error),
                        error => format!("{}\n", error),
                    };

                    let _ = stderr.write_str(&message);
                    1
                },
            };

            drop(signals);
            drop(stderr);

            if let Some(stdin_writer) = stdin_writer {
                let _ = stdin_writer.join();
            }

            let (stdout, stderr) = match output_readers {
                Some((stdout_reader, stderr_reader)) => (
                    stdout_reader.join().unwrap_or_default(),
                    stderr_reader.join().unwrap_or_default(),
                ),

                None => (Vec::new(), Vec::new()),
            };

            Output {
                status: exit_status_from_code(exit_code),
                stdout,
                stderr,
            }
        }).await.map_err(|error| spawn_error(std::io::Error::other(error)))?;

        Ok(match output.status.success() {
            true => ScriptResult::Success(output),
            false => ScriptResult::Failure(output, script.to_string(), script.to_string()),
        })
    }

    /// Spawns a script and returns the running process with piped stdout/stderr.
    /// Use this when you need to read output incrementally (e.g., for interlaced task output).
    pub async fn spawn_script<I, S>(&mut self, script: &str, args: I) -> Result<RunningScript, Error> where I: IntoIterator<Item = S>, S: AsRef<OsStr> + ToString {
        // Pass args as bash positional parameters ($1, $2, etc.)
        // Format: bash -c "script" yarn-script arg1 arg2 ...
        let mut bash_args = vec!["-c".to_string(), script.to_string(), "yarn-script".to_string()];
        for arg in args {
            bash_args.push(arg.to_string());
        }

        let shell
            = get_script_shell()?;

        self.spawn_exec(&shell, bash_args.iter().map(|s| s.as_str())).await
    }
}

/// The path to run a script from. POSIX shells keep the path that `$PWD`
/// gives to their working directory, which may go through symlinks (unlike
/// the one the system gives), as long as it points to that same directory.
fn get_logical_cwd(cwd: &Path, pwd: Option<&str>) -> std::path::PathBuf {
    let cwd
        = cwd.to_path_buf();

    let Some(pwd) = pwd.filter(|_| cfg!(unix)).map(std::path::PathBuf::from) else {
        return cwd;
    };

    let is_normalized
        = pwd.is_absolute() && pwd.components().all(|component| !matches!(component, std::path::Component::CurDir | std::path::Component::ParentDir));

    match (is_normalized, std::fs::canonicalize(&pwd), std::fs::canonicalize(&cwd)) {
        (true, Ok(pwd_target), Ok(cwd_target)) if pwd_target == cwd_target => pwd,
        _ => cwd,
    }
}

/// Spawns the programs of the scripts on Windows, which knows neither our
/// `.cmd` shims (Rust only looks for `.exe` files in the `PATH`) nor
/// shebangs.
#[cfg(windows)]
fn make_windows_command(program: &str, args: &[String], context: &zpm_shell::CommandContext) -> std::process::Command {
    use std::os::windows::process::CommandExt;

    let path_env
        = context.env.get("PATH").unwrap_or_default();

    let resolve = |program: &str| {
        crate::shims::windows::resolve_program(program, path_env)
            .unwrap_or_else(|| std::path::PathBuf::from(program))
    };

    let mut resolved_program
        = resolve(program);

    let mut final_args
        = Vec::new();

    let interpreter = Path::try_from(resolved_program.clone()).ok()
        .and_then(|path| crate::shims::get_windows_interpreter(&path).map(|interpreter| (interpreter, path)));

    if let Some(((interpreter, interpreter_args), path)) = interpreter {
        resolved_program = resolve(&interpreter);
        final_args.extend(interpreter_args);
        final_args.push(path.to_native_string());
    }

    final_args.extend(args.iter().cloned());

    let mut command
        = std::process::Command::new(&resolved_program);

    // The MSYS bash doesn't parse its command line like other programs do
    if crate::shims::is_posix_shell(&resolved_program) {
        for arg in &final_args {
            command.raw_arg(crate::shims::msys_quote_arg(arg));
        }
    } else {
        command.args(&final_args);
    }

    command
}
