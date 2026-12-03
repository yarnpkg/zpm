import {useNavigate}                          from '@tanstack/react-router';
import {useEffect, useMemo, useRef, useState} from 'react';

import type {DeclaredTaskInfo}                from '../generated/daemon-protocol';
import {fuzzyMatch, type FuzzyMatch}          from '../lib/fuzzy-match';
import {useNow}                               from '../lib/hooks';
import {formatRelative, taskKey}              from '../lib/runs';
import {useTaskActions}                       from '../lib/task-actions';
import {useAppDispatch, useAppSelector}       from '../store/hooks';
import {selectRunsByTask}                     from '../store/slices/historySlice';
import {selectDeclaredTasks}                  from '../store/slices/tasksSlice';
import {selectPaletteOpen, setPaletteOpen}    from '../store/slices/uiSlice';

import {InfinityIcon, SearchIcon}             from './icons';
import {StatusDot}                            from './status';
import {HighlightedText, Kbd}                 from './ui';

interface Entry {
  task: DeclaredTaskInfo;
  match: FuzzyMatch | null;
}

const MAX_RESULTS = 50;

/** Splits the ranges of a match on `workspace:task` between its two parts. */
export function splitRanges(ranges: ReadonlyArray<readonly [number, number]>, workspaceLength: number) {
  const workspace: Array<[number, number]> = [];
  const task: Array<[number, number]> = [];
  const offset = workspaceLength + 1;

  for (const [start, end] of ranges) {
    if (start < workspaceLength)
      workspace.push([start, Math.min(end, workspaceLength)]);
    if (end > offset) {
      task.push([Math.max(start, offset) - offset, end - offset]);
    }
  }

  return {workspace, task};
}

function PaletteDialog() {
  const dispatch = useAppDispatch();
  const navigate = useNavigate();
  const tasks = useAppSelector(selectDeclaredTasks);
  const runsByTask = useAppSelector(selectRunsByTask);
  const {run} = useTaskActions();
  const now = useNow(10_000);

  const [query, setQuery] = useState(``);
  const [selected, setSelected] = useState(0);
  const listRef = useRef<HTMLUListElement>(null);

  const close = () => dispatch(setPaletteOpen(false));

  const entries = useMemo(() => {
    const needle = query.trim();
    const result: Array<Entry> = [];

    for (const task of tasks) {
      if (needle === ``) {
        result.push({task, match: null});
      } else {
        const match = fuzzyMatch(needle, taskKey(task.workspace, task.taskName));
        if (match) {
          result.push({task, match});
        }
      }
    }

    if (needle === ``) {
      // The tasks that ran last come first.
      const lastRun = (task: DeclaredTaskInfo) => runsByTask.get(taskKey(task.workspace, task.taskName))?.[0]?.createdAt ?? 0;
      result.sort((a, b) => lastRun(b.task) - lastRun(a.task));
    } else {
      result.sort((a, b) => (b.match?.score ?? 0) - (a.match?.score ?? 0));
    }

    return result.slice(0, MAX_RESULTS);
  }, [tasks, query, runsByTask]);

  useEffect(() => {
    setSelected(0);
  }, [query]);

  useEffect(() => {
    listRef.current?.querySelector(`[data-selected="true"]`)?.scrollIntoView({block: `nearest`});
  }, [selected]);

  const activate = (entry: Entry | undefined, {runIt}: {runIt: boolean}) => {
    if (!entry)
      return;

    close();

    if (runIt) {
      void run(entry.task);
    } else {
      void navigate({to: `/tasks`, search: {task: taskKey(entry.task.workspace, entry.task.taskName)}});
    }
  };

  const onKeyDown = (event: React.KeyboardEvent) => {
    switch (event.key) {
      case `ArrowDown`:
        event.preventDefault();
        setSelected(index => Math.min(entries.length - 1, index + 1));
        break;
      case `ArrowUp`:
        event.preventDefault();
        setSelected(index => Math.max(0, index - 1));
        break;
      case `Enter`:
        event.preventDefault();
        activate(entries[selected], {runIt: !event.shiftKey});
        break;
      case `Escape`:
        event.preventDefault();
        close();
        break;
    }
  };

  return (
    <div className={`fixed inset-0 z-50 flex items-start justify-center px-4 pt-[12vh]`} onKeyDown={onKeyDown}>
      <div className={`absolute inset-0 animate-fade-in bg-[var(--backdrop)] backdrop-blur-sm`} onClick={close} />

      <div role={`dialog`} aria-modal={true} aria-label={`Run a task`} className={`glass relative flex max-h-[min(560px,70vh)] w-full max-w-xl animate-pop-in flex-col overflow-hidden rounded-2xl bg-card-solid/95 shadow-[0_30px_80px_-20px_var(--shadow)]`}>
        <div className={`flex items-center gap-3 border-b border-line px-4`}>
          <SearchIcon className={`text-fg-mute`} />
          <input
            autoFocus={true}
            value={query}
            onChange={event => setQuery(event.target.value)}
            placeholder={`Run a task…`}
            spellCheck={false}
            className={`h-13 flex-1 bg-transparent text-[15px] text-fg outline-none placeholder:text-fg-mute`}
            aria-controls={`palette-results`}
            aria-activedescendant={entries[selected] ? `palette-${selected}` : undefined}
          />
          <Kbd>esc</Kbd>
        </div>

        <ul id={`palette-results`} ref={listRef} role={`listbox`} className={`min-h-0 flex-1 overflow-y-auto p-1.5`}>
          {entries.length === 0 && (
            <li className={`px-3 py-8 text-center text-[13.5px] text-fg-mute`}>
              {tasks.length === 0 ? `No task declared in this project.` : `No task matches “${query}”.`}
            </li>
          )}

          {entries.map((entry, index) => {
            const key = taskKey(entry.task.workspace, entry.task.taskName);
            const latest = runsByTask.get(key)?.[0];
            const ranges = splitRanges(entry.match?.ranges ?? [], entry.task.workspace.length);
            const isSelected = index === selected;

            return (
              <li
                key={key}
                id={`palette-${index}`}
                role={`option`}
                aria-selected={isSelected}
                data-selected={isSelected}
                onMouseMove={() => setSelected(index)}
                onClick={event => activate(entry, {runIt: !event.shiftKey})}
                className={`flex cursor-pointer items-center gap-3 rounded-lg px-3 py-2 ${isSelected ? `bg-selected` : ``}`}
              >
                <StatusDot status={latest?.status ?? `idle`} />
                <span className={`min-w-0 flex-1 truncate font-mono text-[13px]`}>
                  <span className={`text-fg-mute`}><HighlightedText text={entry.task.workspace} ranges={ranges.workspace} /></span>
                  <span className={`text-fg-mute`}>:</span>
                  <span className={`text-fg`}><HighlightedText text={entry.task.taskName} ranges={ranges.task} /></span>
                </span>
                {entry.task.isPersistent && (
                  <span className={`inline-flex items-center gap-1 font-mono text-[10.5px] text-fg-mute`} title={`Persistent task`}>
                    <InfinityIcon size={13} />
                  </span>
                )}
                {latest && <span className={`font-mono text-[11px] text-fg-mute`}>{formatRelative(latest.createdAt, now)}</span>}
              </li>
            );
          })}
        </ul>

        <div className={`flex items-center gap-4 border-t border-line px-4 py-2.5 text-[11.5px] text-fg-mute`}>
          <span className={`flex items-center gap-1.5`}><Kbd>↵</Kbd> run</span>
          <span className={`flex items-center gap-1.5`}><Kbd>⇧ ↵</Kbd> open without running</span>
          <span className={`flex items-center gap-1.5`}><Kbd>↑↓</Kbd> move</span>
        </div>
      </div>
    </div>
  );
}

export function CommandPalette() {
  const open = useAppSelector(selectPaletteOpen);
  return open ? <PaletteDialog /> : null;
}
