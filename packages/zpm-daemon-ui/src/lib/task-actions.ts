import {useNavigate}                         from '@tanstack/react-router';
import {useCallback}                         from 'react';

import type {DeclaredTaskInfo}               from '../generated/daemon-protocol';
import {requestHistoryRefresh}               from '../store/daemonMiddleware';
import {useAppDispatch, useAppSelector}      from '../store/hooks';
import {selectRunsByTask, taskEventReceived} from '../store/slices/historySlice';
import {showToast}                           from '../store/slices/uiSlice';

import {useDaemon}                           from './daemon-context';
import {isActiveStatus, taskKey, type Run}   from './runs';

export type TaskLike = Pick<DeclaredTaskInfo, `workspace` | `taskName`> & {isPersistent?: boolean};

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * Running, stopping, and restarting tasks, with the errors reported as
 * toasts. Persistent tasks are stopped by name; regular ones by cancelling
 * the contexts their active runs belong to (which, for a run started by
 * `yarn tasks run`, cancels the rest of what that command runs too).
 */
export function useTaskActions() {
  const daemon = useDaemon();
  const dispatch = useAppDispatch();
  const navigate = useNavigate();
  const runsByTask = useAppSelector(selectRunsByTask);

  const run = useCallback(async (task: TaskLike, {open = true}: {open?: boolean} = {}) => {
    if (!daemon)
      return;

    const key = taskKey(task.workspace, task.taskName);

    try {
      const result = await daemon.pushTasks(
        [{name: task.taskName, args: []}],
        task.workspace,
        crypto.randomUUID(),
      );

      // Show the targets as queued right away; the history then tells
      // about their dependencies.
      const attached = new Set(result.attachedPersistent.map(entry => entry.taskId));
      for (const taskId of result.taskIds) {
        if (!attached.has(taskId)) {
          dispatch(taskEventReceived({date: Date.now(), contextualTaskId: taskId, state: {type: `scheduled`}}));
        }
      }

      requestHistoryRefresh();

      if (result.attachedPersistent.length > 0)
        dispatch(showToast({tone: `info`, title: `${task.taskName} is already running`, message: `Showing the output of the running instance.`}));


      if (open) {
        await navigate({to: `/tasks`, search: {task: key}});
      }
    } catch (error) {
      dispatch(showToast({tone: `danger`, title: `Couldn't run ${task.taskName}`, message: errorMessage(error)}));
    }
  }, [daemon, dispatch, navigate]);

  const stop = useCallback(async (task: TaskLike, runs?: ReadonlyArray<Run>) => {
    if (!daemon)
      return;

    try {
      if (task.isPersistent) {
        const result = await daemon.stopTask(task.taskName, task.workspace);
        if (!result.success)
          throw new Error(result.error ?? `Unknown error`);

        return;
      }

      const active = (runs ?? runsByTask.get(taskKey(task.workspace, task.taskName)) ?? [])
        .filter(candidate => isActiveStatus(candidate.status));

      const contexts = new Set(active.map(candidate => candidate.contextId));
      await Promise.all([...contexts].map(contextId => daemon.cancelContext(contextId)));
    } catch (error) {
      dispatch(showToast({tone: `danger`, title: `Couldn't stop ${task.taskName}`, message: errorMessage(error)}));
    }
  }, [daemon, dispatch, runsByTask]);

  const restart = useCallback(async (task: TaskLike) => {
    await stop(task);
    await run(task, {open: false});
  }, [run, stop]);

  return {run, stop, restart};
}
