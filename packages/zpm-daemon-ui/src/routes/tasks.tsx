import {getRouteApi, useNavigate}                                                                                                  from '@tanstack/react-router';
import {useCallback, useEffect, useMemo, useRef, useState}                                                                         from 'react';

import {splitRanges}                                                                                                               from '../components/command-palette';
import {ArrowDownIcon, ChevronIcon, CloseIcon, InfinityIcon, PlayIcon, RestartIcon, SearchIcon, StopIcon, TerminalIcon, TrashIcon} from '../components/icons';
import {StatusDot, StatusPill}                                                                                                     from '../components/status';
import {TaskTerminal, type TaskTerminalHandle}                                                                                     from '../components/task-terminal';
import {Button, EmptyState, HighlightedText, Kbd, SegmentedControl, Spinner}                                                       from '../components/ui';
import type {DeclaredTaskInfo}                                                                                                     from '../generated/daemon-protocol';
import {fuzzyMatch, type FuzzyMatch}                                                                                               from '../lib/fuzzy-match';
import {isEditableTarget, useNow}                                                                                                  from '../lib/hooks';
import {formatClock, formatDuration, formatRelative, isActiveStatus, parseTaskKey, runDuration, shortContextId, taskKey, type Run} from '../lib/runs';
import {useTaskActions}                                                                                                            from '../lib/task-actions';
import {useAppDispatch, useAppSelector}                                                                                            from '../store/hooks';
import {selectIsConnected}                                                                                                         from '../store/slices/connectionSlice';
import {selectRunsById, selectRunsByTask}                                                                                          from '../store/slices/historySlice';
import {selectDeclaredTasks, selectTaskfileErrors, selectTasksLoaded}                                                              from '../store/slices/tasksSlice';
import {selectCollapsedWorkspaces, selectFilter, selectView, setFilter, setView, toggleWorkspace, type TaskListView}               from '../store/slices/uiSlice';

const MAX_RUN_TABS = 8;

const routeApi = getRouteApi(`/tasks`);

interface ListEntry {
  task: DeclaredTaskInfo;
  key: string;
  match: FuzzyMatch | null;
  latest: Run | undefined;
}

function useTaskList() {
  const tasks = useAppSelector(selectDeclaredTasks);
  const runsByTask = useAppSelector(selectRunsByTask);
  const filter = useAppSelector(selectFilter);
  const view = useAppSelector(selectView);

  return useMemo(() => {
    const needle = filter.trim();
    const entries: Array<ListEntry> = [];

    for (const task of tasks) {
      const key = taskKey(task.workspace, task.taskName);
      const latest = runsByTask.get(key)?.[0];

      if (view === `active` && !(latest && isActiveStatus(latest.status)))
        continue;
      if (view === `persistent` && !task.isPersistent)
        continue;

      if (needle === ``) {
        entries.push({task, key, match: null, latest});
      } else {
        const match = fuzzyMatch(needle, key);
        if (match) {
          entries.push({task, key, match, latest});
        }
      }
    }

    if (needle !== ``)
      entries.sort((a, b) => (b.match?.score ?? 0) - (a.match?.score ?? 0));

    const groups = new Map<string, Array<ListEntry>>();
    for (const entry of entries) {
      let group = groups.get(entry.task.workspace);
      if (!group) {
        group = [];
        groups.set(entry.task.workspace, group);
      }
      group.push(entry);
    }

    const counts = {
      all: tasks.length,
      active: tasks.filter(task => {
        const latest = runsByTask.get(taskKey(task.workspace, task.taskName))?.[0];
        return latest && isActiveStatus(latest.status);
      }).length,
      persistent: tasks.filter(task => task.isPersistent).length,
    };

    return {entries, groups, counts};
  }, [tasks, runsByTask, filter, view]);
}

function TaskRow({entry, selected, now, onSelect}: {entry: ListEntry, selected: boolean, now: number, onSelect: () => void}) {
  const {run, stop} = useTaskActions();
  const ranges = splitRanges(entry.match?.ranges ?? [], entry.task.workspace.length);
  const active = entry.latest ? isActiveStatus(entry.latest.status) : false;

  return (
    <li>
      <div
        role={`option`}
        aria-selected={selected}
        data-task-key={entry.key}
        onClick={onSelect}
        onDoubleClick={() => !active && void run(entry.task)}
        className={`group relative flex h-8 cursor-pointer items-center gap-2.5 rounded-lg pr-1.5 pl-3 text-[13px] select-none ${selected ? `bg-selected text-fg` : `text-fg-dim hover:bg-hover hover:text-fg`}`}
      >
        {selected && <span className={`absolute top-1.5 bottom-1.5 left-0 w-[2px] rounded-full bg-accent`} />}
        <StatusDot status={entry.latest?.status ?? `idle`} />
        <span className={`min-w-0 flex-1 truncate font-mono text-[12.5px]`}>
          <HighlightedText text={entry.task.taskName} ranges={ranges.task} />
        </span>

        {entry.task.isPersistent && <InfinityIcon size={13} className={`shrink-0 text-fg-mute`} />}

        <span className={`font-mono text-[10.5px] text-fg-mute tabular-nums group-hover:hidden`}>
          {entry.latest && (active ? formatDuration(runDuration(entry.latest, now)) : formatRelative(entry.latest.endedAt ?? entry.latest.createdAt, now))}
        </span>

        <button
          type={`button`}
          onClick={event => {
            event.stopPropagation();
            void (active ? stop(entry.task) : run(entry.task));
          }}
          className={`hidden size-6 cursor-pointer items-center justify-center rounded-md group-hover:inline-flex ${active ? `text-danger hover:bg-danger-soft` : `text-accent hover:bg-accent-soft`}`}
          aria-label={active ? `Stop ${entry.key}` : `Run ${entry.key}`}
          title={active ? `Stop` : `Run`}
        >
          {active ? <StopIcon size={12} /> : <PlayIcon size={12} />}
        </button>
      </div>
    </li>
  );
}

function TaskRail({selectedKey, onSelect, filterRef}: {selectedKey: string | null, onSelect: (key: string) => void, filterRef: React.RefObject<HTMLInputElement | null>}) {
  const dispatch = useAppDispatch();
  const filter = useAppSelector(selectFilter);
  const view = useAppSelector(selectView);
  const collapsed = useAppSelector(selectCollapsedWorkspaces);
  const isConnected = useAppSelector(selectIsConnected);
  const loaded = useAppSelector(selectTasksLoaded);
  const taskfileErrors = useAppSelector(selectTaskfileErrors);
  const {run} = useTaskActions();

  const {entries, groups, counts} = useTaskList();
  const anyActive = entries.some(entry => entry.latest && isActiveStatus(entry.latest.status));
  const now = useNow(1000, anyActive);
  const filtering = filter.trim() !== ``;

  const visibleKeys = useMemo(() => {
    const keys: Array<string> = [];
    for (const [workspace, group] of groups) {
      if (filtering || !collapsed.includes(workspace)) {
        keys.push(...group.map(entry => entry.key));
      }
    }
    return keys;
  }, [groups, collapsed, filtering]);

  const move = (delta: number) => {
    if (visibleKeys.length === 0)
      return;

    const index = selectedKey ? visibleKeys.indexOf(selectedKey) : -1;
    const next = visibleKeys[Math.max(0, Math.min(visibleKeys.length - 1, index + delta))];
    if (next) {
      onSelect(next);
    }
  };

  const onFilterKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (event.key === `ArrowDown`) {
      event.preventDefault();
      move(1);
    } else if (event.key === `ArrowUp`) {
      event.preventDefault();
      move(-1);
    } else if (event.key === `Enter`) {
      event.preventDefault();
      const target = entries.find(entry => entry.key === selectedKey) ?? entries[0];
      if (target) {
        onSelect(target.key);
        if (!event.shiftKey && !(target.latest && isActiveStatus(target.latest.status))) {
          void run(target.task);
        }
      }
    } else if (event.key === `Escape`) {
      if (filter !== ``) {
        dispatch(setFilter(``));
      } else {
        event.currentTarget.blur();
      }
    }
  };

  // Typing narrows the list down to the best match.
  // Only when the filter changes: the selection is free to move afterwards.
  const lastFilterRef = useRef(filter);
  useEffect(() => {
    if (lastFilterRef.current === filter)
      return;

    lastFilterRef.current = filter;
    if (filtering && entries[0] && !entries.some(entry => entry.key === selectedKey)) {
      onSelect(entries[0].key);
    }
  }, [filter, filtering, entries, selectedKey, onSelect]);

  useEffect(() => {
    if (selectedKey) {
      document.querySelector(`[data-task-key="${CSS.escape(selectedKey)}"]`)?.scrollIntoView({block: `nearest`});
    }
  }, [selectedKey]);

  return (
    <aside className={`glass flex max-h-[45dvh] w-full shrink-0 flex-col overflow-hidden rounded-2xl md:max-h-none md:w-[300px]`}>
      <div className={`space-y-2.5 border-b border-line p-3`}>
        <label className={`flex h-9 items-center gap-2 rounded-[10px] border border-line-strong bg-field px-2.5 transition-colors focus-within:border-accent-line`}>
          <SearchIcon size={13} className={`text-fg-mute`} />
          <input
            ref={filterRef}
            data-task-filter={true}
            type={`text`}
            value={filter}
            spellCheck={false}
            onChange={event => dispatch(setFilter(event.target.value))}
            onKeyDown={onFilterKeyDown}
            placeholder={`Filter tasks`}
            className={`min-w-0 flex-1 bg-transparent font-mono text-[12.5px] text-fg outline-none placeholder:font-sans placeholder:text-fg-mute`}
          />
          {filter ? (
            <button type={`button`} aria-label={`Clear the filter`} onClick={() => dispatch(setFilter(``))} className={`cursor-pointer rounded p-0.5 text-fg-mute hover:text-fg`}>
              <CloseIcon size={12} />
            </button>
          ) : (
            <Kbd>/</Kbd>
          )}
        </label>

        <SegmentedControl<TaskListView>
          value={view}
          onChange={value => dispatch(setView(value))}
          className={`w-full [&>button]:flex-1 [&>button]:justify-center`}
          options={[
            {value: `all`, label: `All`, count: counts.all},
            {value: `active`, label: `Running`, count: counts.active},
            {value: `persistent`, label: <InfinityIcon size={14} />, count: counts.persistent},
          ]}
        />
      </div>

      <div className={`min-h-0 flex-1 overflow-y-auto px-2 pt-1 pb-3`} role={`listbox`} aria-label={`Tasks`}>
        {taskfileErrors.map(error => (
          <div key={error.workspace} className={`mx-1 mt-2 rounded-lg border border-l-[3px] border-[var(--adm-danger-border)] bg-[var(--adm-danger-bg)] px-3 py-2`}>
            <p className={`font-mono text-[11px] font-semibold text-[var(--adm-danger-fg)]`}>{error.workspace}</p>
            <p className={`mt-0.5 font-mono text-[11px] whitespace-pre-wrap text-fg-dim`}>{error.message}</p>
          </div>
        ))}

        {!isConnected ? (
          <p className={`px-3 py-6 text-center text-[13px] text-fg-mute`}>Waiting for the daemon…</p>
        ) : !loaded ? (
          <div className={`flex justify-center py-8 text-fg-mute`}><Spinner /></div>
        ) : groups.size === 0 ? (
          <p className={`px-3 py-6 text-center text-[13px] text-fg-mute`}>
            {counts.all === 0 ? `No task declared in this project.` : filtering ? `No task matches “${filter}”.` : `No task here.`}
          </p>
        ) : (
          [...groups].map(([workspace, group]) => {
            const isCollapsed = !filtering && collapsed.includes(workspace);
            return (
              <section key={workspace} className={`mt-1`}>
                <button
                  type={`button`}
                  onClick={() => dispatch(toggleWorkspace(workspace))}
                  className={`sticky top-0 z-[1] flex h-8 w-full cursor-pointer items-center gap-1.5 rounded-md bg-[color-mix(in_oklab,var(--card-solid)_94%,transparent)] px-2 text-left`}
                >
                  <ChevronIcon size={11} className={`shrink-0 text-fg-mute transition-transform ${isCollapsed ? `` : `rotate-90`}`} />
                  <span className={`eyebrow min-w-0 flex-1 truncate normal-case`} title={workspace}>{workspace}</span>
                  <span className={`font-mono text-[10px] text-fg-mute`}>{group.length}</span>
                </button>
                {!isCollapsed && (
                  <ul className={`space-y-px`}>
                    {group.map(entry => (
                      <TaskRow key={entry.key} entry={entry} selected={entry.key === selectedKey} now={now} onSelect={() => onSelect(entry.key)} />
                    ))}
                  </ul>
                )}
              </section>
            );
          })
        )}
      </div>

      <div className={`flex items-center gap-3 border-t border-line px-3 py-2 text-[11px] text-fg-mute`}>
        <span className={`flex items-center gap-1`}><Kbd>↑↓</Kbd> select</span>
        <span className={`flex items-center gap-1`}><Kbd>↵</Kbd> run</span>
        <span className={`flex items-center gap-1`}><Kbd>s</Kbd> stop</span>
      </div>
    </aside>
  );
}

function RunTabs({runs, current, following, onSelect}: {runs: Array<Run>, current: Run | null, following: boolean, onSelect: (run: Run | null) => void}) {
  if (runs.length === 0)
    return null;

  const total = runs.length;

  return (
    <div className={`flex items-center gap-1 overflow-x-auto border-b border-line px-3 py-2`}>
      <button
        type={`button`}
        onClick={() => onSelect(null)}
        className={`inline-flex h-7 shrink-0 cursor-pointer items-center gap-1.5 rounded-lg border px-2.5 text-[12px] transition-colors ${following ? `border-accent-line bg-accent-soft text-accent` : `border-transparent text-fg-mute hover:bg-hover hover:text-fg`}`}
        title={`Show the latest run, and switch to the next ones as they start`}
      >
        <ArrowDownIcon size={12} />
        Latest
      </button>
      <span className={`mx-1 h-4 w-px shrink-0 bg-line`} />
      {runs.slice(0, MAX_RUN_TABS).map((run, index) => {
        const selected = !following && current?.id === run.id;
        return (
          <button
            key={run.id}
            type={`button`}
            onClick={() => onSelect(run)}
            className={`inline-flex h-7 shrink-0 cursor-pointer items-center gap-2 rounded-lg border px-2.5 font-mono text-[11.5px] transition-colors ${selected ? `border-line-strong bg-selected text-fg` : `border-transparent text-fg-mute hover:bg-hover hover:text-fg`}`}
            title={`${run.contextualTaskId}\n${new Date(run.createdAt).toLocaleString()}`}
          >
            <StatusDot status={run.status} className={`size-1.5`} />
            <span>#{total - index}</span>
            <span className={`text-fg-mute`}>{formatClock(run.createdAt)}</span>
          </button>
        );
      })}
    </div>
  );
}

function TerminalPanel({run}: {run: Run | null}) {
  const terminalRef = useRef<TaskTerminalHandle>(null);
  const [lineCount, setLineCount] = useState(0);
  const [searchOpen, setSearchOpen] = useState(false);
  const [query, setQuery] = useState(``);
  const [results, setResults] = useState<{index: number, count: number} | null>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    setResults(null);
  }, [run?.contextualTaskId]);

  const onPanelKeyDown = (event: React.KeyboardEvent) => {
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === `f`) {
      event.preventDefault();
      setSearchOpen(true);
      requestAnimationFrame(() => searchInputRef.current?.select());
    }
  };

  const closeSearch = () => {
    setSearchOpen(false);
    setQuery(``);
    setResults(null);
    terminalRef.current?.clearSearch();
  };

  return (
    <div className={`relative flex min-h-0 flex-1 flex-col`} onKeyDownCapture={onPanelKeyDown}>
      <div className={`flex h-10 shrink-0 items-center gap-2 border-b border-line px-3`}>
        <TerminalIcon size={14} className={`text-fg-mute`} />
        <span className={`eyebrow`}>Output</span>
        <span className={`font-mono text-[10.5px] text-fg-mute`}>{lineCount} line{lineCount === 1 ? `` : `s`}</span>
        <div className={`flex-1`} />

        {searchOpen ? (
          <div className={`flex h-7 items-center gap-1.5 rounded-lg border border-accent-line bg-field px-2`}>
            <SearchIcon size={12} className={`text-fg-mute`} />
            <input
              ref={searchInputRef}
              autoFocus={true}
              value={query}
              spellCheck={false}
              onChange={event => {
                setQuery(event.target.value);
                if (event.target.value) {
                  terminalRef.current?.findNext(event.target.value);
                } else {
                  terminalRef.current?.clearSearch();
                  setResults(null);
                }
              }}
              onKeyDown={event => {
                if (event.key === `Enter`) {
                  event.preventDefault();
                  if (event.shiftKey) {
                    terminalRef.current?.findPrevious(query);
                  } else {
                    terminalRef.current?.findNext(query);
                  }
                } else if (event.key === `Escape`) {
                  event.preventDefault();
                  closeSearch();
                }
              }}
              placeholder={`Find in output`}
              className={`w-40 bg-transparent font-mono text-[12px] text-fg outline-none placeholder:font-sans placeholder:text-fg-mute`}
            />
            {results && query && (
              <span className={`font-mono text-[10.5px] text-fg-mute tabular-nums`}>
                {results.count === 0 ? `0/0` : `${results.index + 1}/${results.count}`}
              </span>
            )}
            <button type={`button`} aria-label={`Close the search`} onClick={closeSearch} className={`cursor-pointer rounded p-0.5 text-fg-mute hover:text-fg`}>
              <CloseIcon size={11} />
            </button>
          </div>
        ) : (
          <Button size={`sm`} variant={`ghost`} onClick={() => setSearchOpen(true)} title={`Find in output (Ctrl+F)`}>
            <SearchIcon size={12} /> Find
          </Button>
        )}

        <Button size={`sm`} variant={`ghost`} onClick={() => terminalRef.current?.scrollToBottom()} aria-label={`Scroll to the bottom`} title={`Scroll to the bottom`}>
          <ArrowDownIcon size={12} />
        </Button>
        <Button size={`sm`} variant={`ghost`} onClick={() => terminalRef.current?.clear()} aria-label={`Clear the output`} title={`Clear the output (the daemon keeps it)`}>
          <TrashIcon size={12} />
        </Button>
      </div>

      <div className={`relative min-h-0 flex-1 bg-term-bg`}>
        <div className={`absolute inset-0 py-2 pr-1 pl-3`}>
          <TaskTerminal
            ref={terminalRef}
            taskId={run?.contextualTaskId ?? null}
            onLineCount={setLineCount}
            onSearchResults={setResults}
          />
        </div>

        {run && lineCount === 0 && (
          <div className={`pointer-events-none absolute inset-0 flex items-center justify-center text-[13px] text-fg-mute`}>
            {isActiveStatus(run.status) ? (
              <span className={`flex items-center gap-2`}><Spinner /> Waiting for output…</span>
            ) : (
              `This run didn't print anything (or the daemon no longer has its output).`
            )}
          </div>
        )}
      </div>
    </div>
  );
}

function StatusBar({run, now}: {run: Run | null, now: number}) {
  if (!run)
    return null;

  return (
    <div className={`flex h-7 shrink-0 items-center gap-4 overflow-hidden bg-status px-3 font-mono text-[11px] whitespace-nowrap text-status-fg`}>
      <span className={`truncate opacity-90`} title={run.contextualTaskId}>{run.taskKey}</span>
      <span className={`opacity-75`}>ctx {shortContextId(run.contextId)}</span>
      {run.pid !== null && <span className={`opacity-75`}>pid {run.pid}</span>}
      <div className={`flex-1`} />
      <span className={`opacity-75`}>started {formatClock(run.startedAt ?? run.createdAt)}</span>
      <span>{formatDuration(runDuration(run, now))}</span>
      {run.exitCode !== null && <span className={run.exitCode === 0 ? `` : `font-semibold`}>exit {run.exitCode}</span>}
      {run.signal !== null && <span className={`font-semibold`}>signal {run.signal}</span>}
    </div>
  );
}

function TaskDetail({task, runs, current, following, onSelectRun}: {
  task: DeclaredTaskInfo | null;
  runs: Array<Run>;
  current: Run | null;
  following: boolean;
  onSelectRun: (run: Run | null) => void;
}) {
  const {run, stop, restart} = useTaskActions();
  const isConnected = useAppSelector(selectIsConnected);
  const active = current ? isActiveStatus(current.status) : false;
  const latestActive = runs[0] ? isActiveStatus(runs[0].status) : false;
  const now = useNow(1000, active);

  const ref = task ?? (current ? {workspace: current.workspace, taskName: current.taskName, isPersistent: false} : null);
  if (!ref)
    return null;

  const declared = task !== null;

  return (
    <section className={`glass flex min-h-[420px] min-w-0 flex-1 flex-col overflow-hidden rounded-2xl`}>
      <header className={`flex flex-wrap items-center gap-x-4 gap-y-3 border-b border-line px-5 py-4`}>
        <div className={`min-w-0 flex-1`}>
          <div className={`eyebrow flex items-center gap-2 normal-case`}>
            <span className={`truncate`}>{ref.workspace}</span>
            {ref.isPersistent && (
              <span className={`inline-flex shrink-0 items-center gap-1 rounded-full border border-line px-1.5 py-px text-[9.5px] tracking-[0.1em] whitespace-nowrap uppercase`}>
                <InfinityIcon size={11} /> persistent
              </span>
            )}
          </div>
          <div className={`mt-1 flex items-center gap-3`}>
            <h1 className={`truncate font-mono text-[20px] font-medium tracking-[-0.01em] text-fg`}>{ref.taskName}</h1>
            <StatusPill status={current?.status ?? `idle`} run={current} />
          </div>
          {current && (
            <p className={`mt-1.5 text-[12.5px] text-fg-mute`}>
              {current.status === `queued`
                ? <>Queued {formatRelative(current.createdAt, now)}, waiting for its dependencies</>
                : active
                  ? <>Started {formatRelative(current.startedAt ?? current.createdAt, now)}</>
                  : current.startedAt === null
                    ? <>{current.status === `cancelled` ? `Cancelled` : `Ended`} {formatRelative(current.endedAt ?? current.createdAt, now)}, before it started</>
                    : <>Ran {formatRelative(current.endedAt ?? current.createdAt, now)} · took {formatDuration(runDuration(current, now))}</>}
              {!declared && ` · no longer declared`}
            </p>
          )}
        </div>

        <div className={`flex items-center gap-2`}>
          {latestActive ? (
            <>
              {ref.isPersistent && (
                <Button onClick={() => void restart(ref)} disabled={!isConnected || !declared}>
                  <RestartIcon size={14} /> Restart
                </Button>
              )}
              <Button variant={`danger`} onClick={() => void stop(ref, runs)} disabled={!isConnected}>
                <StopIcon size={13} /> {ref.isPersistent ? `Stop` : `Cancel`}
              </Button>
            </>
          ) : (
            <Button variant={`primary`} onClick={() => void run(ref)} disabled={!isConnected || !declared}>
              <PlayIcon size={13} /> {runs.length > 0 ? `Run again` : `Run`}
            </Button>
          )}
        </div>
      </header>

      <RunTabs runs={runs} current={current} following={following} onSelect={onSelectRun} />

      {current ? (
        <TerminalPanel run={current} />
      ) : (
        <div className={`flex flex-1 items-center justify-center bg-term-bg`}>
          <EmptyState icon={<PlayIcon />} title={`This task didn't run yet`}>
            Its output shows up here as soon as it starts, wherever it's started from.
          </EmptyState>
        </div>
      )}

      <StatusBar run={current} now={now} />
    </section>
  );
}

export function TasksRoute() {
  const navigate = useNavigate({from: `/tasks`});
  const search = routeApi.useSearch();
  const tasks = useAppSelector(selectDeclaredTasks);
  const runsByTask = useAppSelector(selectRunsByTask);
  const runsById = useAppSelector(selectRunsById);
  const {entries} = useTaskList();
  const {run, stop, restart} = useTaskActions();
  const filterRef = useRef<HTMLInputElement>(null);

  const selectedKey = search.task ?? null;
  const task = useMemo(() => {
    if (!selectedKey)
      return null;

    return tasks.find(candidate => taskKey(candidate.workspace, candidate.taskName) === selectedKey) ?? null;
  }, [tasks, selectedKey]);

  const runs = useMemo(() => (selectedKey ? runsByTask.get(selectedKey) ?? [] : []), [runsByTask, selectedKey]);
  const pinned = search.run ? runsById.get(search.run) ?? null : null;
  const following = pinned === null;
  const current = pinned ?? runs[0] ?? null;

  const select = useCallback((key: string) => {
    void navigate({search: {task: key}, replace: true});
  }, [navigate]);

  const selectRun = useCallback((target: Run | null) => {
    void navigate({search: prev => ({task: prev.task, run: target?.id}), replace: true});
  }, [navigate]);

  // Keyboard shortcuts of the page, outside of text fields.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.metaKey || event.ctrlKey || event.altKey || isEditableTarget(event.target))
        return;

      const ref = task ?? null;
      const latestActive = runs[0] ? isActiveStatus(runs[0].status) : false;

      switch (event.key) {
        case `/`: {
          event.preventDefault();
          filterRef.current?.focus();
          filterRef.current?.select();
        } break;

        case `j`:
        case `k`: {
          const index = selectedKey ? entries.findIndex(entry => entry.key === selectedKey) : -1;
          const next = entries[Math.max(0, Math.min(entries.length - 1, index + (event.key === `j` ? 1 : -1)))];
          if (next) {
            select(next.key);
          }
        } break;

        case `r`: {
          if (ref) {
            void (latestActive && ref.isPersistent ? restart(ref) : latestActive ? Promise.resolve() : run(ref));
          }
        } break;

        case `s`: {
          if (ref && latestActive) {
            void stop(ref, runs);
          }
        } break;
      }
    };

    // In the capture phase: the terminals swallow the keys pressed while
    // they have the focus.
    window.addEventListener(`keydown`, onKeyDown, true);
    return () => window.removeEventListener(`keydown`, onKeyDown, true);
  }, [task, runs, entries, selectedKey, select, run, stop, restart]);

  const parsed = selectedKey ? parseTaskKey(selectedKey) : null;
  const hasSelection = task !== null || current !== null;

  return (
    <div className={`mx-auto flex min-h-[560px] w-full max-w-[1400px] flex-1 flex-col gap-4 px-4 py-4 md:min-h-0 md:flex-row md:px-7 md:py-5`}>
      <TaskRail selectedKey={selectedKey} onSelect={select} filterRef={filterRef} />

      {hasSelection ? (
        <TaskDetail task={task} runs={runs} current={current} following={following} onSelectRun={selectRun} />
      ) : (
        <section className={`glass flex min-h-[420px] flex-1 items-center justify-center rounded-2xl`}>
          <EmptyState icon={<TerminalIcon />} title={parsed ? `${parsed.taskName} isn't declared anymore` : `Pick a task`}>
            <p>Its output streams here live, whether it runs from this panel or from <code className={`font-mono text-fg`}>yarn tasks run</code>.</p>
            <p className={`mt-4 flex flex-wrap items-center justify-center gap-x-4 gap-y-2 text-[12px] text-fg-mute`}>
              <span className={`flex items-center gap-1.5`}><Kbd>/</Kbd> filter</span>
              <span className={`flex items-center gap-1.5`}><Kbd>j</Kbd><Kbd>k</Kbd> move</span>
              <span className={`flex items-center gap-1.5`}><Kbd>r</Kbd> run</span>
              <span className={`flex items-center gap-1.5`}><Kbd>s</Kbd> stop</span>
            </p>
          </EmptyState>
        </section>
      )}
    </div>
  );
}
