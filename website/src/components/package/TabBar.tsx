import {PackageLink} from './router';
import type {Tab}    from './types';

export function TabBar({active, tabs}: {
  active: Tab;
  tabs: Array<{key: Tab, label: string, to: string, count?: number}>;
}) {
  return (
    <nav className={`flex items-end gap-0.5 border-b border-[var(--line)] mt-7 mb-6 overflow-x-auto`} aria-label={`Package views`}>
      {tabs.map(t => (
        <PackageLink
          key={t.key}
          to={t.to}
          aria-current={active === t.key ? `page` : undefined}
          className={`inline-flex items-center gap-2 py-3 px-4 max-sm:px-2.5 font-sans text-sm font-medium no-underline border-b-2 -mb-px transition-colors whitespace-nowrap ${
            active === t.key
              ? `text-[var(--fg)] border-b-[var(--accent)]`
              : `text-[var(--fg-mute)] border-b-transparent hover:text-[var(--fg-dim)]`
          }`}
        >
          {t.label}
          {t.count !== undefined && (
            <span className={`mono text-[10.5px] font-normal py-0 px-1.5 rounded ${
              active === t.key
                ? `text-[var(--accent)] bg-[var(--accent-soft)]`
                : `text-[var(--fg-mute)] bg-[color-mix(in_oklch,var(--fg)_5%,transparent)]`
            }`}>{t.count.toLocaleString(`en-US`)}</span>
          )}
        </PackageLink>
      ))}
    </nav>
  );
}
