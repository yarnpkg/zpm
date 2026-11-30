import {forwardRef} from 'react';

type ButtonVariant = `primary` | `secondary` | `ghost` | `danger`;

const BUTTON_VARIANTS: Record<ButtonVariant, string> = {
  primary: `border-transparent bg-accent text-accent-ink hover:bg-accent-strong shadow-[0_6px_24px_-10px_var(--accent)]`,
  secondary: `border-line-strong bg-field text-fg hover:border-fg-dim/60 hover:bg-hover`,
  ghost: `border-transparent bg-transparent text-fg-dim hover:text-fg hover:bg-hover`,
  danger: `border-danger/40 bg-danger-soft text-danger hover:border-danger/70`,
};

export const Button = forwardRef<HTMLButtonElement, React.ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: ButtonVariant;
  size?: `sm` | `md`;
}>(({variant = `secondary`, size = `md`, className, type = `button`, ...props}, ref) => {
  const sizing = size === `sm`
    ? `h-7 gap-1.5 rounded-lg px-2.5 text-[12.5px]`
    : `h-9 gap-2 rounded-[10px] px-3.5 text-[13.5px]`;

  return (
    <button
      ref={ref}
      type={type}
      className={`inline-flex shrink-0 cursor-pointer items-center justify-center border font-medium whitespace-nowrap transition-colors disabled:cursor-not-allowed disabled:opacity-45 ${sizing} ${BUTTON_VARIANTS[variant]} ${className ?? ``}`}
      {...props}
    />
  );
});

export function IconButton({label, className, children, active, ...props}: React.ButtonHTMLAttributes<HTMLButtonElement> & {label: string, active?: boolean}) {
  return (
    <button
      type={`button`}
      aria-label={label}
      title={label}
      className={`inline-flex size-9 shrink-0 cursor-pointer items-center justify-center rounded-[10px] border transition-all disabled:cursor-not-allowed disabled:opacity-40 ${active ? `border-accent-line bg-accent-soft text-accent` : `border-line-strong bg-transparent text-fg-dim hover:border-fg-dim hover:text-fg`} ${className ?? ``}`}
      {...props}
    >
      {children}
    </button>
  );
}

export function Kbd({children, className}: {children: React.ReactNode, className?: string}) {
  return (
    <kbd className={`inline-flex min-w-[18px] items-center justify-center rounded-[5px] border border-line-strong bg-field px-1.5 py-px font-mono text-[10.5px] tracking-[0.02em] text-fg-mute ${className ?? ``}`}>
      {children}
    </kbd>
  );
}

export function Card({className, children, ...props}: React.HTMLAttributes<HTMLDivElement>) {
  return (
    <div className={`glass rounded-2xl ${className ?? ``}`} {...props}>
      {children}
    </div>
  );
}

export function CardHeader({label, title, actions}: {label?: string, title: React.ReactNode, actions?: React.ReactNode}) {
  return (
    <div className={`flex items-center gap-3 border-b border-line px-5 py-3.5`}>
      <div className={`min-w-0 flex-1`}>
        {label && <div className={`eyebrow mb-0.5`}>{label}</div>}
        <h2 className={`truncate text-[15px] font-medium tracking-[-0.01em] text-fg`}>{title}</h2>
      </div>
      {actions}
    </div>
  );
}

export function EmptyState({icon, title, children, className}: {icon?: React.ReactNode, title: string, children?: React.ReactNode, className?: string}) {
  return (
    <div className={`flex flex-col items-center justify-center px-6 py-10 text-center ${className ?? ``}`}>
      {icon && (
        <div className={`mb-4 inline-flex size-11 items-center justify-center rounded-xl border border-line-strong text-accent`}>
          {icon}
        </div>
      )}
      <p className={`text-[15px] font-medium text-fg`}>{title}</p>
      {children && <div className={`mt-1.5 max-w-sm text-[13.5px] leading-relaxed text-fg-dim text-pretty`}>{children}</div>}
    </div>
  );
}

export function Spinner({className}: {className?: string}) {
  return (
    <span
      aria-hidden={true}
      className={`inline-block size-3.5 animate-spin rounded-full border-[1.5px] border-current border-t-transparent ${className ?? ``}`}
    />
  );
}

export function SegmentedControl<T extends string>({value, options, onChange, className}: {
  value: T;
  options: ReadonlyArray<{value: T, label: React.ReactNode, count?: number}>;
  onChange: (value: T) => void;
  className?: string;
}) {
  return (
    <div role={`tablist`} className={`inline-flex max-w-full items-center gap-0.5 overflow-x-auto rounded-[10px] border border-line bg-field p-0.5 ${className ?? ``}`}>
      {options.map(option => {
        const selected = option.value === value;
        return (
          <button
            key={option.value}
            type={`button`}
            role={`tab`}
            aria-selected={selected}
            onClick={() => onChange(option.value)}
            className={`inline-flex h-7 shrink-0 cursor-pointer items-center gap-1.5 rounded-lg px-2.5 text-[12.5px] whitespace-nowrap transition-colors ${selected ? `bg-selected text-fg` : `text-fg-mute hover:text-fg`}`}
          >
            {option.label}
            {option.count !== undefined && (
              <span className={`font-mono text-[10.5px] ${selected ? `text-accent` : `text-fg-mute`}`}>{option.count}</span>
            )}
          </button>
        );
      })}
    </div>
  );
}

export function HighlightedText({text, ranges}: {text: string, ranges: ReadonlyArray<readonly [number, number]>}) {
  if (ranges.length === 0)
    return <>{text}</>;

  const parts: Array<React.ReactNode> = [];
  let last = 0;

  for (const [start, end] of ranges) {
    if (start > last)
      parts.push(text.slice(last, start));

    parts.push(
      <mark key={start} className={`rounded-[3px] bg-accent-soft font-semibold text-accent`}>
        {text.slice(start, end)}
      </mark>,
    );

    last = end;
  }

  if (last < text.length)
    parts.push(text.slice(last));

  return <>{parts}</>;
}
