import type {DaemonNotification, TaskEventState}                                                         from '../generated/daemon-protocol';
import type {DaemonConnection}                                                                           from '../lib/daemon';

import type {AppDispatch, RootState}                                                                     from './index';
import {setConnectionError, setConnectionStatus}                                                         from './slices/connectionSlice';
import {clearHistory, fetchHistoryFailed, fetchHistoryStarted, fetchHistorySucceeded, taskEventReceived} from './slices/historySlice';
import {clearMeta, fetchMetaFailed, fetchMetaStarted, fetchMetaSucceeded}                                from './slices/metaSlice';
import {clearReadme, fetchReadmeStarted, fetchReadmeSucceeded, fetchReadmeFailed}                        from './slices/readmeSlice';
import {clearStats, fetchStatsFailed, fetchStatsStarted, fetchStatsSucceeded}                            from './slices/statsSlice';
import {clearTasks, fetchTasksFailed, fetchTasksStarted, fetchTasksSucceeded}                            from './slices/tasksSlice';

const STATS_POLL_INTERVAL_MS = 5_000;
const HISTORY_REFRESH_DELAY_MS = 150;

let refreshHistoryHook: (() => void) | null = null;

/**
 * Reloads the history soon. The daemon doesn't notify when tasks get
 * scheduled, only when they start; the history tells which ones are queued.
 *
 * Replacing the events with the history is safe: what the daemon notified
 * before answering is in it, and what it notifies afterwards comes after the
 * answer on the socket.
 */
export function requestHistoryRefresh() {
  refreshHistoryHook?.();
}

/**
 * Bridges a DaemonConnection into the Redux store. Call once when the
 * connection is created. Returns a cleanup function.
 */
export function bindDaemonToStore(daemon: DaemonConnection, {dispatch, getState}: {dispatch: AppDispatch, getState: () => RootState}): () => void {
  let statsIntervalId: number | null = null;
  let historyRefreshTimer: number | null = null;

  const refreshHistory = () => {
    if (historyRefreshTimer !== null)
      return;

    historyRefreshTimer = window.setTimeout(async () => {
      historyRefreshTimer = null;
      try {
        dispatch(fetchHistorySucceeded({events: await daemon.getTaskHistory()}));
      } catch {
        // The live notifications keep the history mostly right meanwhile.
      }
    }, HISTORY_REFRESH_DELAY_MS);
  };

  refreshHistoryHook = refreshHistory;

  const stopStatsPolling = () => {
    if (statsIntervalId !== null) {
      window.clearInterval(statsIntervalId);
      statsIntervalId = null;
    }
  };

  const startStatsPolling = () => {
    stopStatsPolling();
    statsIntervalId = window.setInterval(async () => {
      try {
        dispatch(fetchStatsSucceeded(await daemon.getStats()));
      } catch {
        // Disconnections are handled by the connection state listener.
      }
    }, STATS_POLL_INTERVAL_MS);
  };

  const loadReadme = async () => {
    dispatch(fetchReadmeStarted());

    try {
      await daemon.watchFile(`README.md`);
    } catch {
      // The README can still be read without being watched.
    }

    try {
      const result = await daemon.readFile(`README.md`);
      dispatch(fetchReadmeSucceeded({content: result?.content ?? null}));
    } catch {
      dispatch(fetchReadmeFailed());
    }
  };

  const initialDataLoad = async () => {
    dispatch(fetchMetaStarted());
    dispatch(fetchTasksStarted());
    dispatch(fetchHistoryStarted());
    dispatch(fetchStatsStarted());

    // Watch before reading the history, so that nothing that happens in
    // between gets lost.
    try {
      await daemon.watchTasks({output: true});
    } catch {
      // Older daemons don't know about this request; the panel then only
      // sees what the history said when it loaded.
    }

    const [meta, tasks, history, stats] = await Promise.allSettled([
      daemon.getMeta(),
      daemon.listDeclaredTasks(),
      daemon.getTaskHistory(),
      daemon.getStats(),
    ]);

    dispatch(meta.status === `fulfilled` ? fetchMetaSucceeded(meta.value) : fetchMetaFailed());
    dispatch(tasks.status === `fulfilled` ? fetchTasksSucceeded(tasks.value) : fetchTasksFailed());
    dispatch(history.status === `fulfilled` ? fetchHistorySucceeded({events: history.value}) : fetchHistoryFailed());
    dispatch(stats.status === `fulfilled` ? fetchStatsSucceeded(stats.value) : fetchStatsFailed());

    startStatsPolling();
    void loadReadme();
  };

  const pushEvent = (contextualTaskId: string, state: TaskEventState) => {
    dispatch(taskEventReceived({date: Date.now(), contextualTaskId, state}));
  };

  dispatch(setConnectionStatus(daemon.getState()));
  if (daemon.getConnectionError())
    dispatch(setConnectionError(daemon.getConnectionError()));

  const unsubState = daemon.onStateChange(state => {
    dispatch(setConnectionStatus(state));

    if (state === `connected`) {
      dispatch(setConnectionError(null));
      void initialDataLoad();
    }

    if (state === `disconnected` || state === `rejected`) {
      stopStatsPolling();
      dispatch(clearMeta());
      dispatch(clearTasks());
      dispatch(clearStats());
      dispatch(clearHistory());
      dispatch(clearReadme());

      if (state === `rejected`) {
        dispatch(setConnectionError(daemon.getConnectionError()));
      }
    }
  });

  const unsubNotifications = daemon.onNotification((notification: DaemonNotification) => {
    switch (notification.type) {
      case `taskStarted`: {
        // A task of a context we didn't see yet (a `yarn tasks run` that
        // just started): the other tasks it queued are only in the history.
        const contextId = notification.taskId.slice(notification.taskId.lastIndexOf(`@`) + 1);
        if (!getState().history.events.some(event => event.contextualTaskId.endsWith(`@${contextId}`)))
          refreshHistory();

        // Notifications don't carry the pid; the runs tell persistent tasks
        // apart from the declared tasks.
        pushEvent(notification.taskId, {type: `started`, pid: 0});
      } break;

      case `taskWarmUpComplete`:
        pushEvent(notification.taskId, {type: `live`, pid: 0});
        break;

      case `taskCompleted`:
        pushEvent(notification.taskId, notification.exitCode === 0
          ? {type: `completed`}
          : {type: `failed`, exit_code: notification.exitCode, signal: notification.signal ?? null});
        break;

      case `taskCancelled`:
        pushEvent(notification.taskId, {type: `cancelled`});
        break;

      case `declaredTasksChanged`:
        dispatch(fetchTasksSucceeded({tasks: notification.tasks, errors: notification.errors}));
        break;

      case `fileChanged`:
        if (notification.path === `README.md`)
          void loadReadme();
        break;

      // Output lines go straight to the terminals that show them.
      case `taskOutputLine`:
        break;
    }
  });

  if (daemon.getState() === `connected`)
    void initialDataLoad();

  return () => {
    stopStatsPolling();
    unsubState();
    unsubNotifications();

    if (historyRefreshTimer !== null)
      window.clearTimeout(historyRefreshTimer);

    if (refreshHistoryHook === refreshHistory) {
      refreshHistoryHook = null;
    }
  };
}
