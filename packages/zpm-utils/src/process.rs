use std::process::Command;
use shlex::{try_quote, QuoteError};

/// RAII guard to ignore SIGINT and SIGTERM while waiting for a child process.
///
/// When a terminal user presses Ctrl-C, SIGINT is sent to the entire
/// foreground process group. Similarly, SIGTERM may be sent by init
/// systems (e.g. Docker/tini) to request graceful shutdown. If a parent
/// process is waiting for a child, both receive the signal. By ignoring
/// these signals in the parent, we ensure the child can handle them and
/// exit gracefully, and the parent can properly propagate the child's
/// exit code.
///
/// On drop, restores the previous signal handlers.
#[cfg(unix)]
pub struct IgnoreSignals {
    prev_sigint: libc::sighandler_t,
    prev_sigterm: libc::sighandler_t,
}

#[cfg(unix)]
impl IgnoreSignals {
    /// Creates a new guard that ignores SIGINT and SIGTERM until dropped.
    pub fn new() -> Self {
        // SAFETY: We're setting SIG_IGN which is always safe
        let prev_sigint = unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
        let prev_sigterm = unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
        // If signal() returns SIG_ERR, use SIG_DFL as safe fallback so Drop
        // restores a known-valid handler rather than attempting to set SIG_ERR.
        let prev_sigint = if prev_sigint == libc::SIG_ERR { libc::SIG_DFL } else { prev_sigint };
        let prev_sigterm = if prev_sigterm == libc::SIG_ERR { libc::SIG_DFL } else { prev_sigterm };
        Self { prev_sigint, prev_sigterm }
    }
}

#[cfg(unix)]
impl Default for IgnoreSignals {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(unix)]
impl Drop for IgnoreSignals {
    fn drop(&mut self) {
        // SAFETY: We're restoring the previous handlers
        unsafe {
            libc::signal(libc::SIGINT, self.prev_sigint);
            libc::signal(libc::SIGTERM, self.prev_sigterm);
        }
    }
}

/// Windows equivalent of the Unix guard: Ctrl-C and Ctrl-Break are sent to
/// every process attached to the console, so we register a handler that
/// swallows them while the child is running. Unlike ignoring the events
/// through `SetConsoleCtrlHandler(None, TRUE)`, a handler isn't inherited
/// by the processes we spawn afterwards.
#[cfg(windows)]
pub struct IgnoreSignals {
    _private: (),
}

#[cfg(windows)]
unsafe extern "system" fn ignore_console_ctrl_event(ctrl_type: u32) -> windows_sys::core::BOOL {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};

    (ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT) as windows_sys::core::BOOL
}

#[cfg(windows)]
impl IgnoreSignals {
    pub fn new() -> Self {
        // SAFETY: The handler is a plain function that doesn't touch any state
        unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(ignore_console_ctrl_event), 1); }
        Self { _private: () }
    }
}

#[cfg(windows)]
impl Default for IgnoreSignals {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
impl Drop for IgnoreSignals {
    fn drop(&mut self) {
        // SAFETY: Unregisters the handler we registered in `new`
        unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(ignore_console_ctrl_event), 0); }
    }
}

/// Signal numbers, as reported by `InterceptSignals`. Windows has no
/// signals; Ctrl-C and Ctrl-Break are reported as `SIGINT`.
pub const SIGINT: i32 = 2;
pub const SIGTERM: i32 = 15;

static INTERCEPTED_SIGINT_COUNT: std::sync::atomic::AtomicUsize
    = std::sync::atomic::AtomicUsize::new(0);
static INTERCEPTED_SIGTERM_COUNT: std::sync::atomic::AtomicUsize
    = std::sync::atomic::AtomicUsize::new(0);

#[cfg(unix)]
struct InterceptState {
    guards: usize,
    previous: Option<[libc::sigaction; 2]>,
}

#[cfg(windows)]
struct InterceptState {
    guards: usize,
}

static INTERCEPT_STATE: std::sync::Mutex<InterceptState> = std::sync::Mutex::new(InterceptState {
    guards: 0,
    #[cfg(unix)]
    previous: None,
});

#[cfg(unix)]
extern "C" fn record_signal(signal: libc::c_int) {
    use std::sync::atomic::Ordering;

    match signal {
        libc::SIGINT => INTERCEPTED_SIGINT_COUNT.fetch_add(1, Ordering::SeqCst),
        libc::SIGTERM => INTERCEPTED_SIGTERM_COUNT.fetch_add(1, Ordering::SeqCst),
        _ => 0,
    };
}

#[cfg(windows)]
unsafe extern "system" fn record_console_ctrl_event(ctrl_type: u32) -> windows_sys::core::BOOL {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};

    if ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT {
        INTERCEPTED_SIGINT_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        1
    } else {
        0
    }
}

/// RAII guard that keeps SIGINT and SIGTERM (Ctrl-C and Ctrl-Break on
/// Windows) from terminating the process, and records them instead.
///
/// It serves the same purpose as `IgnoreSignals`, for when we spawn
/// processes while the guard is active: a signal we ignore stays ignored by
/// the processes we spawn, while a signal we handle gets its default
/// behavior back in them.
///
/// Guards can be nested; the previous handlers are restored once the last
/// one is dropped.
pub struct InterceptSignals {
    sigint_count: usize,
    sigterm_count: usize,
}

impl InterceptSignals {
    pub fn new() -> Self {
        let mut state = INTERCEPT_STATE.lock()
            .unwrap_or_else(|error| error.into_inner());

        if state.guards == 0 {
            #[cfg(unix)]
            {
                // SAFETY: The handler only touches atomics, which is
                // async-signal-safe; the structs are fully initialized
                // before being passed to the system
                unsafe {
                    let mut action: libc::sigaction = std::mem::zeroed();
                    action.sa_sigaction = record_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
                    action.sa_flags = libc::SA_RESTART;
                    libc::sigemptyset(&mut action.sa_mask);

                    let mut previous: [libc::sigaction; 2] = std::mem::zeroed();
                    libc::sigaction(libc::SIGINT, &action, &mut previous[0]);
                    libc::sigaction(libc::SIGTERM, &action, &mut previous[1]);

                    state.previous = Some(previous);
                }
            }

            // SAFETY: The handler only touches atomics
            #[cfg(windows)]
            unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(record_console_ctrl_event), 1); }
        }

        state.guards += 1;

        Self {
            sigint_count: INTERCEPTED_SIGINT_COUNT.load(std::sync::atomic::Ordering::SeqCst),
            sigterm_count: INTERCEPTED_SIGTERM_COUNT.load(std::sync::atomic::Ordering::SeqCst),
        }
    }

    /// The signal received since the guard was created, if any (SIGINT
    /// first, if we got both).
    pub fn received(&self) -> Option<i32> {
        if INTERCEPTED_SIGINT_COUNT.load(std::sync::atomic::Ordering::SeqCst) > self.sigint_count {
            return Some(SIGINT);
        }

        if INTERCEPTED_SIGTERM_COUNT.load(std::sync::atomic::Ordering::SeqCst) > self.sigterm_count {
            return Some(SIGTERM);
        }

        None
    }
}

impl Default for InterceptSignals {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for InterceptSignals {
    fn drop(&mut self) {
        let mut state = INTERCEPT_STATE.lock()
            .unwrap_or_else(|error| error.into_inner());

        state.guards -= 1;

        if state.guards > 0 {
            return;
        }

        // SAFETY: We're restoring the handlers we replaced in `new`
        #[cfg(unix)]
        if let Some(previous) = state.previous.take() {
            unsafe {
                libc::sigaction(libc::SIGINT, &previous[0], std::ptr::null_mut());
                libc::sigaction(libc::SIGTERM, &previous[1], std::ptr::null_mut());
            }
        }

        // SAFETY: Unregisters the handler we registered in `new`
        #[cfg(windows)]
        unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(record_console_ctrl_event), 0); }
    }
}

/// Prevents the standard handles we received from our parent from being
/// inherited by the processes we spawn. Windows makes every inheritable
/// handle available to children, so a detached process (like the daemon)
/// would otherwise keep our parent's stdout pipe open, and tools waiting
/// for it to close (CI runners, `child_process.execFile`, ...) would hang.
/// Children configured to inherit our stdio still get it, since Rust
/// duplicates the standard handles for them.
#[cfg(windows)]
pub fn windows_disable_std_handles_inheritance() {
    use windows_sys::Win32::{Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE}, System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE}};

    for std_handle in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: We only change the inheritance flag of the handles the
        // process was started with; failures (e.g. no handle) are harmless
        unsafe {
            let handle
                = GetStdHandle(std_handle);

            if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

/// Whether the process with the given pid is still running.
#[cfg(windows)]
pub fn windows_is_process_alive(pid: u32) -> bool {
    use windows_sys::Win32::{Foundation::{CloseHandle, STILL_ACTIVE}, System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}};

    // SAFETY: The handle is checked before use and closed afterwards
    unsafe {
        let handle
            = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);

        if handle.is_null() {
            return false;
        }

        let mut exit_code = 0;
        let is_alive
            = GetExitCodeProcess(handle, &mut exit_code) != 0 && exit_code == STILL_ACTIVE as u32;

        CloseHandle(handle);
        is_alive
    }
}

/// What `windows_kill_process_tree` needs to know about a process tracked
/// by a `WindowsProcessJob`.
#[cfg(windows)]
struct WindowsProcessJobState {
    /// Handles are stored as integers since raw pointers aren't `Send`.
    /// Zero when the system refused to give us a job, in which case killing
    /// the process falls back on walking its tree.
    job: usize,

    killed: std::sync::atomic::AtomicBool,
    killed_notify: tokio::sync::Notify,
}

#[cfg(windows)]
impl WindowsProcessJobState {
    fn terminate(&self) -> bool {
        // SAFETY: The handle remains open for as long as the state exists.
        // The exit code matches the one `taskkill /F` gives to the processes.
        self.job != 0 && unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(self.job as _, 1) } != 0
    }

    fn mark_killed(&self) {
        self.killed.store(true, std::sync::atomic::Ordering::Release);
        self.killed_notify.notify_one();
    }
}

#[cfg(windows)]
impl Drop for WindowsProcessJobState {
    fn drop(&mut self) {
        if self.job != 0 {
            // SAFETY: The handle was created by `WindowsProcessJob::track`,
            // and nothing can use it once the last reference is gone
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.job as _); }
        }
    }
}

/// The processes tracked by `WindowsProcessJob`, by pid.
#[cfg(windows)]
static WINDOWS_PROCESS_JOBS: std::sync::Mutex<std::collections::BTreeMap<u32, std::sync::Arc<WindowsProcessJobState>>>
    = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Tracks a process and all its descendants through a job object, so that
/// `windows_kill_process_tree` can reliably terminate them all.
///
/// Windows process trees are a mere convention: each process records the
/// pid of its parent, which may be long gone. MSYS programs break the chain
/// every time they `exec` (the new image runs in a new process and the old
/// one exits), so walking the tree of a script run through Git Bash misses
/// the very commands the shell is running. Jobs keep track of every
/// descendant no matter what.
///
/// The job is our equivalent of a POSIX process group, with one difference:
/// it doesn't outlive us. Whatever still runs in it gets terminated when the
/// guard is dropped (or when our own process dies, however that happens),
/// unless `release` was called first.
#[cfg(windows)]
pub struct WindowsProcessJob {
    pid: u32,
    state: std::sync::Arc<WindowsProcessJobState>,
}

#[cfg(windows)]
impl WindowsProcessJob {
    /// The flags to create the process with before handing it to `track`.
    ///
    /// A process can only be put into a job once it exists, and the ones it
    /// spawned in the meantime would be left out of it. Starting it suspended
    /// guarantees it has no time to do so.
    pub const CREATION_FLAGS: u32
        = windows_sys::Win32::System::Threading::CREATE_SUSPENDED;

    /// Puts a process created with `CREATION_FLAGS` into a new job, then
    /// lets it run.
    ///
    /// The process is still tracked if the system refuses to give us a job
    /// (the pid-based tree walk is then used to kill it). It's terminated if
    /// it can't be resumed, since nothing else would ever wake it up.
    pub fn track(pid: u32, process: std::os::windows::io::RawHandle) -> std::io::Result<Self> {
        use windows_sys::Win32::System::{JobObjects::AssignProcessToJobObject, Threading::TerminateProcess};

        let mut state = WindowsProcessJobState {
            job: Self::create_job().unwrap_or(0),
            killed: std::sync::atomic::AtomicBool::new(false),
            killed_notify: tokio::sync::Notify::new(),
        };

        // SAFETY: The job handle is valid, and the caller vouches for the
        // process one
        if state.job != 0 && unsafe { AssignProcessToJobObject(state.job as _, process as _) } == 0 {
            // Closes the job, which would otherwise be mistaken for a working one
            state = WindowsProcessJobState {
                job: 0,
                killed: std::sync::atomic::AtomicBool::new(false),
                killed_notify: tokio::sync::Notify::new(),
            };
        }

        if let Err(error) = windows_resume_process(pid, process) {
            // SAFETY: Same as above
            unsafe { TerminateProcess(process as _, 1); }
            return Err(error);
        }

        let state
            = std::sync::Arc::new(state);

        WINDOWS_PROCESS_JOBS.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(pid, state.clone());

        Ok(Self { pid, state })
    }

    fn create_job() -> Option<usize> {
        use windows_sys::Win32::{Foundation::CloseHandle, System::JobObjects::CreateJobObjectW};

        // SAFETY: The job handle is checked before use, and closed right
        // away on failure
        unsafe {
            let job
                = CreateJobObjectW(std::ptr::null(), std::ptr::null());

            if job.is_null() {
                return None;
            }

            // We don't allow processes to break away from the job. This is
            // decided by the innermost job only, so it holds even when we
            // run in a job that allows it (like on some CI runners).
            if !Self::set_limit_flags(job as usize, windows_sys::Win32::System::JobObjects::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) {
                CloseHandle(job);
                return None;
            }

            Some(job as usize)
        }
    }

    fn set_limit_flags(job: usize, limit_flags: u32) -> bool {
        use windows_sys::Win32::System::JobObjects::{JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION};

        // SAFETY: The structure is plain data for which zeroes mean "no
        // limit", and the callers vouch for the job handle
        unsafe {
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION
                = std::mem::zeroed();

            limits.BasicLimitInformation.LimitFlags = limit_flags;

            SetInformationJobObject(
                job as _,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) != 0
        }
    }

    /// Resolves once `windows_kill_process_tree` has terminated the process
    /// and its descendants.
    pub async fn killed(&self) {
        // `notify_one` stores a permit when nobody is waiting yet, so a kill
        // happening right after the check isn't missed
        while !self.state.killed.load(std::sync::atomic::Ordering::Acquire) {
            self.state.killed_notify.notified().await;
        }
    }

    /// Stops tracking the process; the descendants it may have left behind
    /// keep running, like background processes outliving their process
    /// group leader do on POSIX. To call once the process exited on its own.
    pub fn release(self) {
        if self.state.job != 0 {
            Self::set_limit_flags(self.state.job, 0);
        }
    }
}

#[cfg(windows)]
impl Drop for WindowsProcessJob {
    fn drop(&mut self) {
        let mut jobs
            = WINDOWS_PROCESS_JOBS.lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

        // The pid may have been reused by a process tracked by another guard
        if jobs.get(&self.pid).is_some_and(|state| std::sync::Arc::ptr_eq(state, &self.state)) {
            jobs.remove(&self.pid);
        }
    }
}

/// Resumes a process created suspended.
///
/// The handle of its main thread would be all we need, but neither the
/// standard library nor Tokio give it to us.
#[cfg(windows)]
fn windows_resume_process(pid: u32, process: std::os::windows::io::RawHandle) -> std::io::Result<()> {
    if windows_resume_process_natively(process) {
        return Ok(());
    }

    windows_resume_process_threads(pid)
}

/// Resumes all the threads of a process at once, through `NtResumeProcess`.
///
/// Every version of Windows exports this function since XP (it's what task
/// managers use to suspend and resume processes), but it isn't part of the
/// documented API. We look it up at runtime rather than importing it, so
/// that we merely fall back on the slow path should it ever go away.
#[cfg(windows)]
fn windows_resume_process_natively(process: std::os::windows::io::RawHandle) -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    type NtResumeProcess
        = unsafe extern "system" fn(process: *mut std::ffi::c_void) -> i32;

    // SAFETY: The signature has been the same in every version of Windows;
    // the caller vouches for the process handle
    unsafe {
        let ntdll
            = GetModuleHandleW(windows_sys::w!("ntdll.dll"));

        if ntdll.is_null() {
            return false;
        }

        let Some(address) = GetProcAddress(ntdll, windows_sys::s!("NtResumeProcess")) else {
            return false;
        };

        let nt_resume_process
            = std::mem::transmute::<_, NtResumeProcess>(address);

        // Negative statuses are errors
        nt_resume_process(process as _) >= 0
    }
}

/// Resumes the threads of a process one by one. We have to look for them
/// amongst all those running on the system, which gets slow when there are
/// many (about 60ms for 15,000 threads).
#[cfg(windows)]
fn windows_resume_process_threads(pid: u32) -> std::io::Result<()> {
    use windows_sys::Win32::{Foundation::{CloseHandle, INVALID_HANDLE_VALUE}, System::{Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32}, Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME}}};

    // SAFETY: Handles are checked before use and closed afterwards; the
    // entry is plain data and has its size set as the API requires
    unsafe {
        let snapshot
            = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);

        if snapshot == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }

        let mut entry: THREADENTRY32
            = std::mem::zeroed();

        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;

        let mut is_resumed = false;
        let mut has_entry = Thread32First(snapshot, &mut entry) != 0;

        while has_entry {
            if entry.th32OwnerProcessID == pid {
                let thread
                    = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);

                if !thread.is_null() {
                    is_resumed |= ResumeThread(thread) != u32::MAX;
                    CloseHandle(thread);
                }
            }

            has_entry = Thread32Next(snapshot, &mut entry) != 0;
        }

        CloseHandle(snapshot);

        match is_resumed {
            true => Ok(()),
            false => Err(std::io::Error::other(format!("Failed to resume the process {pid}"))),
        }
    }
}

/// Makes the reads and writes pending on the given handle fail, whichever
/// thread issued them. Unlike on POSIX, closing our end of a pipe isn't an
/// option to unblock a thread reading from it.
#[cfg(windows)]
pub fn windows_cancel_pending_io(handle: std::os::windows::io::RawHandle) {
    // SAFETY: The caller vouches for the handle; a null overlapped pointer
    // targets every operation pending on it
    unsafe { windows_sys::Win32::System::IO::CancelIoEx(handle as _, std::ptr::null()); }
}

/// Terminates the process with the given pid along with all its
/// descendants. Windows has neither process groups nor termination
/// signals, so this is the closest equivalent to `killpg(SIGKILL)`.
///
/// Termination is asynchronous: the processes may take a little while to
/// actually go away (and to close the handles they hold).
#[cfg(windows)]
pub fn windows_kill_process_tree(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let state
        = WINDOWS_PROCESS_JOBS.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&pid)
            .cloned();

    if let Some(state) = &state {
        if state.terminate() {
            state.mark_killed();
            return true;
        }
    }

    // Used for the processes we didn't spawn ourselves (like the daemons,
    // from the perspective of Yarn Switch), and those we have no job for
    let status = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();

    let is_killed
        = status.map_or(false, |status| status.success());

    if let (true, Some(state)) = (is_killed, &state) {
        state.mark_killed();
    }

    is_killed
}

/// Builds an `ExitStatus` reporting the given exit code.
pub fn exit_status_from_code(code: i32) -> std::process::ExitStatus {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        std::process::ExitStatus::from_raw((code & 0xff) << 8)
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(code as u32)
    }
}

/// Returns the signal that terminated the process, if any (always `None`
/// on Windows, where processes don't get terminated by signals).
pub fn exit_status_signal(status: &std::process::ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    }

    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

pub fn to_shell_line(cmd: &Command) -> Result<String, QuoteError> {
    let mut parts: Vec<String> = Vec::new();

    // 1.  cd …
    if let Some(dir) = cmd.get_current_dir() {
        parts.push(format!("cd {} &&", try_quote(dir.to_str().unwrap())?));
    }

    // 2.  VAR1=val1 VAR2=val2 …
    let env_entries = cmd.get_envs()
        .filter_map(|(key, value)| value.map(|v| (key, v)))
        .map(|(key, value)| Ok((try_quote(key.to_str().unwrap())?.to_string(), try_quote(value.to_str().unwrap())?.to_string())))
        .collect::<Result<Vec<_>, _>>()?;

    let env_parts = env_entries.iter()
        .map(|(key, value)| format!("{}={}", key, value))
        .collect::<Vec<_>>();

    parts.extend(env_parts);

    // 3.  executable and args
    parts.push(try_quote(cmd.get_program().to_str().unwrap())?.to_string());

    for arg in cmd.get_args() {
        parts.push(try_quote(arg.to_str().unwrap())?.to_string());
    }

    // Glue it together
    Ok(format!("({})", parts.join(" ")))
}

#[cfg(all(test, windows))]
mod windows_process_job_tests {
    use std::{io::Read, os::windows::{io::AsRawHandle, process::CommandExt}, process::{Child, Command, Stdio}, time::{Duration, Instant}};

    use super::{windows_kill_process_tree, WindowsProcessJob};

    /// Spawns a shell whose grandchild keeps the output open for the given
    /// amount of seconds, even though the shell itself exits right away when
    /// `is_detached` is set.
    fn spawn_tree(seconds: u32, is_detached: bool) -> (Child, WindowsProcessJob) {
        let script = match is_detached {
            true => format!("start /b ping -n {} 127.0.0.1", seconds + 1),
            false => format!("ping -n {} 127.0.0.1", seconds + 1),
        };

        let child = Command::new("cmd.exe")
            .args(["/d", "/c", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(WindowsProcessJob::CREATION_FLAGS)
            .spawn()
            .unwrap();

        let job
            = WindowsProcessJob::track(child.id(), child.as_raw_handle()).unwrap();

        (child, job)
    }

    /// The output only closes once every process holding it is gone.
    fn wait_for_tree(mut child: Child) -> Duration {
        let start
            = Instant::now();

        let mut output = Vec::new();
        child.stdout.take().unwrap().read_to_end(&mut output).unwrap();
        child.wait().unwrap();

        start.elapsed()
    }

    #[test]
    fn resumes_tracked_processes() {
        let (child, job) = spawn_tree(1, false);
        let elapsed = wait_for_tree(child);

        job.release();

        assert!(elapsed < Duration::from_secs(10));
    }

    #[test]
    fn resumes_processes_thread_by_thread() {
        let child = Command::new("cmd.exe")
            .args(["/d", "/c", "exit 0"])
            .stdout(Stdio::piped())
            .creation_flags(WindowsProcessJob::CREATION_FLAGS)
            .spawn()
            .unwrap();

        super::windows_resume_process_threads(child.id()).unwrap();

        assert!(wait_for_tree(child) < Duration::from_secs(10));
    }

    #[test]
    fn kills_whole_trees() {
        let (child, _job) = spawn_tree(30, true);

        // Lets the shell start `ping` and exit
        std::thread::sleep(Duration::from_millis(500));

        assert!(windows_kill_process_tree(child.id()));
        assert!(wait_for_tree(child) < Duration::from_secs(10));
    }

    #[test]
    fn kills_whole_trees_when_dropped() {
        let (child, job) = spawn_tree(30, true);

        std::thread::sleep(Duration::from_millis(500));
        drop(job);

        assert!(wait_for_tree(child) < Duration::from_secs(10));
    }

    #[test]
    fn leaves_released_trees_alone() {
        let (child, job) = spawn_tree(3, true);

        std::thread::sleep(Duration::from_millis(500));
        job.release();

        // `ping` waits one second between each of its four requests
        assert!(wait_for_tree(child) > Duration::from_secs(1));
    }

    #[test]
    fn forgets_dropped_jobs() {
        let (child, job) = spawn_tree(1, false);
        let pid = child.id();

        wait_for_tree(child);
        job.release();

        assert!(!super::WINDOWS_PROCESS_JOBS.lock().unwrap().contains_key(&pid));
    }
}
