import {Link}                                                                                                                 from '@tanstack/react-router';
import {useMemo, useState}                                                                                                    from 'react';

import {HistoryIcon, InfinityIcon, SearchIcon}                                                                                from '../components/icons';
import {StatusDot, StatusPill}                                                                                                from '../components/status';
import {Card, EmptyState, SegmentedControl, Spinner}                                                                          from '../components/ui';
import {fuzzyMatch}                                                                                                           from '../lib/fuzzy-match';
import {useNow}                                                                                                               from '../lib/hooks';
import {formatClock, formatDay, formatDuration, isActiveStatus, PERSISTENT_CONTEXT_ID, runDuration, shortContextId, type Run} from '../lib/runs';
import {useAppSelector}                                                                                                       from '../store/hooks';
import {selectIsConnected}                                                                                                    from '../store/slices/connectionSlice';
import {selectHistoryLoaded, selectRuns}                                                                                      from '../store/slices/historySlice';

type Outcome = `all` | `active` | `succeeded` | `failed` | `cancelled`;

function matchesOutcome(run: Run, outcome: Outcome): boolean {
  switch (outcome) {
    case `all`: return true;
    case `active`: return isActiveStatus(run.status);
    case `succeeded`: return run.status === `succeeded`;
    case `failed`: return run.status === `failed`;
    case `cancelled`: return run.status === `cancelled`;
    default: throw new Error(`Unknown outcome: ${outcome satisfies never}`);
  }
}

function DurationBar({run, max, now}: {run: Run, max: number, now: number}) {
  const duration = runDuration(run, now) ?? 0;
  const ratio = max > 0 ? Math.max(0.02, Math.min(1, duration / max)) : 0;

  const tone = {
    queued: `bg-fg-mute/40`,
    running: `bg-accent`,
    [`warming-up`]: `bg-warning`,
    live: `bg-success`,
    succeeded: `bg-success/70`,
    failed: `bg-danger/80`,
    cancelled: `bg-fg-mute/50`,
  }[run.status];

  return (
    <div className={`hidden h-1 w-28 overflow-hidden rounded-full bg-line md:block`} aria-hidden={true}>
      <div className={`h-full rounded-full ${tone} ${isActiveStatus(run.status) ? `animate-pulse` : ``}`} style={{width: `${ratio * 100}%`}} />
    </div>
  );
}

export function HistoryRoute() {
  const isConnected = useAppSelector(selectIsConnected);
  const loaded = useAppSelector(selectHistoryLoaded);
  const runs = useAppSelector(selectRuns);

  const [outcome, setOutcome] = useState<Outcome>(`all`);
  const [query, setQuery] = useState(``);

  const anyActive = runs.some(run => isActiveStatus(run.status));
  const now = useNow(1000, anyActive);

  const counts = useMemo(() => ({
    all: runs.length,
    active: runs.filter(run => isActiveStatus(run.status)).length,
    succeeded: runs.filter(run => run.status === `succeeded`).length,
    failed: runs.filter(run => run.status === `failed`).length,
    cancelled: runs.filter(run => run.status === `cancelled`).length,
  }), [runs]);

  const filtered = useMemo(() => {
    const needle = query.trim();
    return runs.filter(run => matchesOutcome(run, outcome) && (needle === `` || fuzzyMatch(needle, run.taskKey) !== null));
  }, [runs, outcome, query]);

  const maxDuration = useMemo(() => Math.max(0, ...filtered.map(run => runDuration(run, now) ?? 0)), [filtered, now]);

  const days = useMemo(() => {
    const groups: Array<{day: string, runs: Array<Run>}> = [];
    for (const run of filtered) {
      const day = formatDay(run.createdAt, now);
      const last = groups[groups.length - 1];
      if (last && last.day === day) {
        last.runs.push(run);
      } else {
        groups.push({day, runs: [run]});
      }
    }
    return groups;
  }, [filtered, now]);

  // Runs of the same `yarn tasks run` share a context; showing how many of
  // them there are helps telling the commands apart.
  const contextSizes = useMemo(() => {
    const sizes = new Map<string, number>();
    for (const run of runs)
      sizes.set(run.contextId, (sizes.get(run.contextId) ?? 0) + 1);
    return sizes;
  }, [runs]);

  return (
    <div className={`mx-auto w-full max-w-[1400px] px-4 pt-10 pb-16 md:px-7`}>
      <header className={`mb-8 grid grid-cols-1 gap-4 md:grid-cols-[1fr_2fr] md:gap-[60px]`}>
        <div>
          <div className={`eyebrow text-xs tracking-[0.1em]`}>History</div>
          <h1 className={`mt-3 text-[clamp(30px,4vw,44px)] leading-[1.05] font-medium tracking-[-0.025em]`}>Task runs</h1>
        </div>
        <p className={`mt-auto max-w-[560px] text-[15px] leading-[1.55] text-fg-dim text-pretty`}>
          Every run the daemon remembers, whether it was started from this panel, from the terminal UI, or by <code className={`font-mono text-[13.5px] text-fg`}>yarn tasks run</code>. The daemon keeps the last thousand events.
        </p>
      </header>

      <div className={`mb-4 flex flex-wrap items-center gap-3`}>
        <SegmentedControl<Outcome>
          value={outcome}
          onChange={setOutcome}
          options={[
            {value: `all`, label: `All`, count: counts.all},
            {value: `active`, label: `Running`, count: counts.active},
            {value: `succeeded`, label: `Succeeded`, count: counts.succeeded},
            {value: `failed`, label: `Failed`, count: counts.failed},
            {value: `cancelled`, label: `Cancelled`, count: counts.cancelled},
          ]}
        />
        <div className={`flex-1`} />
        <label className={`flex h-9 w-full items-center gap-2 rounded-[10px] border border-line-strong bg-field px-3 transition-colors focus-within:border-accent-line sm:w-64`}>
          <SearchIcon size={13} className={`text-fg-mute`} />
          <input
            value={query}
            onChange={event => setQuery(event.target.value)}
            placeholder={`Filter by task`}
            spellCheck={false}
            className={`min-w-0 flex-1 bg-transparent font-mono text-[12.5px] text-fg outline-none placeholder:font-sans placeholder:text-fg-mute`}
          />
        </label>
      </div>

      <Card className={`overflow-clip`}>
        {!isConnected ? (
          <EmptyState title={`Waiting for the daemon…`} />
        ) : !loaded ? (
          <div className={`flex justify-center py-12 text-fg-mute`}><Spinner /></div>
        ) : filtered.length === 0 ? (
          <EmptyState icon={<HistoryIcon />} title={runs.length === 0 ? `No run recorded yet` : `No run matches`}>
            {runs.length === 0 ? `Runs show up here as soon as tasks start.` : `Try another filter.`}
          </EmptyState>
        ) : (
          <>
            <div className={`hidden grid-cols-[minmax(0,1fr)_110px_190px_80px_110px] items-center gap-4 border-b border-line px-5 py-2.5 md:grid`}>
              <span className={`eyebrow`}>Task</span>
              <span className={`eyebrow`}>Context</span>
              <span className={`eyebrow`}>Duration</span>
              <span className={`eyebrow text-right`}>Started</span>
              <span className={`eyebrow text-right`}>Status</span>
            </div>
            {days.map(group => (
              <section key={group.day}>
                <div className={`sticky top-0 z-[1] border-b border-line bg-[color-mix(in_oklab,var(--card-solid)_80%,transparent)] px-5 py-2 font-mono text-[11px] tracking-[0.06em] text-fg-mute backdrop-blur-md`}>
                  {group.day}
                </div>
                <ul className={`divide-y divide-line`}>
                  {group.runs.map(run => (
                    <li key={run.id}>
                      <Link
                        to={`/tasks`}
                        search={{task: run.taskKey, run: run.id}}
                        className={`grid grid-cols-[minmax(0,1fr)_auto] items-center gap-4 px-5 py-2.5 no-underline transition-colors hover:bg-hover md:grid-cols-[minmax(0,1fr)_110px_190px_80px_110px]`}
                      >
                        <span className={`flex min-w-0 items-center gap-3`}>
                          <StatusDot status={run.status} />
                          <span className={`min-w-0 truncate font-mono text-[13px]`}>
                            <span className={`text-fg-mute`}>{run.workspace}:</span>
                            <span className={`text-fg`}>{run.taskName}</span>
                          </span>
                          {run.contextId === PERSISTENT_CONTEXT_ID && <InfinityIcon size={13} className={`shrink-0 text-fg-mute`} />}
                        </span>
                        <span className={`hidden font-mono text-[11.5px] text-fg-mute md:block`} title={run.contextId}>
                          {shortContextId(run.contextId)}
                          {(contextSizes.get(run.contextId) ?? 0) > 1 && run.contextId !== PERSISTENT_CONTEXT_ID && (
                            <span className={`ml-1.5 text-fg-mute/70`}>+{(contextSizes.get(run.contextId) ?? 1) - 1}</span>
                          )}
                        </span>
                        <span className={`hidden items-center gap-3 md:flex`}>
                          <span className={`w-14 font-mono text-[11.5px] text-fg-dim tabular-nums`}>{formatDuration(runDuration(run, now))}</span>
                          <DurationBar run={run} max={maxDuration} now={now} />
                        </span>
                        <span className={`hidden text-right font-mono text-[11.5px] text-fg-mute tabular-nums md:block`}>{formatClock(run.startedAt ?? run.createdAt)}</span>
                        <span className={`flex justify-end`}><StatusPill status={run.status} run={run} compact={true} /></span>
                      </Link>
                    </li>
                  ))}
                </ul>
              </section>
            ))}
          </>
        )}
      </Card>
    </div>
  );
}
