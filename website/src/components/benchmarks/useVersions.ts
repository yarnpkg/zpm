import {useState, useEffect, useMemo, useRef} from 'react';

export interface VersionEntry {
  v: string;
  t: number;
}

// The versions the benchmarks measured, as reported by the CI since it started
// recording them (one entry per package manager, platform and version)
interface RecordedVersion {
  pm: string;
  os: string;
  version: string;
  days: Array<number>;
}

// Before the CI recorded the versions it measured, they can only be guessed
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

function fetchRecordedVersions() {
  return fetch(`https://repo.yarnpkg.com/benchmarks/versions`)
    .then(r => r.ok ? r.json() as Promise<Array<RecordedVersion>> : [])
    .catch(() => [] as Array<RecordedVersion>);
}

// Turns the days during which each version was measured into the list of the
// days on which the measured version changed
function getRecordedEntries(recorded: Array<RecordedVersion>) {
  const days: Array<{t: number, v: string, parsed: Array<number>}> = [];
  for (const {version, days: versionDays} of recorded)
    for (const t of versionDays)
      days.push({t, v: version, parsed: parseVersion(version)});

  // When the version changed during a day, both got measured that day; the
  // highest one is the most recent
  days.sort((a, b) => a.t - b.t || compareVersions(a.parsed, b.parsed));

  const entries: Array<VersionEntry> = [];
  for (const {t, v} of days)
    if (entries.length === 0 || entries[entries.length - 1].v !== v)
      entries.push({v, t});

  return entries;
}

export function useVersions(benchMinTs: number, benchMaxTs: number, platform: string, enabled: boolean) {
  const [registryVersions, setRegistryVersions] = useState<Record<string, Array<VersionEntry>> | null>(null);
  const [recordedVersions, setRecordedVersions] = useState<Array<RecordedVersion> | null>(null);
  const [loading, setLoading] = useState(false);
  const fetchedRef = useRef(false);

  useEffect(() => {
    if (!enabled || fetchedRef.current)
      return;

    fetchedRef.current = true;
    setLoading(true);

    Promise.all([
      fetchRegistryVersions(benchMinTs, benchMaxTs),
      fetchRecordedVersions(),
    ]).then(([registry, recorded]) => {
      setRegistryVersions(registry);
      setRecordedVersions(recorded);
      setLoading(false);
    });
  }, [enabled, benchMinTs, benchMaxTs]);

  const versions = useMemo(() => {
    if (!registryVersions || !recordedVersions)
      return null;

    const map: Record<string, Array<VersionEntry>> = {};
    for (const pm of new Set([...Object.keys(registryVersions), ...recordedVersions.map(r => r.pm)])) {
      const recordedEntries = getRecordedEntries(recordedVersions.filter(r => r.pm === pm && r.os === platform));
      const registryEntries = registryVersions[pm] ?? [];

      // The recorded versions are authoritative from the first day they're
      // available; the registry only fills in the days before that
      const firstRecorded = recordedEntries.length > 0 ? recordedEntries[0].t : Infinity;
      const entries = registryEntries.filter(entry => entry.t < firstRecorded);
      for (const entry of recordedEntries)
        if (entries.length === 0 || entries[entries.length - 1].v !== entry.v)
          entries.push(entry);

      map[pm] = entries;
    }

    return map;
  }, [registryVersions, recordedVersions, platform]);

  return {versions, loading};
}
