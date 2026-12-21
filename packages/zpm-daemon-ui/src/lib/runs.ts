import type {TaskEvent, TaskEventState} from '../generated/daemon-protocol';

/**
 * The context in which the daemon runs every persistent task. Their
 * contextual ids don't change from one run to the next, which is why runs are
 * told apart by their events rather than by their ids.
 */
export const PERSISTENT_CONTEXT_ID = `4d84fea4-e0d4-4df6-8190-f312b86968b3`;

export type RunStatus =
  | `queued`
  | `running`
  | `warming-up`
  | `live`
  | `succeeded`
  | `failed`
  | `cancelled`;

export interface Run {
  /** Unique across runs, including the runs of a persistent task. */
  id: string;
  /** The id the daemon knows the task by (`workspace:task@context`). */
  contextualTaskId: string;
  /** `workspace:task` */
  taskKey: string;
  workspace: string;
  taskName: string;
  contextId: string;
  status: RunStatus;
  pid: number | null;
  exitCode: number | null;
  signal: number | null;
  /** First event of the run (usually when it got scheduled). */
  createdAt: number;
  startedAt: number | null;
  endedAt: number | null;
}

export interface TaskRef {
  workspace: string;
  taskName: string;
}

export function taskKey(workspace: string, taskName: string): string {
  return `${workspace}:${taskName}`;
}

export function parseTaskKey(key: string): TaskRef | null {
  // Task names can't contain colons, but scoped workspace names can't either,
  // so the last one is the separator.
  const idx = key.lastIndexOf(`:`);
  if (idx <= 0)
    return null;

  return {workspace: key.slice(0, idx), taskName: key.slice(idx + 1)};
}

export function parseContextualTaskId(id: string): (TaskRef & {taskKey: string, contextId: string}) | null {
  const atIdx = id.lastIndexOf(`@`);
  if (atIdx <= 0)
    return null;

  const key = id.slice(0, atIdx);
  const ref = parseTaskKey(key);
  if (!ref)
    return null;

  return {...ref, taskKey: key, contextId: id.slice(atIdx + 1)};
}

export function isActiveStatus(status: RunStatus): boolean {
  return status === `queued` || status === `running` || status === `warming-up` || status === `live`;
}

export function isFinishedStatus(status: RunStatus): boolean {
  return !isActiveStatus(status);
}

function statusFromState(state: TaskEventState, isPersistent: boolean): RunStatus {
  switch (state.type) {
    case `scheduled`: return `queued`;
    // Live notifications don't say whether the task is persistent, so the
    // started events they're turned into are fixed up here.
    case `started`: return isPersistent ? `warming-up` : `running`;
    case `warm-up`: return `warming-up`;
    case `live`: return `live`;
    case `completed`: return `succeeded`;
    case `failed`: return `failed`;
    case `cancelled`: return `cancelled`;
    default: throw new Error(`Unknown state: ${(state as {type: string}).type}`);
  }
}

function pidFromState(state: TaskEventState): number | null {
  if (state.type === `started` || state.type === `warm-up` || state.type === `live`)
    return state.pid > 0 ? state.pid : null;

  return null;
}

/**
 * Folds the events of the daemon into runs. A new run starts whenever a task
 * gets scheduled or spawned after its previous run finished.
 *
 * Returns the runs from the oldest to the most recent.
 */
export function buildRuns(events: ReadonlyArray<TaskEvent>, persistentKeys: ReadonlySet<string>): Array<Run> {
  const sorted = [...events].sort((a, b) => a.date - b.date);

  const runs: Array<Run> = [];
  const latestById = new Map<string, Run>();
  const countById = new Map<string, number>();

  for (const event of sorted) {
    const parsed = parseContextualTaskId(event.contextualTaskId);
    if (!parsed)
      continue;

    const isPersistent = persistentKeys.has(parsed.taskKey) || parsed.contextId === PERSISTENT_CONTEXT_ID;
    const status = statusFromState(event.state, isPersistent);

    let run = latestById.get(event.contextualTaskId);

    const startsRun = event.state.type === `scheduled` || event.state.type === `started` || event.state.type === `warm-up`;
    const needsNewRun = !run || (isFinishedStatus(run.status) && startsRun);

    // Pushing a task that's already running (a persistent one) schedules it
    // again without restarting it.
    if (run && !needsNewRun && event.state.type === `scheduled`)
      continue;

    if (needsNewRun) {
      const n = (countById.get(event.contextualTaskId) ?? 0) + 1;
      countById.set(event.contextualTaskId, n);

      run = {
        id: `${event.contextualTaskId}#${n}`,
        contextualTaskId: event.contextualTaskId,
        taskKey: parsed.taskKey,
        workspace: parsed.workspace,
        taskName: parsed.taskName,
        contextId: parsed.contextId,
        status,
        pid: null,
        exitCode: null,
        signal: null,
        createdAt: event.date,
        startedAt: null,
        endedAt: null,
      };

      runs.push(run);
      latestById.set(event.contextualTaskId, run);
    }

    // Events can arrive both from the history and from the live
    // notifications; a finished run doesn't go back to running.
    if (isFinishedStatus(run!.status) && !needsNewRun)
      continue;

    run!.status = status;
    run!.pid = pidFromState(event.state) ?? run!.pid;

    if (event.state.type === `started` || event.state.type === `warm-up`)
      run!.startedAt ??= event.date;

    if (isFinishedStatus(status)) {
      run!.endedAt = event.date;
      if (event.state.type === `failed`) {
        run!.exitCode = event.state.exit_code ?? null;
        run!.signal = event.state.signal ?? null;
      } else if (event.state.type === `completed`) {
        run!.exitCode = 0;
      }
    }
  }

  return runs;
}

export function runDuration(run: Run, now: number): number | null {
  // Runs cancelled before they started didn't take any time.
  const start = run.startedAt ?? (isActiveStatus(run.status) && run.status !== `queued` ? run.createdAt : null);
  if (start === null)
    return null;

  return (run.endedAt ?? now) - start;
}

export function formatDuration(ms: number | null): string {
  if (ms === null)
    return `—`;
  if (ms < 1000)
    return `${Math.max(0, Math.round(ms))}ms`;

  const totalSeconds = ms / 1000;
  if (totalSeconds < 10)
    return `${totalSeconds.toFixed(1)}s`;
  if (totalSeconds < 60)
    return `${Math.round(totalSeconds)}s`;

  const minutes = Math.floor(totalSeconds / 60);
  const seconds = Math.floor(totalSeconds % 60);
  if (minutes < 60)
    return `${minutes}m ${String(seconds).padStart(2, `0`)}s`;

  const hours = Math.floor(minutes / 60);
  return `${hours}h ${String(minutes % 60).padStart(2, `0`)}m`;
}

export function formatClock(ms: number): string {
  return new Date(ms).toLocaleTimeString([], {hour: `2-digit`, minute: `2-digit`, second: `2-digit`});
}

export function formatRelative(ms: number, now: number): string {
  const delta = Math.max(0, now - ms);
  if (delta < 5_000)
    return `just now`;
  if (delta < 60_000)
    return `${Math.floor(delta / 1000)}s ago`;
  if (delta < 3_600_000)
    return `${Math.floor(delta / 60_000)}m ago`;
  if (delta < 86_400_000)
    return `${Math.floor(delta / 3_600_000)}h ago`;

  return new Date(ms).toLocaleDateString([], {month: `short`, day: `numeric`});
}

export function formatDay(ms: number, now: number): string {
  const day = new Date(ms);
  const today = new Date(now);

  const sameDay = (a: Date, b: Date) =>
    a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();

  if (sameDay(day, today))
    return `Today`;

  const yesterday = new Date(now - 86_400_000);
  if (sameDay(day, yesterday))
    return `Yesterday`;

  return day.toLocaleDateString([], {weekday: `long`, month: `short`, day: `numeric`});
}

/** Builds of a commit carry its full hash in their version, which is a mouthful to display. */
export function formatVersion(version: string): string {
  return version.replace(/(\.hash-[0-9a-f]{7})[0-9a-f]+$/, `$1`);
}

export function shortContextId(contextId: string): string {
  if (contextId === PERSISTENT_CONTEXT_ID)
    return `persistent`;

  return contextId.slice(0, 8);
}
