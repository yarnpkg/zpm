import {Link}                                                                                                          from '@tanstack/react-router';
import {lazy, Suspense, useMemo}                                                                                       from 'react';

import {projectName}                                                                                                   from '../components/app-shell';
import {HistoryIcon, InfinityIcon, PlayIcon, StopIcon, TerminalIcon}                                                   from '../components/icons';
import {StatusDot, StatusPill}                                                                                         from '../components/status';
import {Button, Card, CardHeader, EmptyState, Spinner}                                                                 from '../components/ui';
import type {DeclaredTaskInfo}                                                                                         from '../generated/daemon-protocol';
import {useNow}                                                                                                        from '../lib/hooks';
import {formatDuration, formatRelative, formatVersion, isActiveStatus, runDuration, shortContextId, taskKey, type Run} from '../lib/runs';
import {useTaskActions}                                                                                                from '../lib/task-actions';
import {useAppSelector}                                                                                                from '../store/hooks';
import {selectIsConnected}                                                                                             from '../store/slices/connectionSlice';
import {selectActiveRuns, selectHistoryLoaded, selectRuns, selectRunsByTask}                                           from '../store/slices/historySlice';
import {selectMeta}                                                                                                    from '../store/slices/metaSlice';
import {selectReadmeContent, selectReadmeLoading}                                                                      from '../store/slices/readmeSlice';
import {selectStats}                                                                                                   from '../store/slices/statsSlice';
import {selectDeclaredTasks, selectTaskfileErrors}                                                                     from '../store/slices/tasksSlice';

// The Markdown pipeline (and its emoji and HTML parsers) is most of the size
// of the bundle; only this page needs it.
const ReadmeMarkdown = lazy(async () => ({default: (await import(`../components/markdown`)).ReadmeMarkdown}));

function StatCell({label, value, unit, tone}: {label: string, value: React.ReactNode, unit?: string, tone?: string}) {
  return (
    <div className={`border-r border-b border-line px-5 py-4`}>
      <div className={`eyebrow mb-2`}>{label}</div>
      <div className={`flex items-baseline gap-1.5 text-[26px] leading-none font-medium tracking-[-0.02em] ${tone ?? `text-fg`}`}>
        {value}
        {unit && <span className={`font-mono text-[11px] font-normal tracking-normal text-fg-mute`}>{unit}</span>}
      </div>
    </div>
  );
}

function RunRow({run, now}: {run: Run, now: number}) {
  return (
    <Link
      to={`/tasks`}
      search={{task: run.taskKey, run: run.id}}
      className={`group flex items-center gap-3 px-5 py-2.5 no-underline transition-colors hover:bg-hover`}
    >
      <StatusDot status={run.status} />
      <span className={`min-w-0 flex-1 truncate font-mono text-[13px]`}>
        <span className={`text-fg-mute`}>{run.workspace}:</span>
        <span className={`text-fg`}>{run.taskName}</span>
      </span>
      <span className={`hidden font-mono text-[11px] text-fg-mute sm:inline`}>{shortContextId(run.contextId)}</span>
      <span className={`w-16 text-right font-mono text-[11.5px] text-fg-dim tabular-nums`}>{formatDuration(runDuration(run, now))}</span>
      <StatusPill status={run.status} compact={true} />
    </Link>
  );
}

function PersistentRow({task, latest}: {task: DeclaredTaskInfo, latest: Run | undefined}) {
  const {run, stop} = useTaskActions();
  const status = latest?.status ?? `idle`;
  const active = latest ? isActiveStatus(latest.status) : false;

  return (
    <div className={`flex items-center gap-3 px-5 py-2.5`}>
      <StatusDot status={status} />
      <Link
        to={`/tasks`}
        search={{task: taskKey(task.workspace, task.taskName)}}
        className={`min-w-0 flex-1 truncate font-mono text-[13px] no-underline hover:underline`}
      >
        <span className={`text-fg-mute`}>{task.workspace}:</span>
        <span className={`text-fg`}>{task.taskName}</span>
      </Link>
      <StatusPill status={status} compact={true} />
      {active ? (
        <Button size={`sm`} variant={`ghost`} onClick={() => void stop(task)} aria-label={`Stop ${task.taskName}`}>
          <StopIcon size={12} /> Stop
        </Button>
      ) : (
        <Button size={`sm`} variant={`ghost`} onClick={() => void run(task, {open: false})} aria-label={`Start ${task.taskName}`}>
          <PlayIcon size={12} /> Start
        </Button>
      )}
    </div>
  );
}

export function OverviewRoute() {
  const isConnected = useAppSelector(selectIsConnected);
  const meta = useAppSelector(selectMeta);
  const tasks = useAppSelector(selectDeclaredTasks);
  const taskfileErrors = useAppSelector(selectTaskfileErrors);
  const runs = useAppSelector(selectRuns);
  const runsByTask = useAppSelector(selectRunsByTask);
  const activeRuns = useAppSelector(selectActiveRuns);
  const historyLoaded = useAppSelector(selectHistoryLoaded);
  const stats = useAppSelector(selectStats);
  const readme = useAppSelector(selectReadmeContent);
  const readmeLoading = useAppSelector(selectReadmeLoading);

  const now = useNow(1000, activeRuns.length > 0);

  const workspaceCount = useMemo(() => new Set(tasks.map(task => task.workspace)).size, [tasks]);
  const persistentTasks = useMemo(() => tasks.filter(task => task.isPersistent), [tasks]);

  const finished = runs.filter(run => !isActiveStatus(run.status));
  const failedCount = finished.filter(run => run.status === `failed`).length;
  const succeededCount = finished.filter(run => run.status === `succeeded`).length;

  const recent = runs.slice(0, 8);

  return (
    <div className={`mx-auto w-full max-w-[1400px] px-4 pt-10 pb-16 md:px-7`}>
      <header className={`mb-10 grid grid-cols-1 gap-6 md:grid-cols-[1fr_auto] md:items-end`}>
        <div className={`min-w-0`}>
          <div className={`eyebrow text-xs tracking-[0.1em]`}>Project</div>
          <h1 className={`mt-3 truncate text-[clamp(34px,4.5vw,54px)] leading-[1.04] font-medium tracking-[-0.025em]`}>
            {meta ? projectName(meta.cwd) : isConnected ? <Spinner className={`size-8 text-fg-mute`} /> : `—`}
          </h1>
          {meta && (
            <p className={`mt-3 truncate font-mono text-[13px] text-fg-mute`} title={meta.cwd}>{meta.cwd}</p>
          )}
        </div>

        <div className={`flex flex-wrap gap-2`}>
          <Link to={`/tasks`}><Button variant={`primary`}><TerminalIcon size={15} /> Open tasks</Button></Link>
          <Link to={`/history`}><Button><HistoryIcon size={15} /> History</Button></Link>
        </div>
      </header>

      <Card className={`mb-8 overflow-hidden`}>
        <div className={`-mr-px -mb-px grid grid-cols-2 lg:grid-cols-4`}>
          <StatCell label={`Declared tasks`} value={tasks.length} unit={`in ${workspaceCount} workspace${workspaceCount === 1 ? `` : `s`}`} />
          <StatCell label={`Running now`} value={activeRuns.length} tone={activeRuns.length > 0 ? `text-accent` : undefined} />
          <StatCell label={`Succeeded`} value={succeededCount} unit={`recent runs`} tone={succeededCount > 0 ? `text-success` : undefined} />
          <StatCell label={`Failed`} value={failedCount} unit={`recent runs`} tone={failedCount > 0 ? `text-danger` : undefined} />
        </div>
      </Card>

      {taskfileErrors.length > 0 && (
        <div className={`mb-8 space-y-2`}>
          {taskfileErrors.map(error => (
            <div key={error.workspace} className={`rounded-xl border border-l-[3px] border-[var(--adm-danger-border)] bg-[var(--adm-danger-bg)] px-4 py-3 backdrop-blur-md`}>
              <p className={`text-[12px] font-semibold tracking-[0.1em] text-[var(--adm-danger-fg)] uppercase`}>Taskfile error · {error.workspace}</p>
              <pre className={`mt-1.5 font-mono text-[12.5px] whitespace-pre-wrap text-fg-dim`}>{error.message}</pre>
            </div>
          ))}
        </div>
      )}

      <div className={`grid grid-cols-1 gap-6 lg:grid-cols-[minmax(0,1.35fr)_minmax(0,1fr)]`}>
        <Card className={`overflow-hidden`}>
          <CardHeader
            label={`Activity`}
            title={activeRuns.length > 0 ? `${activeRuns.length} running` : `Recent runs`}
            actions={<Link to={`/history`} className={`text-[12.5px] text-accent no-underline hover:underline`}>See all</Link>}
          />
          {!historyLoaded ? (
            <div className={`flex justify-center py-10 text-fg-mute`}><Spinner /></div>
          ) : recent.length === 0 && activeRuns.length === 0 ? (
            <EmptyState icon={<PlayIcon />} title={`Nothing ran yet`}>
              Tasks started from here or with <code className={`font-mono text-fg`}>yarn tasks run</code> show up as they run.
            </EmptyState>
          ) : (
            <div className={`divide-y divide-line py-1`}>
              {[...activeRuns, ...recent.filter(run => !isActiveStatus(run.status))].slice(0, 10).map(run => (
                <RunRow key={run.id} run={run} now={now} />
              ))}
            </div>
          )}
        </Card>

        <div className={`flex flex-col gap-6`}>
          <Card className={`overflow-hidden`}>
            <CardHeader label={`Services`} title={`Persistent tasks`} />
            {persistentTasks.length === 0 ? (
              <EmptyState icon={<InfinityIcon />} title={`No persistent task`}>
                Tasks marked with <code className={`font-mono text-fg`}>@persistent</code> in a taskfile (dev servers, watchers) can be started and stopped from here.
              </EmptyState>
            ) : (
              <div className={`divide-y divide-line py-1`}>
                {persistentTasks.map(task => (
                  <PersistentRow key={taskKey(task.workspace, task.taskName)} task={task} latest={runsByTask.get(taskKey(task.workspace, task.taskName))?.[0]} />
                ))}
              </div>
            )}
          </Card>

          <Card className={`overflow-hidden`}>
            <CardHeader label={`Daemon`} title={meta ? `Yarn ${formatVersion(meta.version)}` : `Daemon`} />
            <dl className={`grid grid-cols-3 gap-px bg-line font-mono text-[11.5px]`}>
              {([
                [`Tasks`, stats?.tasksCount],
                [`Prepared`, stats?.preparedCount],
                [`Subtasks`, stats?.subtasksCount],
                [`Buffers`, stats?.outputBufferCount],
                [`Closed`, stats?.closedTasksCount],
                [`Watched files`, stats?.watchedFilesCount],
              ] as const).map(([label, value]) => (
                <div key={label} className={`bg-card-solid/60 px-4 py-3`}>
                  <dt className={`text-[10px] tracking-[0.1em] text-fg-mute uppercase`}>{label}</dt>
                  <dd className={`mt-1 text-[15px] text-fg`}>{value ?? `—`}</dd>
                </div>
              ))}
            </dl>
            {runs[0] && (
              <p className={`border-t border-line px-5 py-2.5 text-[12px] text-fg-mute`}>
                Last activity {formatRelative(runs[0].endedAt ?? runs[0].createdAt, now)}
              </p>
            )}
          </Card>
        </div>
      </div>

      <section className={`mt-10`}>
        <div className={`mb-4 flex items-baseline justify-between`}>
          <div className={`eyebrow text-xs tracking-[0.1em]`}>README.md</div>
        </div>
        <Card className={`px-6 py-7 md:px-10 md:py-9`}>
          {readmeLoading && readme === null ? (
            <div className={`flex justify-center py-6 text-fg-mute`}><Spinner /></div>
          ) : readme !== null ? (
            <Suspense fallback={<div className={`flex justify-center py-6 text-fg-mute`}><Spinner /></div>}>
              <ReadmeMarkdown content={readme} className={`max-w-[820px]`} />
            </Suspense>
          ) : (
            <p className={`text-[14px] text-fg-mute`}>No README.md at the root of the project.</p>
          )}
        </Card>
      </section>
    </div>
  );
}
