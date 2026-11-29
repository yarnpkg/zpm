use tokio::{io::{AsyncBufReadExt, BufReader}, process::{ChildStderr, ChildStdout}};

use super::super::{
    coordinator_commands::{CommandSender, CoordinatorCommand},
    coordinator_state::ContextualTaskId,
    events::Stream,
};

/// How long we keep reading the output of a task after it got killed.
///
/// Every process the task spawned is gone by then (or about to be: Windows
/// terminates them asynchronously), so the output can only remain open if
/// they shared it with a process we have no control over.
#[cfg(windows)]
pub const KILLED_OUTPUT_GRACE_PERIOD: std::time::Duration
    = std::time::Duration::from_secs(2);

/// Runs `stream` (a future reading from the given handles) to completion,
/// unless `killed` resolves and the stream doesn't end within the grace
/// period that follows.
///
/// Tokio reads the output of Windows processes from blocking threads, which
/// would remain stuck (and keep the runtime from shutting down) until the
/// pipes get closed; we cancel the reads to free them.
#[cfg(windows)]
pub async fn stream_until_killed(
    stream: impl std::future::Future<Output = ()>,
    handles: StreamHandles,
    killed: impl std::future::Future<Output = ()>,
    grace_period: std::time::Duration,
) {
    tokio::pin!(stream);

    tokio::select! {
        _ = &mut stream => return,
        _ = killed => {},
    }

    if tokio::time::timeout(grace_period, &mut stream).await.is_ok() {
        return;
    }

    // The handles are owned by the stream, which is still alive. We don't
    // poll it again, so no new read gets issued afterwards.
    for handle in handles.0 {
        zpm_utils::windows_cancel_pending_io(handle as _);
    }
}

/// The handles a stream reads from. Stored as integers, since raw handles
/// aren't `Send` whereas the futures holding them have to be.
#[cfg(windows)]
pub struct StreamHandles(Vec<usize>);

#[cfg(windows)]
impl StreamHandles {
    pub fn new(handles: &[&dyn std::os::windows::io::AsRawHandle]) -> Self {
        Self(handles.iter().map(|handle| handle.as_raw_handle() as usize).collect())
    }
}

pub async fn stream_output(
    stdout: ChildStdout,
    stderr: ChildStderr,
    task_id: ContextualTaskId,
    command_tx: CommandSender,
) {
    let mut stdout_reader = BufReader::new(stdout).lines();
    let mut stderr_reader = BufReader::new(stderr).lines();
    let mut stdout_done = false;
    let mut stderr_done = false;

    loop {
        tokio::select! {
            line = stdout_reader.next_line(), if !stdout_done => {
                match line {
                    Ok(Some(line)) => {
                        if command_tx.send(CoordinatorCommand::TaskOutput {
                            task_id: task_id.clone(),
                            line,
                            stream: Stream::Stdout,
                        }).is_err() {
                            return;
                        }
                    }
                    Ok(None) => { stdout_done = true; }
                    Err(e) => {
                        eprintln!("stdout read error for task {:?}: {}", task_id, e);
                        stdout_done = true;
                    }
                }
            }
            line = stderr_reader.next_line(), if !stderr_done => {
                match line {
                    Ok(Some(line)) => {
                        if command_tx.send(CoordinatorCommand::TaskOutput {
                            task_id: task_id.clone(),
                            line,
                            stream: Stream::Stderr,
                        }).is_err() {
                            return;
                        }
                    }
                    Ok(None) => { stderr_done = true; }
                    Err(e) => {
                        eprintln!("stderr read error for task {:?}: {}", task_id, e);
                        stderr_done = true;
                    }
                }
            }
        }

        if stdout_done && stderr_done {
            break;
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::{process::Stdio, time::{Duration, Instant}};

    use tokio::io::AsyncReadExt;

    use super::{stream_until_killed, StreamHandles};

    /// Spawns a shell that exits right away, but leaves behind a process
    /// keeping its output open for the given amount of seconds. It doesn't
    /// write anything to it, since that would wake up the pending reads.
    fn spawn_lingering_output(seconds: u32) -> (tokio::process::Child, tokio::process::ChildStdout) {
        let mut child = tokio::process::Command::new("cmd.exe")
            .raw_arg(format!("/d /c start /b cmd /d /c \"ping -n {} 127.0.0.1 >nul\"", seconds + 1))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        let stdout
            = child.stdout.take().unwrap();

        (child, stdout)
    }

    async fn read_to_end(mut stdout: tokio::process::ChildStdout) {
        let mut output = Vec::new();
        let _ = stdout.read_to_end(&mut output).await;
    }

    fn run<F: std::future::Future<Output = ()>>(future: F) -> Duration {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();

        let start
            = Instant::now();

        runtime.block_on(future);

        // Waits for the blocking threads, so for the reads still pending
        drop(runtime);

        start.elapsed()
    }

    #[test]
    fn waits_for_the_output_of_running_tasks() {
        let elapsed = run(async {
            let (mut child, stdout) = spawn_lingering_output(2);
            let handles = StreamHandles::new(&[&stdout]);

            stream_until_killed(read_to_end(stdout), handles, std::future::pending(), Duration::ZERO).await;
            child.wait().await.unwrap();
        });

        assert!(elapsed > Duration::from_secs(1));
    }

    #[test]
    fn stops_reading_the_output_of_killed_tasks() {
        let elapsed = run(async {
            let (mut child, stdout) = spawn_lingering_output(30);
            let handles = StreamHandles::new(&[&stdout]);

            stream_until_killed(read_to_end(stdout), handles, std::future::ready(()), Duration::from_millis(500)).await;
            child.wait().await.unwrap();
        });

        assert!(elapsed < Duration::from_secs(10));
    }
}
