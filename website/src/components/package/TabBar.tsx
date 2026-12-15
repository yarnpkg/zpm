import {PackageLink} from './router';
import type {Tab}    from './types';

export function TabBar({active, tabs}: {
  active: Tab;
  tabs: Array<{key: Tab, label: string, to: string, count?: number}>;
}) {
  return (
    <nav className={`flex items-end gap-0.5 max-sm:gap-0 border-b border-[var(--line)] mt-7 mb-6 overflow-x-auto [scrollbar-width:none]`} aria-label={`Package views`}>
      {tabs.map(t => (
        <PackageLink
          key={t.key}
          to={t.to}
          aria-current={active === t.key ? `page` : undefined}
          className={`inline-flex items-center gap-2 max-sm:gap-1.5 py-3 px-4 max-sm:px-2 shrink-0 font-sans text-sm font-medium no-underline border-b-2 -mb-px transition-colors whitespace-nowrap ${
            active === t.key
              ? `text-[var(--fg)] border-b-[var(--accent)]`
              : `text-[var(--fg-mute)] border-b-transparent hover:text-[var(--fg-dim)]`
          }`}
        >
          {t.label}
          {t.count !== undefined && (
            // The smallest phones have only room for the labels.
            <span className={`mono text-[10.5px] font-normal py-0 px-1.5 max-sm:px-1 max-[380px]:hidden rounded ${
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
