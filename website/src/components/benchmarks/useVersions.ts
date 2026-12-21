import {useState, useEffect, useRef} from 'react';

export interface VersionEntry {
  v: string;
  t: number;
}

// Before the CI reported the versions it measured, they can only be guessed
// from the registry. The benchmarks only ever measure the highest release
// line of each package manager (except for Yarn, whose 1.x and 4.x lines each
// get their own series), so the releases made on older lines (pnpm 11.x after
// pnpm 12, npm 10.x after npm 11, ...) are left out
const VERSION_PACKAGES: Array<[string, string, string | null]> = [
  [`npm`, `npm`, null],
  [`pnpm`, `pnpm`, null],
  [`classic`, `yarn`, `1.`],
  [`yarn`, `@yarnpkg/cli`, `4.`],
];

function parseVersion(v: string) {
  return v.split(`.`).map(part => parseInt(part, 10));
}

function compareVersions(a: Array<number>, b: Array<number>) {
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const diff = (a[i] ?? 0) - (b[i] ?? 0);
    if (diff !== 0) {
      return diff;
    }
  }

  return 0;
}

function fetchRegistryVersions(benchMinTs: number, benchMaxTs: number) {
  return Promise.all(
    VERSION_PACKAGES.map(([pm, pkg, prefix]) =>
      fetch(`https://registry.npmjs.org/${pkg}`)
        .then(r => r.ok ? r.json() : null)
        .then(data => {
          if (!data?.time) return [pm, [] as Array<VersionEntry>] as const;
          const releases: Array<VersionEntry> = [];

          for (const v in data.time) {
            if (v === `created` || v === `modified`)
              continue;

            if (v.includes(`-`))
              continue;

            if (prefix && !v.startsWith(prefix))
              continue;

            releases.push({v, t: Math.floor(new Date(data.time[v]).getTime() / 1000)});
          }

          releases.sort((a, b) => a.t - b.t);

          const entries: Array<VersionEntry> = [];
          let latestBefore: VersionEntry | null = null;
          let highest: Array<number> | null = null;

          for (const release of releases) {
            // Only the releases that were the highest version at the time
            // they were published (ie what the benchmarks installed)
            const parsed = parseVersion(release.v);
            if (highest && compareVersions(parsed, highest) <= 0)
              continue;

            highest = parsed;

            if (release.t >= benchMinTs && release.t <= benchMaxTs) {
              entries.push(release);
            } else if (release.t < benchMinTs) {
              latestBefore = release;
            }
          }

          if (latestBefore)
            entries.unshift(latestBefore);

          return [pm, entries] as const;
        })
        .catch(() => [pm, [] as Array<VersionEntry>] as const),
    ),
  ).then(results => {
    const map: Record<string, Array<VersionEntry>> = {};
    for (const [pm, entries] of results)
      map[pm] = entries;

    return map;
  });
}

// The points measured since the CI started reporting the version it measured
// carry it; the registry guess only fills in the points before that
export function getSeriesVersions(registryEntries: Array<VersionEntry> | undefined, points: ReadonlyArray<{timestamp: number, version?: string}>) {
  const firstRecorded = points.find(point => point.version !== undefined);
  const firstRecordedTs = firstRecorded ? firstRecorded.timestamp : Infinity;

  const entries = (registryEntries ?? []).filter(entry => entry.t < firstRecordedTs);

  for (const {timestamp, version} of points)
    if (version !== undefined && (entries.length === 0 || entries[entries.length - 1].v !== version))
      entries.push({v: version, t: timestamp});

  return entries;
}

export function useVersions(benchMinTs: number, benchMaxTs: number, enabled: boolean) {
  const [versions, setVersions] = useState<Record<string, Array<VersionEntry>> | null>(null);
  const [loading, setLoading] = useState(false);
  const fetchedRef = useRef(false);

  useEffect(() => {
    if (!enabled || fetchedRef.current)
      return;

    fetchedRef.current = true;
    setLoading(true);

    fetchRegistryVersions(benchMinTs, benchMaxTs).then(map => {
      setVersions(map);
      setLoading(false);
    });
  }, [enabled, benchMinTs, benchMaxTs]);

  return {versions, loading};
}
