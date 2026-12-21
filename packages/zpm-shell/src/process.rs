use std::path::Path;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex};

use crate::environment::Environment;
use crate::error::ShellError;
use crate::interpreter::Stdio;

/// What a command factory knows about the command to spawn.
pub struct CommandContext<'a> {
    pub cwd: &'a Path,
    pub env: &'a Environment,
}

/// Creates the `Command` used to spawn a program, given its name and
/// arguments. It's the place to resolve programs and arguments in
/// platform-specific ways; the shell configures the working directory, the
/// environment, and the standard streams of the command afterwards.
pub type CommandFactory = Arc<dyn Fn(&str, &[String], &CommandContext) -> std::process::Command + Send + Sync>;

static ACTIVE_CHILDREN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// The ids of the processes currently spawned by shells of this process, so
/// that signals received by the process can be forwarded to them.
pub fn active_children() -> Vec<u32> {
    ACTIVE_CHILDREN.lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

struct ActiveChild(u32);

impl ActiveChild {
    fn register(pid: u32) -> Self {
        ACTIVE_CHILDREN.lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(pid);

        ActiveChild(pid)
    }
}

impl Drop for ActiveChild {
    fn drop(&mut self) {
        let mut children = ACTIVE_CHILDREN.lock()
            .unwrap_or_else(|error| error.into_inner());

        if let Some(index) = children.iter().position(|pid| *pid == self.0) {
            children.swap_remove(index);
        }
    }
}

/// Relative paths to programs (`./foo`, `bin/foo`) are relative to the
/// working directory of the shell, which isn't the one of the process.
fn resolve_program(name: &str, cwd: &Path) -> String {
    let has_separator
        = name.contains('/') || (cfg!(windows) && name.contains('\\'));

    if has_separator && Path::new(name).is_relative() {
        cwd.join(name).to_string_lossy().into_owned()
    } else {
        name.to_string()
    }
}

pub(crate) fn exit_code_from_status(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;

        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }

    status.code().unwrap_or(1)
}

pub(crate) fn run_process(name: &str, args: &[String], stdio: Stdio, cwd: &Path, env: &Environment, factory: Option<&CommandFactory>) -> Result<i32, ShellError> {
    let program
        = resolve_program(name, cwd);

    let mut command = match factory {
        Some(factory) => {
            factory(&program, args, &CommandContext {cwd, env})
        },

        None => {
            let mut command = std::process::Command::new(&program);
            command.args(args);
            command
        },
    };

    command.current_dir(cwd);
    command.env_clear();
    command.envs(env.iter());

    command.stdin(stdio.stdin.to_stdio().map_err(ShellError::from_io)?);
    command.stdout(stdio.stdout.to_stdio().map_err(ShellError::from_io)?);
    command.stderr(stdio.stderr.to_stdio().map_err(ShellError::from_io)?);

    let spawn_result
        = command.spawn();

    // The command holds copies of the streams we gave it; they must be closed
    // so that the process on the other end of a pipe notices when this one
    // exits.
    drop(command);

    let mut child = match spawn_result {
        Ok(child) => child,
        Err(error) => {
            let (message, exit_code) = match error.kind() {
                std::io::ErrorKind::NotFound => (format!("command not found: {}\n", name), 127),
                std::io::ErrorKind::PermissionDenied => (format!("permission denied: {}\n", name), 128),
                _ => (format!("uncaught error: {}\n", error), 1),
            };

            let _ = stdio.stderr.write_str(&message);
            return Ok(exit_code);
        },
    };

    drop(stdio);

    let _active_child
        = ActiveChild::register(child.id());

    let status = child.wait()
        .map_err(ShellError::from_io)?;

    Ok(exit_code_from_status(status))
}

#[cfg(unix)]
pub(crate) fn parent_pid() -> u32 {
    // SAFETY: getppid has no preconditions and cannot fail
    unsafe { libc::getppid() as u32 }
}

#[cfg(windows)]
pub(crate) fn parent_pid() -> u32 {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};

    let pid
        = std::process::id();

    // SAFETY: The snapshot handle is checked before use and closed
    // afterwards, and the entry is sized as the API requires
    unsafe {
        let snapshot
            = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);

        if snapshot == INVALID_HANDLE_VALUE {
            return 0;
        }

        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

        let mut parent_pid = 0;

        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                if entry.th32ProcessID == pid {
                    parent_pid = entry.th32ParentProcessID;
                    break;
                }

                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }

        CloseHandle(snapshot);
        parent_pid
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn parent_pid() -> u32 {
    0
}
