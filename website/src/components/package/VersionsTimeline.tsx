import {useMemo, useState}                                             from 'react';

import {useIcons}                                                      from './contexts';
import {OctIcon}                                                       from './icons';
import {PackageLink}                                                   from './router';
import type {RegistryData}                                             from './types';
import {getVersionInfos, isListedByDefault, packagePath, relativeTime} from './utils';
import type {VersionInfo}                                              from './utils';

const PAGE_SIZE = 40;

const KIND_LABELS: Record<VersionInfo[`kind`], string> = {
  initial: `initial release`,
  major: `major`,
  minor: `minor`,
  patch: `patch`,
  prerelease: `pre-release`,
};

function formatDay(date: string) {
  return new Date(date).toLocaleDateString(`en-US`, {month: `short`, day: `numeric`});
}

/**
 * Every version of the package, in the order they were published (most
 * recent first), along a single line broken down by year. Each one tells
 * what kind of release it was compared to the one it follows.
 */
export function VersionsTimeline({registry, name, version}: {
  registry: RegistryData;
  name: string;
  /** The version being viewed. */
  version: string;
}) {
  const {oct} = useIcons();

  const [showPrereleases, setShowPrereleases] = useState(false);
  const [filter, setFilter] = useState(``);
  const [limit, setLimit] = useState(PAGE_SIZE);

  const infos = getVersionInfos(registry);
  const hiddenCount = useMemo(() => infos.filter(info => !isListedByDefault(info)).length, [infos]);

  const listed = useMemo(() => {
    const query = filter.trim();

    return infos.filter(info => query
      ? info.version.includes(query)
      : showPrereleases || isListedByDefault(info) || info.version === version);
  }, [infos, filter, showPrereleases, version]);

  const shown = listed.slice(0, limit);

  const years = useMemo(() => {
    const groups: Array<{year: string, items: Array<VersionInfo>}> = [];

    for (const info of shown) {
      const year = info.date ? String(new Date(info.date).getFullYear()) : `Unknown date`;
      const last = groups[groups.length - 1];

      if (last?.year === year) {
        last.items.push(info);
      } else {
        groups.push({year, items: [info]});
      }
    }

    return groups;
  }, [shown]);

  return (
    <article className={`border border-[var(--line-strong)] rounded-[14px] bg-[var(--card)] backdrop-blur-lg`}>
      <header className={`flex items-center gap-2.5 py-3 px-[18px] border-b border-[var(--line)] flex-wrap`}>
        <span className={`w-6 h-6 inline-flex items-center justify-center border border-[var(--line-strong)] rounded-md text-[var(--fg-mute)]`}>
          <OctIcon icon={oct.versions} size={12}/>
        </span>
        <span className={`mono text-[11.5px] tracking-[0.1em] text-[var(--fg-dim)] uppercase`}>Release timeline</span>
        <span className={`mono text-[11px] text-[var(--fg-mute)]`}>{infos.length} versions</span>

        <div className={`ml-auto flex items-center gap-3`}>
          {hiddenCount > 0 && (
            <label className={`flex items-center gap-1.5 cursor-pointer text-[12px] text-[var(--fg-mute)] select-none`}>
              <input type={`checkbox`} className={`pkg-checkbox`} checked={showPrereleases} onChange={event => setShowPrereleases(event.target.checked)}/>
              Pre-releases ({hiddenCount})
            </label>
          )}

          <input
            type={`search`}
            className={`pkg-input w-[150px]`}
            value={filter}
            placeholder={`Filter versions`}
            aria-label={`Filter versions`}
            onChange={event => setFilter(event.target.value)}
          />
        </div>
      </header>

      {years.length === 0 ? (
        <div className={`py-10 text-center text-sm text-[var(--fg-mute)]`}>No version matches “{filter}”</div>
      ) : (
        <ol className={`pkg-timeline`}>
          {years.map(group => (
            <li key={group.year} className={`pkg-timeline-year`}>
              <div className={`pkg-timeline-year-label`}>
                <span className={`pkg-timeline-year-name`}>{group.year}</span>
                <span className={`pkg-timeline-marker`} aria-hidden={`true`}/>
                <span className={`pkg-timeline-year-count`}>
                  {group.items.length} release{group.items.length === 1 ? `` : `s`}
                </span>
              </div>

              <ol className={`pkg-timeline-items`}>
                {group.items.map(info => {
                  const isCurrent = info.version === version;

                  return (
                    <li key={info.version} className={`pkg-timeline-item`} data-kind={info.kind} data-current={isCurrent || undefined}>
                      <time className={`pkg-timeline-date`} dateTime={info.date ?? undefined} title={info.date ? new Date(info.date).toLocaleString(`en-US`) : undefined}>
                        {info.date ? formatDay(info.date) : `—`}
                      </time>

                      <span className={`pkg-timeline-marker`} aria-hidden={`true`}/>

                      <div className={`pkg-timeline-body`}>
                        <div className={`pkg-timeline-heading`}>
                          <PackageLink className={`pkg-timeline-version`} to={packagePath(name, {version: info.version})} aria-current={isCurrent ? `page` : undefined}>
                            {info.version}
                          </PackageLink>

                          {info.tags.map(tag => <span key={tag} className={`pkg-tag`} data-tag={tag}>{tag}</span>)}
                          {info.deprecated && <span className={`pkg-tag`} data-tag={`deprecated`} title={info.deprecated}>deprecated</span>}
                          {isCurrent && <span className={`pkg-timeline-viewing`}>viewing</span>}
                        </div>

                        <div className={`pkg-timeline-meta`}>
                          <span className={`pkg-timeline-kind`}>{KIND_LABELS[info.kind]}</span>
                          {info.previous && <span>after {info.previous}</span>}
                          {info.date && <span>{relativeTime(info.date)}</span>}
                        </div>
                      </div>

                      <div className={`pkg-timeline-actions`}>
                        <PackageLink to={packagePath(name, {version: info.version, tab: `files`})}>Files</PackageLink>
                        {info.previous && (
                          <PackageLink to={packagePath(name, {version: info.version, tab: `compare`, base: {name: null, version: info.previous}})}>
                            Changes
                          </PackageLink>
                        )}
                      </div>
                    </li>
                  );
                })}
              </ol>
            </li>
          ))}
        </ol>
      )}

      {listed.length > shown.length && (
        <div className={`px-4 pb-4`}>
          <button
            type={`button`}
            onClick={() => setLimit(limit + PAGE_SIZE * 2)}
            className={`w-full py-[7px] border border-dashed border-[var(--line-strong)] rounded-lg bg-transparent text-[var(--fg-dim)] mono text-[11px] cursor-pointer transition-colors hover:text-[var(--fg)] hover:border-[var(--fg-mute)]`}
          >
            Show older versions ({listed.length - shown.length} more)
          </button>
        </div>
      )}
    </article>
  );
}
