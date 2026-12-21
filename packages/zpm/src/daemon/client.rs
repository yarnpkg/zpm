use std::{collections::HashMap, process::Stdio, sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Arc}, time::Duration};

use futures::{SinkExt, stream::StreamExt};
use tokio::{io::AsyncReadExt, sync::{mpsc, oneshot, Mutex}, task::AbortHandle};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};
use zpm_switch::YARNSW_PATH_ENV;
use zpm_utils::{Path, ToFileString};

use super::{
    coordinator::{start_daemon_inline_with_handle, DaemonShutdownHandle},
    coordinator_commands::CoordinatorCommand,
    ipc::{
        AttachedPersistentTask, BufferedOutputLine, DaemonMessage, DaemonNotification, DaemonRequest,
        DaemonMeta, DaemonRequestEnvelope, DaemonResponse, DeclaredTaskInfo, PersistentTaskInfo,
        SubscriptionScope, TaskEvent, TaskSubscription, TaskfileError, DAEMON_SERVER_ENV_NAME, daemon_url,
    },
    scheduler::ContextualTaskId,
};
use crate::{
    error::Error,
    project::Project,
};

type PendingRequests = Arc<Mutex<HashMap<u64, oneshot::Sender<DaemonResponse>>>>;


/// Scheduling options attached to a push request
#[derive(Debug, Clone, Default)]
pub struct PushTasksOptions {
    /// Skip cross-workspace dependencies outside of the pushed workspaces
    pub only: bool,
    /// Task running the command that pushes the tasks (nested `yarn tasks run`)
    pub caller_task_id: Option<String>,
}

/// Result of pushing tasks to the daemon
pub struct PushTasksResult {
    /// The directly requested task IDs
    pub task_ids: Vec<ContextualTaskId>,
    /// Total number of dependency tasks (excluding target tasks)
    pub dependency_count: usize,
    /// Persistent tasks that we attached to (already running)
    pub attached_persistent: Vec<AttachedPersistentTask>,
}

/// Handle to a standalone daemon running in-process that can be aborted when no longer needed.
///
/// When aborted (or dropped), triggers a graceful shutdown of the coordinator
/// so that all child processes are killed before the Tokio task is cancelled.
/// Without this, independently-spawned executor tasks and their OS child
/// processes would be orphaned.
pub struct StandaloneDaemonHandle {
    abort_handle: AbortHandle,
    shutdown_handle: Option<DaemonShutdownHandle>,
}

impl StandaloneDaemonHandle {
    /// Trigger graceful shutdown asynchronously, then abort the daemon task.
    pub async fn shutdown(&mut self) {
        if let Some(handle) = self.shutdown_handle.take() {
            let (response_tx, response_rx)
                = oneshot::channel();

            if handle.command_tx.send(CoordinatorCommand::Shutdown { response_tx }).is_ok() {
                // Wait for the coordinator to process Shutdown (which kills
                // all child processes) before we signal the accept loop.
                let _ = response_rx.await;
            }

            handle.shutdown_notify.notify_one();
        }

        self.abort_handle.abort();
    }

    /// Fire-and-forget abort: sends Shutdown to the coordinator and aborts
    /// the daemon task. Used by Drop when an async context is unavailable.
    /// The coordinator kills child processes when it processes the Shutdown
    /// command, even though we cannot await the response here.
    fn abort_sync(&mut self) {
        if let Some(handle) = self.shutdown_handle.take() {
            let (response_tx, _response_rx)
                = oneshot::channel();

            let _ = handle.command_tx.send(CoordinatorCommand::Shutdown { response_tx });
            handle.shutdown_notify.notify_one();
        }

        self.abort_handle.abort();
    }
}

impl Drop for StandaloneDaemonHandle {
    fn drop(&mut self) {
        self.abort_sync();
    }
}

pub struct DaemonClient {
    /// Channel to send outgoing messages to the writer task
    outgoing_tx: mpsc::UnboundedSender<Message>,
    /// Channel to receive notifications from the reader task
    notification_rx: mpsc::UnboundedReceiver<DaemonNotification>,
    /// Map of pending request IDs to their response channels
    pending_requests: PendingRequests,
    /// Counter for generating unique request IDs
    next_request_id: Arc<AtomicU64>,
    /// Flag to indicate that close() was called (suppresses error messages)
    closing: Arc<AtomicBool>,
    /// Handle to abort the writer task on drop
    writer_handle: AbortHandle,
    /// Handle to abort the reader task on drop
    reader_handle: AbortHandle,
}

impl DaemonClient {
    pub async fn connect(project_root: &Path) -> Result<Self, Error> {
        let url
            = match std::env::var(DAEMON_SERVER_ENV_NAME) {
                Ok(url) => url,
                Err(_) => start_daemon(project_root).await?,
            };

        Self::connect_to_url(&url).await
    }

    /// Start a new standalone daemon in-process that will be aborted when the handle is dropped
    pub async fn connect_standalone(project: Arc<Project>) -> Result<(Self, StandaloneDaemonHandle), Error> {
        let (port_tx, port_rx)
            = oneshot::channel::<u16>();

        let (handle_tx, handle_rx)
            = oneshot::channel::<DaemonShutdownHandle>();

        let project_clone
            = project.clone();

        let join_handle
            = tokio::spawn(async move {
                if let Err(e) = start_daemon_inline_with_handle(project_clone, port_tx, handle_tx).await {
                    eprintln!("Standalone daemon error: {}", e);
                }
            });

        let abort_handle
            = join_handle.abort_handle();

        let shutdown_handle
            = handle_rx
                .await
                .ok();

        let port
            = port_rx
                .await
                .map_err(|_| Error::IpcError("Daemon failed to start".to_string()))?;

        let url
            = daemon_url(port);

        // Poll until daemon is ready
        let max_attempts = 100;

        let poll_interval
            = Duration::from_millis(50);

        for _ in 0..max_attempts {
            match tokio_tungstenite::connect_async(&url).await {
                Ok((ws_stream, _)) => {
                    let client
                        = Self::connect_with_stream(ws_stream);

                    return Ok((client, StandaloneDaemonHandle { abort_handle, shutdown_handle }));
                }
                Err(_) => tokio::time::sleep(poll_interval).await,
            }
        }

        Err(Error::IpcError("Timeout waiting for daemon to be ready".to_string()))
    }

    pub async fn connect_to_url(url: &str) -> Result<Self, Error> {
        let (ws_stream, _)
            = tokio_tungstenite::connect_async(url)
                .await
                .map_err(|e| Error::IpcConnectionFailed(e.to_string()))?;

        Ok(Self::connect_with_stream(ws_stream))
    }

    pub fn connect_with_stream(ws_stream: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>) -> Self {
        let (write, read)
            = ws_stream.split();

        let (outgoing_tx, outgoing_rx)
            = mpsc::unbounded_channel::<Message>();

        let (notification_tx, notification_rx)
            = mpsc::unbounded_channel::<DaemonNotification>();

        let pending_requests: PendingRequests
            = Arc::new(Mutex::new(HashMap::new()));

        let next_request_id
            = Arc::new(AtomicU64::new(1));

        let closing
            = Arc::new(AtomicBool::new(false));

        let write
            = Arc::new(Mutex::new(write));

        let write_clone
            = write.clone();

        let writer_handle = tokio::spawn(async move {
            let mut outgoing_rx
                = outgoing_rx;

            while let Some(msg) = outgoing_rx.recv().await {
                let mut writer
                    = write_clone.lock().await;

                if writer.send(msg).await.is_err() {
                    break;
                }
            }
        }).abort_handle();

        let pending_for_reader
            = pending_requests.clone();

        let write_for_reader
            = write;

        let closing_for_reader
            = closing.clone();

        let reader_handle = tokio::spawn(async move {
            let mut read
                = read;

            while let Some(msg_result) = read.next().await {
                match msg_result {
                    Ok(Message::Text(text)) => {
                        match serde_json::from_str::<DaemonMessage>(&text) {
                            Ok(DaemonMessage::Response { request_id, response }) => {
                                let mut pending
                                    = pending_for_reader.lock().await;

                                if let Some(sender) = pending.remove(&request_id) {
                                    let _ = sender.send(response);
                                }
                            }
                            Ok(DaemonMessage::Notification { notification }) => {
                                let _ = notification_tx.send(notification);
                            }
                            Err(e) => {
                                eprintln!("Failed to parse daemon message: {} - raw: {}", e, text);
                            }
                        }
                    }
                    Ok(Message::Ping(data)) => {
                        let mut writer
                            = write_for_reader.lock().await;

                        let _ = writer.send(Message::Pong(data)).await;
                    }
                    Ok(Message::Close(_)) => break,
                    Ok(_) => {}
                    Err(e) => {
                        if !closing_for_reader.load(Ordering::Relaxed) {
                            eprintln!("WebSocket read error: {}", e);
                        }
                        break;
                    }
                }
            }
        }).abort_handle();

        Self {
            outgoing_tx,
            notification_rx,
            pending_requests,
            next_request_id,
            closing,
            writer_handle,
            reader_handle,
        }
    }

    /// Send a request and extract the expected response variant.
    /// Handles the common `DaemonResponse::Error` and unexpected response cases.
    async fn request<T>(
        &mut self,
        request: DaemonRequest,
        extract: impl FnOnce(DaemonResponse) -> Option<T>,
    ) -> Result<T, Error> {
        let response = self.send_request(request).await?;
        match response {
            DaemonResponse::Error { message } => Err(Error::IpcError(message)),
            other => extract(other).ok_or_else(|| Error::IpcError("Unexpected response".to_string())),
        }
    }

    pub async fn send_request(&mut self, request: DaemonRequest) -> Result<DaemonResponse, Error> {
        let request_id
            = self.next_request_id.fetch_add(1, Ordering::Relaxed);

        let envelope
            = DaemonRequestEnvelope {
                request_id,
                request,
            };

        let json
            = serde_json::to_string(&envelope)
                .map_err(|e| Error::IpcError(e.to_string()))?;

        let (response_tx, response_rx)
            = oneshot::channel();

        {
            let mut pending
                = self.pending_requests.lock().await;

            pending.insert(request_id, response_tx);
        }

        self.outgoing_tx
            .send(Message::Text(json.into()))
            .map_err(|e| Error::IpcError(e.to_string()))?;

        const REQUEST_TIMEOUT_SECS: u64 = 30;

        let result = tokio::time::timeout(
            Duration::from_secs(REQUEST_TIMEOUT_SECS),
            response_rx,
        )
        .await;

        match result {
            Err(_) => {
                // Timeout: clean up the stale pending request to prevent unbounded growth
                self.pending_requests.lock().await.remove(&request_id);
                Err(Error::IpcError("Request timed out".to_string()))
            }
            Ok(Err(_)) => Err(Error::IpcError("Connection closed while waiting for response".to_string())),
            Ok(Ok(resp)) => Ok(resp),
        }
    }

    pub async fn recv_notification(&mut self) -> Result<DaemonNotification, Error> {
        self.notification_rx
            .recv()
            .await
            .ok_or_else(|| Error::IpcError("Connection closed".to_string()))
    }

    pub fn close(&self) {
        self.closing.store(true, Ordering::Relaxed);
        let _ = self.outgoing_tx.send(Message::Close(None));
    }

    pub async fn push_tasks(
        &mut self,
        tasks: Vec<TaskSubscription>,
        parent_task_id: Option<String>,
        workspace: Option<String>,
        context_id: Option<String>,
    ) -> Result<PushTasksResult, Error> {
        self.push_tasks_with_subscriptions(
            tasks,
            parent_task_id,
            workspace,
            SubscriptionScope::None,
            SubscriptionScope::None,
            context_id,
            PushTasksOptions::default(),
        )
        .await
    }

    pub async fn push_tasks_with_subscriptions(
        &mut self,
        tasks: Vec<TaskSubscription>,
        parent_task_id: Option<String>,
        workspace: Option<String>,
        output_subscription: SubscriptionScope,
        status_subscription: SubscriptionScope,
        context_id: Option<String>,
        options: PushTasksOptions,
    ) -> Result<PushTasksResult, Error> {
        let request
            = DaemonRequest::PushTasks {
                tasks,
                parent_task_id,
                workspace,
                output_subscription,
                status_subscription,
                context_id,
                only: options.only.then_some(true),
                caller_task_id: options.caller_task_id,
            };

        match self.send_request(request).await? {
            DaemonResponse::TasksEnqueued { task_ids, dependency_count, attached_persistent } => Ok(PushTasksResult {
                task_ids,
                dependency_count,
                attached_persistent,
            }),
            DaemonResponse::Error { message } => Err(Error::TaskPushFailed(message)),
            _ => Err(Error::IpcError("Unexpected response".to_string())),
        }
    }

    pub async fn get_task_output(
        &mut self,
        task_id: &ContextualTaskId,
    ) -> Result<Vec<BufferedOutputLine>, Error> {
        self.request(
            DaemonRequest::GetTaskOutput { task_id: task_id.clone() },
            |r| match r { DaemonResponse::TaskOutput { lines, .. } => Some(lines), _ => None },
        ).await
    }

    pub async fn stop_task(
        &mut self,
        task_name: &str,
        workspace: Option<String>,
    ) -> Result<(bool, Option<String>), Error> {
        self.request(
            DaemonRequest::StopTask { task_name: task_name.to_string(), workspace },
            |r| match r { DaemonResponse::TaskStopped { success, error } => Some((success, error)), _ => None },
        ).await
    }

    pub async fn list_persistent_tasks(&mut self) -> Result<Vec<PersistentTaskInfo>, Error> {
        self.request(
            DaemonRequest::ListPersistentTasks,
            |r| match r { DaemonResponse::PersistentTaskList { tasks } => Some(tasks), _ => None },
        ).await
    }

    /// Get daemon metadata including the CLI version used by the daemon.
    pub async fn get_meta(&mut self) -> Result<DaemonMeta, Error> {
        self.request(
            DaemonRequest::GetMeta,
            |r| match r {
                DaemonResponse::Meta { version, cwd } => Some(DaemonMeta { version, cwd }),
                _ => None,
            },
        )
        .await
    }

    pub async fn cancel_context(&mut self, context_id: &str) -> Result<usize, Error> {
        self.request(
            DaemonRequest::CancelContext { context_id: context_id.to_string() },
            |r| match r { DaemonResponse::ContextCancelled { cancelled_count } => Some(cancelled_count), _ => None },
        ).await
    }

    /// Get internal state statistics from the daemon (for debugging/testing)
    pub async fn get_stats(&mut self) -> Result<DaemonStatsResult, Error> {
        self.request(DaemonRequest::GetStats, |r| match r {
            DaemonResponse::Stats { tasks_count, prepared_count, subtasks_count, output_buffer_count, closed_tasks_count, watched_files_count } => {
                Some(DaemonStatsResult { tasks_count, prepared_count, subtasks_count, output_buffer_count, closed_tasks_count, watched_files_count })
            }
            _ => None,
        }).await
    }

    /// Get the recent task event history from the daemon
    pub async fn get_task_history(&mut self) -> Result<Vec<TaskEvent>, Error> {
        self.request(
            DaemonRequest::GetTaskHistory,
            |r| match r { DaemonResponse::TaskHistory { events } => Some(events), _ => None },
        ).await
    }

    /// List the tasks declared in the taskfiles of the project, along with
    /// the errors of the taskfiles that couldn't be parsed
    pub async fn list_declared_tasks(&mut self) -> Result<(Vec<DeclaredTaskInfo>, Vec<TaskfileError>), Error> {
        self.request(
            DaemonRequest::ListDeclaredTasks,
            |r| match r { DaemonResponse::DeclaredTaskList { tasks, errors } => Some((tasks, errors)), _ => None },
        ).await
    }

    /// Receive the status notifications of every task the daemon runs
    /// (whoever pushed them), and their output lines when `output` is set
    pub async fn watch_tasks(&mut self, output: bool) -> Result<(), Error> {
        self.request(
            DaemonRequest::WatchTasks { output },
            |r| match r { DaemonResponse::TasksWatched => Some(()), _ => None },
        ).await
    }

    /// Request a graceful shutdown of the daemon
    pub async fn shutdown(&mut self) -> Result<(), Error> {
        self.request(
            DaemonRequest::Shutdown,
            |r| match r { DaemonResponse::ShuttingDown => Some(()), _ => None },
        ).await
    }
}

impl Drop for DaemonClient {
    fn drop(&mut self) {
        self.writer_handle.abort();
        self.reader_handle.abort();
    }
}

/// Result of getting daemon statistics
pub struct DaemonStatsResult {
    pub tasks_count: usize,
    pub prepared_count: usize,
    pub subtasks_count: usize,
    pub output_buffer_count: usize,
    pub closed_tasks_count: usize,
    pub watched_files_count: usize,
}

async fn start_daemon(project_root: &Path) -> Result<String, Error> {
    let switch_path
        = std::env::var(YARNSW_PATH_ENV)
            .or_else(|_| {
                let current_exe
                    = Path::current_exe().map_err(|_| ())?;
                let current_dir
                    = current_exe.dirname().ok_or(())?;
                let sibling_switch
                    = current_dir.with_join_str(format!("yarn{}", std::env::consts::EXE_SUFFIX));

                if sibling_switch.fs_exists() {
                    Ok(sibling_switch.to_file_string())
                } else {
                    Err(())
                }
            })
            .map_err(|_| Error::MissingYarnSwitchContext)?;

    let mut cmd
        = tokio::process::Command::new(&switch_path);

    cmd.args(["switch", "daemon", "--open"])
        .current_dir(project_root.to_path_buf())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true);

    // The daemon outlives the command starting it; when a build script
    // runs this command, the install lock it would inherit from it would
    // be released long before its tasks are done
    cmd.env_remove(crate::install_lock::INSTALL_LOCK_ENV_NAME);

    if std::env::var("YARNSW_DEFAULT").is_err() {
        if let Ok(current_exe) = Path::current_exe() {
            cmd.env("YARNSW_DEFAULT", format!("local:{}", current_exe.to_file_string()));
        }
    }

    let mut child
        = cmd.spawn()
            .map_err(|e| Error::IpcError(format!("Failed to start daemon: {}", e)))?;

    let output
        = match tokio::time::timeout(Duration::from_secs(10), wait_for_launcher(&mut child)).await {
            Ok(output) => {
                output.map_err(|e| Error::IpcError(format!("Failed to start daemon: {}", e)))?
            },

            Err(_) => {
                // Kill the launcher and wait until it's gone; merely dropping
                // the handle would send the signal without waiting for it
                let _ = child.kill().await;

                return Err(Error::IpcError("Timeout waiting for daemon to start".to_string()));
            },
        };

    let stdout
        = String::from_utf8_lossy(&output.stdout);

    if !output.status.success() {
        let stderr
            = String::from_utf8_lossy(&output.stderr);

        let message
            = [stdout.trim(), stderr.trim()]
                .into_iter()
                .filter(|message| !message.is_empty())
                .collect::<Vec<_>>()
                .join("\n");

        let message
            = if message.is_empty() {
                output.status.to_string()
            } else {
                message.strip_prefix("Error: ").unwrap_or(&message).to_string()
            };

        return Err(Error::IpcError(format!("Failed to start daemon: {}", message)));
    }

    let url
        = stdout
            .lines()
            .next()
            .ok_or_else(|| Error::IpcError("Daemon closed without printing URL".to_string()))?;

    Ok(url.trim().to_string())
}

/// Same as `Child::wait_with_output`, but borrows the child so that it can
/// still be killed if the caller gives up waiting.
async fn wait_for_launcher(child: &mut tokio::process::Child) -> std::io::Result<std::process::Output> {
    let mut stdout_pipe
        = child.stdout.take();
    let mut stderr_pipe
        = child.stderr.take();

    let mut stdout
        = Vec::new();
    let mut stderr
        = Vec::new();

    let read_stdout = async {
        if let Some(pipe) = &mut stdout_pipe {
            pipe.read_to_end(&mut stdout).await?;
        }
        Ok::<_, std::io::Error>(())
    };

    let read_stderr = async {
        if let Some(pipe) = &mut stderr_pipe {
            pipe.read_to_end(&mut stderr).await?;
        }
        Ok::<_, std::io::Error>(())
    };

    let (status, _, _)
        = tokio::try_join!(child.wait(), read_stdout, read_stderr)?;

    Ok(std::process::Output {status, stdout, stderr})
}
