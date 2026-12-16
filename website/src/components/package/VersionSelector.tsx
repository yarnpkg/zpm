import {useState, useEffect, useRef}                                  from 'react';

import {useIcons}                                                     from './contexts';
import {OctIcon}                                                      from './icons';
import {PackageLink}                                                  from './router';
import type {RegistryData}                                            from './types';
import {getVersionInfos, isListedByDefault, timeAgo, formatDateShort} from './utils';

const MAX_SHOWN = 100;

export function VersionSelector({registry, version, versionsPath, onVersionChange}: {
  registry: RegistryData;
  version: string;
  /** The page listing every version. */
  versionsPath: string;
  onVersionChange: (v: string) => void;
}) {
  const {oct} = useIcons();
  const [open, setOpen] = useState(false);
  const [filter, setFilter] = useState(``);
  const ref = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!open)
      return undefined;

    setFilter(``);
    setTimeout(() => inputRef.current?.focus(), 0);

    const onPointerDown = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === `Escape`) {
        setOpen(false);
      }
    };

    document.addEventListener(`mousedown`, onPointerDown);
    document.addEventListener(`keydown`, onKeyDown);

    return () => {
      document.removeEventListener(`mousedown`, onPointerDown);
      document.removeEventListener(`keydown`, onKeyDown);
    };
  }, [open]);

  const infos = getVersionInfos(registry);
  const current = infos.find(info => info.version === version);
  const query = filter.trim();

  const listed = infos.filter(info => query ? info.version.includes(query) : isListedByDefault(info) || info.version === version);
  const shown = listed.slice(0, MAX_SHOWN);

  return (
    // On narrow screens, it gets a line of its own under the description.
    <div className={`flex flex-col gap-2 items-end shrink-0 pt-1.5 relative max-sm:w-full max-sm:flex-row max-sm:items-center max-sm:gap-3 max-sm:pt-0`} ref={ref}>
      <span className={`mono text-[10px] tracking-[0.12em] text-[var(--fg-mute)] uppercase`}>version</span>

      <button
        type={`button`}
        onClick={() => setOpen(!open)}
        aria-expanded={open}
        aria-haspopup={`listbox`}
        className={`inline-flex items-center gap-2.5 py-2 px-3 border border-[var(--line-strong)] rounded-[10px] bg-[var(--card)] cursor-pointer mono text-[13px] text-[var(--fg)] transition-colors hover:border-[var(--fg-mute)] max-sm:flex-1 max-sm:min-w-0`}
      >
        <span className={`truncate`}>{version}</span>
        {current?.tags.map(tag => <span key={tag} className={`pkg-tag`} data-tag={tag}>{tag}</span>)}
        {current?.date && <span className={`text-[var(--fg-mute)] text-[11.5px] whitespace-nowrap`}>{timeAgo(current.date)}</span>}
        <OctIcon icon={oct[`chevron-down`]} size={10} className={`shrink-0 max-sm:ml-auto`}/>
      </button>

      {open && (
        <div
          className={`absolute top-full right-0 mt-2 w-[300px] max-sm:left-0 max-sm:w-auto bg-[color-mix(in_oklch,var(--bg-1)_92%,transparent)] border border-[var(--line-strong)] rounded-xl shadow-[0_20px_60px_-12px_rgba(0,0,0,0.5)] backdrop-blur-xl z-30 overflow-hidden`}
          style={{animation: `pkg-dropdown-in 0.15s ease-out`}}
        >
          <div className={`p-2 border-b border-[var(--line)]`}>
            <input
              ref={inputRef}
              type={`search`}
              className={`pkg-input w-full`}
              value={filter}
              placeholder={`Filter ${infos.length} versions`}
              aria-label={`Filter versions`}
              onChange={event => setFilter(event.target.value)}
              onKeyDown={event => {
                if (event.key === `Enter` && shown[0]) {
                  onVersionChange(shown[0].version);
                  setOpen(false);
                }
              }}
            />
          </div>

          <div className={`max-h-[320px] overflow-y-auto p-2 pkg-scroll`} role={`listbox`} aria-label={`Versions`}>
            {shown.map(info => (
              <button
                key={info.version}
                type={`button`}
                role={`option`}
                aria-selected={info.version === version}
                onClick={() => {
                  onVersionChange(info.version); setOpen(false);
                }}
                className={`flex items-center gap-2 w-full py-2 px-3 rounded-lg mono text-[12.5px] cursor-pointer bg-transparent border-0 transition-colors ${
                  info.version === version ? `text-[var(--fg)] bg-[color-mix(in_oklch,var(--accent)_10%,transparent)]` : `text-[var(--fg-dim)] hover:text-[var(--fg)] hover:bg-[color-mix(in_oklch,var(--fg)_5%,transparent)]`
                }`}
              >
                <span className={`flex-1 text-left truncate`}>{info.version}</span>
                {info.tags.map(tag => <span key={tag} className={`pkg-tag`} data-tag={tag}>{tag}</span>)}
                {info.deprecated && <span className={`pkg-tag`} data-tag={`deprecated`}>deprecated</span>}
                <span className={`text-[10.5px] text-[var(--fg-mute)] shrink-0`}>{info.date ? formatDateShort(info.date) : ``}</span>
              </button>
            ))}

            {shown.length === 0 && <div className={`py-4 text-center text-[12px] text-[var(--fg-mute)]`}>No version matches</div>}
          </div>

          <PackageLink
            to={versionsPath}
            onClick={() => setOpen(false)}
            className={`block py-2.5 px-4 border-t border-[var(--line)] text-[12px] text-[var(--fg-dim)] no-underline hover:text-[var(--fg)]`}
          >
            {listed.length > shown.length ? `${listed.length - shown.length} more in the` : `See the`} release timeline →
          </PackageLink>
        </div>
      )}
    </div>
  );
}
