import type {Run, RunStatus} from '../lib/runs';

export type TaskStatus = RunStatus | `idle`;

interface StatusStyle {
  label: string;
  /** Color of the dot (`text-*`, the dot uses `bg-current`). */
  tone: string;
  /** Pill colors. */
  pill: string;
  pulse: boolean;
}

const STYLES: Record<TaskStatus, StatusStyle> = {
  idle: {label: `Idle`, tone: `text-fg-mute/60`, pill: `border-line text-fg-mute bg-field`, pulse: false},
  queued: {label: `Queued`, tone: `text-fg-mute`, pill: `border-line-strong text-fg-dim bg-field`, pulse: true},
  running: {label: `Running`, tone: `text-accent`, pill: `border-accent-line text-accent bg-accent-soft`, pulse: true},
  [`warming-up`]: {label: `Warming up`, tone: `text-warning`, pill: `border-warning/40 text-warning bg-warning-soft`, pulse: true},
  live: {label: `Live`, tone: `text-success`, pill: `border-success/40 text-success bg-success-soft`, pulse: true},
  succeeded: {label: `Succeeded`, tone: `text-success`, pill: `border-success/35 text-success bg-success-soft`, pulse: false},
  failed: {label: `Failed`, tone: `text-danger`, pill: `border-danger/40 text-danger bg-danger-soft`, pulse: false},
  cancelled: {label: `Cancelled`, tone: `text-fg-mute`, pill: `border-line-strong text-fg-mute bg-field`, pulse: false},
};

export function statusStyle(status: TaskStatus): StatusStyle {
  return STYLES[status];
}

export function StatusDot({status, className}: {status: TaskStatus, className?: string}) {
  const style = STYLES[status];

  return (
    <span
      aria-hidden={true}
      className={`inline-block size-2 shrink-0 rounded-full ${style.tone} ${status === `idle` ? `border border-current` : `bg-current`} ${style.pulse ? `animate-pulse-dot` : ``} ${className ?? ``}`}
    />
  );
}

export function StatusPill({status, run, compact}: {status: TaskStatus, run?: Run | null, compact?: boolean}) {
  const style = STYLES[status];

  let detail: string | null = null;
  if (!compact && run?.status === `failed`) {
    if (run.signal !== null) {
      detail = `signal ${run.signal}`;
    } else if (run.exitCode !== null) {
      detail = `exit ${run.exitCode}`;
    }
  }

  return (
    <span className={`inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 font-mono text-[10.5px] leading-[1.4] tracking-[0.04em] whitespace-nowrap ${style.pill}`}>
      <span className={`inline-block size-1.5 rounded-full bg-current ${style.pulse ? `animate-pulse-dot` : ``}`} />
      {style.label}
      {detail && <span className={`opacity-70`}>· {detail}</span>}
    </span>
  );
}
