import {liteClient as algoliasearch}     from 'algoliasearch/lite';
import {useEffect, useState}             from 'react';

import {useIcons}                        from './contexts';
import {OctIcon}                         from './icons';
import {PackageLink, usePackageNavigate} from './router';
import {formatNumber, packagePath}       from './utils';

const client = algoliasearch(`OFCNCOG2CU`, `f54e21fa3a2a0160595bb058179bfb1e`);

interface Hit {
  name: string;
  version: string;
  description?: string;
  downloadsLast30Days?: number;
}

const SUGGESTIONS = [`lodash`, `react`, `typescript`, `esbuild`, `@yarnpkg/core`];

/** The landing of /package: there's no package to show until one is picked. */
export function PackageSearch() {
  const {oct} = useIcons();
  const nav = usePackageNavigate();

  const [query, setQuery] = useState(``);
  const [results, setResults] = useState<{query: string, hits: Array<Hit>} | null>(null);
  const [failed, setFailed] = useState(false);

  const trimmed = query.trim();

  useEffect(() => {
    document.title = `Packages — Yarn`;
  }, []);

  useEffect(() => {
    if (!trimmed)
      return undefined;

    let cancelled = false;

    const timeout = setTimeout(() => {
      client.search<Hit>([{
        indexName: `npm-search`,
        params: {
          query: trimmed,
          hitsPerPage: 12,
          attributesToRetrieve: [`name`, `version`, `description`, `downloadsLast30Days`],
          attributesToHighlight: [],
        },
      }]).then(response => {
        if (!cancelled) {
          const result = response.results[0] as {hits?: Array<Hit>};
          setResults({query: trimmed, hits: result.hits ?? []});
          setFailed(false);
        }
      }, () => {
        if (!cancelled) {
          setFailed(true);
        }
      });
    }, 150);

    return () => {
      cancelled = true;
      clearTimeout(timeout);
    };
  }, [trimmed]);

  const hits = trimmed && results ? results.hits : [];

  return (
    <div className={`max-w-[760px] mx-auto px-7 pt-20 pb-20`} style={{animation: `pkg-fade-in 0.3s ease-out`}}>
      <h1 className={`text-[clamp(30px,4vw,44px)] font-medium tracking-[-0.025em] text-[var(--fg)] m-0 mb-3`}>Packages</h1>
      <p className={`text-[16px] text-[var(--fg-dim)] m-0 mb-8`}>
        Read the documentation of any package of the npm registry, browse its files, compare its versions, and try it in your browser.
      </p>

      <form
        className={`flex items-center gap-3 py-3 px-4 border border-[var(--line-strong)] rounded-xl bg-[var(--card)] backdrop-blur-lg focus-within:border-[var(--accent-line)]`}
        onSubmit={event => {
          event.preventDefault();

          const exact = hits.find(hit => hit.name === trimmed);
          const target = exact?.name ?? hits[0]?.name ?? trimmed;

          if (target) {
            nav(packagePath(target));
          }
        }}
      >
        <span className={`text-[var(--fg-mute)] inline-flex`}><OctIcon icon={oct.search} size={16}/></span>
        <input
          autoFocus
          type={`search`}
          value={query}
          onChange={event => setQuery(event.target.value)}
          placeholder={`Search packages`}
          aria-label={`Search packages`}
          className={`flex-1 min-w-0 bg-transparent border-0 outline-none text-[16px] text-[var(--fg)] placeholder:text-[var(--fg-mute)]`}
        />
      </form>

      {!trimmed && (
        <div className={`flex items-center gap-2 flex-wrap mt-4 text-[13px] text-[var(--fg-mute)]`}>
          <span>For example:</span>
          {SUGGESTIONS.map(name => (
            <PackageLink key={name} to={packagePath(name)} className={`mono text-[12px] py-1 px-2.5 rounded-full border border-[var(--line)] text-[var(--fg-dim)] no-underline hover:text-[var(--accent)] hover:border-[var(--accent-line)]`}>
              {name}
            </PackageLink>
          ))}
        </div>
      )}

      {failed && <p className={`mt-6 text-sm text-[var(--fg-mute)]`}>The search didn't answer; press Enter to open “{trimmed}” directly.</p>}

      {hits.length > 0 && (
        <ul className={`list-none m-0 mt-6 p-0 border border-[var(--line)] rounded-xl overflow-hidden bg-[var(--card)]`}>
          {hits.map(hit => (
            <li key={hit.name} className={`border-b border-[var(--line)] last:border-b-0`}>
              <PackageLink to={packagePath(hit.name)} className={`flex items-baseline gap-3 py-3 px-4 no-underline transition-colors hover:bg-[color-mix(in_oklch,var(--fg)_4%,transparent)]`}>
                <span className={`flex-1 min-w-0`}>
                  <span className={`mono text-[14px] text-[var(--fg)]`}>{hit.name}</span>
                  {hit.description && <span className={`block text-[13px] text-[var(--fg-mute)] truncate mt-0.5`}>{hit.description}</span>}
                </span>
                <span className={`mono text-[11.5px] text-[var(--fg-mute)] shrink-0`}>{hit.version}</span>
                {hit.downloadsLast30Days !== undefined && (
                  <span className={`mono text-[11.5px] text-[var(--fg-mute)] shrink-0 w-[70px] text-right`} title={`Downloads, last 30 days`}>{formatNumber(hit.downloadsLast30Days)}/mo</span>
                )}
              </PackageLink>
            </li>
          ))}
        </ul>
      )}

      {trimmed && results?.query === trimmed && hits.length === 0 && (
        <p className={`mt-6 text-sm text-[var(--fg-mute)]`}>No package matches “{trimmed}”.</p>
      )}
    </div>
  );
}
