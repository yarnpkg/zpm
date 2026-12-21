import {Link, Outlet}                                                             from '@tanstack/react-router';
import {useEffect, useState}                                                      from 'react';

import {useDaemon}                                                                from '../lib/daemon-context';
import {isEditableTarget, isMac}                                                  from '../lib/hooks';
import {formatVersion}                                                            from '../lib/runs';
import {toggleTheme, useTheme}                                                    from '../lib/theme';
import {useAppDispatch, useAppSelector}                                           from '../store/hooks';
import {selectConnectionError, selectConnectionStatus}                            from '../store/slices/connectionSlice';
import {selectActiveRuns}                                                         from '../store/slices/historySlice';
import {selectMeta}                                                               from '../store/slices/metaSlice';
import {dismissToast, selectToasts, setPaletteOpen}                               from '../store/slices/uiSlice';

import {CommandPalette}                                                           from './command-palette';
import {AlertIcon, CloseIcon, MoonIcon, PowerIcon, SearchIcon, SunIcon, YarnLogo} from './icons';
import {Starfield}                                                                from './starfield';
import {Button, IconButton, Kbd}                                                  from './ui';

const NAV_ITEMS = [
  {to: `/`, label: `Overview`},
  {to: `/tasks`, label: `Tasks`},
  {to: `/history`, label: `History`},
] as const;

export function projectName(cwd: string | undefined): string {
  if (!cwd)
    return `project`;

  const parts = cwd.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? cwd;
}

function ConnectionPill() {
  const status = useAppSelector(selectConnectionStatus);
  const meta = useAppSelector(selectMeta);

  const styles = {
    connected: {dot: `bg-success text-success animate-pulse-dot`, label: meta ? `v${formatVersion(meta.version)}` : `Connected`},
    connecting: {dot: `bg-warning text-warning animate-pulse-dot`, label: `Connecting…`},
    disconnected: {dot: `bg-danger text-danger`, label: `Offline`},
    rejected: {dot: `bg-danger text-danger`, label: `Rejected`},
  }[status];

  return (
    <div
      className={`hidden items-center gap-2 rounded-full border border-line-strong py-1 pr-3 pl-1 text-[11.5px] text-fg-mute md:inline-flex`}
      title={meta ? `Daemon of ${meta.cwd}` : undefined}
    >
      <span className={`rounded-full bg-field px-2 py-0.5 font-mono text-[10px] tracking-[0.08em] text-fg-dim uppercase`}>daemon</span>
      <span className={`inline-block size-1.5 rounded-full ${styles.dot}`} />
      <span className={`font-mono text-fg`}>{styles.label}</span>
    </div>
  );
}

function ConnectionBanner() {
  const status = useAppSelector(selectConnectionStatus);
  const error = useAppSelector(selectConnectionError);

  if (status === `connected` || status === `connecting`)
    return null;

  const rejected = status === `rejected`;

  return (
    <div className={`relative z-10 mx-auto mt-4 w-full max-w-[1400px] shrink-0 px-4 md:px-7`}>
      <div className={`flex items-start gap-3 rounded-xl border border-l-[3px] px-4 py-3 text-[13.5px] backdrop-blur-md ${rejected ? `border-[var(--adm-danger-border)] bg-[var(--adm-danger-bg)]` : `border-[var(--adm-warn-border)] bg-[var(--adm-warn-bg)]`}`}>
        <AlertIcon className={`mt-0.5 ${rejected ? `text-[var(--adm-danger-fg)]` : `text-[var(--adm-warn-fg)]`}`} />
        <div className={`min-w-0 flex-1`}>
          <p className={`font-medium ${rejected ? `text-[var(--adm-danger-fg)]` : `text-[var(--adm-warn-fg)]`}`}>
            {rejected ? `The daemon refused the connection` : `The daemon isn't reachable`}
          </p>
          <p className={`mt-0.5 text-fg-dim`}>
            {rejected
              ? <>{error ?? `Invalid token.`} Open the panel again with <code className={`font-mono text-fg`}>yarn daemon</code>.</>
              : <>Trying again every few seconds. Start it with <code className={`font-mono text-fg`}>yarn daemon</code> if it stopped.</>}
          </p>
        </div>
      </div>
    </div>
  );
}

function Toasts() {
  const toasts = useAppSelector(selectToasts);
  const dispatch = useAppDispatch();

  useEffect(() => {
    if (toasts.length === 0)
      return undefined;

    const timers = toasts.map(toast => window.setTimeout(() => dispatch(dismissToast(toast.id)), 6000));
    return () => timers.forEach(timer => window.clearTimeout(timer));
  }, [toasts, dispatch]);

  return (
    <div className={`pointer-events-none fixed right-4 bottom-4 z-50 flex w-[min(380px,calc(100vw-32px))] flex-col gap-2`}>
      {toasts.map(toast => {
        const tone = {
          info: `border-l-[var(--adm-note-border)] text-[var(--adm-note-fg)]`,
          success: `border-l-[var(--adm-tip-border)] text-[var(--adm-tip-fg)]`,
          danger: `border-l-[var(--adm-danger-border)] text-[var(--adm-danger-fg)]`,
        }[toast.tone];

        return (
          <div
            key={toast.id}
            role={`status`}
            className={`glass pointer-events-auto flex animate-pop-in items-start gap-3 rounded-xl border-l-[3px] bg-card-solid/90 px-4 py-3 shadow-[0_16px_40px_-16px_var(--shadow)] ${tone}`}
          >
            <div className={`min-w-0 flex-1`}>
              <p className={`text-[13.5px] font-medium`}>{toast.title}</p>
              {toast.message && <p className={`mt-0.5 text-[12.5px] break-words whitespace-pre-wrap text-fg-dim`}>{toast.message}</p>}
            </div>
            <button
              type={`button`}
              aria-label={`Dismiss`}
              onClick={() => dispatch(dismissToast(toast.id))}
              className={`-mr-1 cursor-pointer rounded-md p-1 text-fg-mute hover:bg-hover hover:text-fg`}
            >
              <CloseIcon size={12} />
            </button>
          </div>
        );
      })}
    </div>
  );
}

function StopDaemonDialog({onClose}: {onClose: () => void}) {
  const daemon = useDaemon();
  const activeRuns = useAppSelector(selectActiveRuns);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === `Escape`) {
        onClose();
      }
    };

    window.addEventListener(`keydown`, onKeyDown);
    return () => window.removeEventListener(`keydown`, onKeyDown);
  }, [onClose]);

  return (
    <div className={`fixed inset-0 z-50 flex items-start justify-center px-4 pt-[18vh]`}>
      <div className={`absolute inset-0 animate-fade-in bg-[var(--backdrop)] backdrop-blur-sm`} onClick={onClose} />
      <div role={`dialog`} aria-modal={true} aria-labelledby={`stop-daemon-title`} className={`glass relative w-full max-w-md animate-pop-in rounded-2xl bg-card-solid/95 p-6 shadow-[0_30px_80px_-20px_var(--shadow)]`}>
        <div className={`mb-4 inline-flex size-10 items-center justify-center rounded-xl border border-danger/40 bg-danger-soft text-danger`}>
          <PowerIcon />
        </div>
        <h2 id={`stop-daemon-title`} className={`text-lg font-medium tracking-[-0.01em]`}>Stop the daemon?</h2>
        <p className={`mt-2 text-[14px] leading-relaxed text-fg-dim`}>
          {activeRuns.length > 0
            ? <>The <strong className={`text-fg`}>{activeRuns.length} task{activeRuns.length === 1 ? `` : `s`}</strong> still running will be stopped. </>
            : null}
          The next <code className={`font-mono text-[13px] text-fg`}>yarn tasks</code> command starts it again.
        </p>
        <div className={`mt-6 flex justify-end gap-2`}>
          <Button variant={`ghost`} onClick={onClose}>Cancel</Button>
          <Button
            variant={`danger`}
            autoFocus={true}
            onClick={() => {
              void daemon?.shutdown().catch(() => {});
              onClose();
            }}
          >
            <PowerIcon size={14} />
            Stop daemon
          </Button>
        </div>
      </div>
    </div>
  );
}

export function AppShell() {
  const dispatch = useAppDispatch();
  const theme = useTheme();
  const status = useAppSelector(selectConnectionStatus);
  const meta = useAppSelector(selectMeta);
  const activeRuns = useAppSelector(selectActiveRuns);
  const [confirmStop, setConfirmStop] = useState(false);

  useEffect(() => {
    document.title = meta ? `${projectName(meta.cwd)} · Yarn` : `Yarn`;
  }, [meta]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === `k`) {
        event.preventDefault();
        dispatch(setPaletteOpen(true));
      } else if (event.key === `/` && !isEditableTarget(event.target) && !document.querySelector(`[data-task-filter]`)) {
        event.preventDefault();
        dispatch(setPaletteOpen(true));
      }
    };

    window.addEventListener(`keydown`, onKeyDown, true);
    return () => window.removeEventListener(`keydown`, onKeyDown, true);
  }, [dispatch]);

  return (
    <div className={`relative flex h-dvh flex-col overflow-hidden`}>
      <div className={`sky fixed inset-0 z-0`} />
      <Starfield />
      <div className={`pointer-events-none fixed inset-0 z-[2] bg-[var(--overlay)]`} />

      <nav className={`relative z-20 shrink-0 border-b border-line bg-[color-mix(in_oklab,var(--bg-0)_55%,transparent)] backdrop-blur-xl backdrop-saturate-150`}>
        <div className={`mx-auto flex max-w-[1400px] items-center gap-3 px-4 py-3.5 md:gap-5 md:px-7`}>
          <Link to={`/`} className={`flex items-center gap-2.5 text-[17px] font-semibold tracking-[-0.01em] text-fg no-underline`}>
            <YarnLogo size={20} />
            <span className={`hidden sm:inline`}>yarn</span>
          </Link>

          {meta && (
            <span className={`hidden items-center gap-2 text-[13px] text-fg-mute lg:flex`}>
              <span className={`text-line-strong`}>/</span>
              <span className={`max-w-[220px] truncate font-mono text-fg-dim`} title={meta.cwd}>{projectName(meta.cwd)}</span>
            </span>
          )}

          <div className={`flex min-w-0 gap-0.5 text-sm sm:ml-1 sm:gap-1`}>
            {NAV_ITEMS.map(item => (
              <Link
                key={item.to}
                to={item.to}
                activeOptions={{exact: item.to === `/`}}
                className={`relative inline-flex items-center rounded-lg px-2 py-1.5 whitespace-nowrap text-fg-dim no-underline transition-colors hover:text-fg sm:px-2.5`}
                activeProps={{className: `!text-fg font-medium bg-hover`}}
              >
                {item.label}
                {item.to === `/tasks` && activeRuns.length > 0 && (
                  <span className={`ml-1.5 inline-flex min-w-[18px] items-center justify-center rounded-full bg-accent-soft px-1.5 font-mono text-[10px] leading-[16px] text-accent`}>
                    {activeRuns.length}
                  </span>
                )}
              </Link>
            ))}
          </div>

          <div className={`flex-1`} />

          <div className={`flex shrink-0 items-center gap-2 sm:gap-2.5`}>
            <button
              type={`button`}
              onClick={() => dispatch(setPaletteOpen(true))}
              disabled={status !== `connected`}
              className={`hidden min-w-[200px] cursor-pointer items-center gap-2 rounded-[10px] border border-line-strong bg-field py-1.5 pr-2 pl-3 text-[13px] text-fg-mute transition-colors hover:border-accent-line hover:bg-hover disabled:cursor-not-allowed disabled:opacity-50 sm:inline-flex`}
            >
              <SearchIcon size={13} />
              <span className={`flex-1 text-left`}>Run a task…</span>
              <Kbd>{isMac ? `⌘K` : `Ctrl K`}</Kbd>
            </button>

            <ConnectionPill />

            <IconButton label={theme === `dark` ? `Switch to the light theme` : `Switch to the dark theme`} onClick={toggleTheme}>
              {theme === `dark` ? <MoonIcon /> : <SunIcon />}
            </IconButton>

            <IconButton
              label={`Stop the daemon`}
              onClick={() => setConfirmStop(true)}
              disabled={status !== `connected`}
              className={`hover:!border-danger/60 hover:!text-danger`}
            >
              <PowerIcon />
            </IconButton>
          </div>
        </div>
      </nav>

      <main id={`main`} className={`relative z-[3] flex min-h-0 flex-1 flex-col overflow-y-auto`}>
        <ConnectionBanner />
        <Outlet />
      </main>

      <CommandPalette />
      <Toasts />
      {confirmStop && <StopDaemonDialog onClose={() => setConfirmStop(false)} />}
    </div>
  );
}
