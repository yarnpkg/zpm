import {PackageLink}                                    from './router';
import type {RegistryData}                              from './types';
import {formatDateShort, getVersionInfos, relativeTime} from './utils';

/** The versions the package points people to (its dist-tags), and how active it is. */
export function VersionsCard({registry, versionsPath, onVersionChange}: {
  registry: RegistryData;
  versionsPath: string;
  onVersionChange: (v: string) => void;
}) {
  const infos = getVersionInfos(registry);
  const tags = Object.entries(registry[`dist-tags`] ?? {});
  const latest = infos[0];

  return (
    <div className={`border border-[var(--line)] rounded-xl bg-[var(--card)] backdrop-blur-lg p-4`}>
      <div className={`flex items-center justify-between mb-3`}>
        <span className={`mono text-[10.5px] tracking-[0.12em] text-[var(--fg-mute)] uppercase`}>Tags</span>
        <span className={`text-[11.5px] text-[var(--fg-mute)]`}>{tags.length}</span>
      </div>

      {tags.map(([tag, version]) => (
        <button
          key={tag}
          type={`button`}
          onClick={() => onVersionChange(version)}
          className={`grid grid-cols-[auto_1fr_auto] gap-2.5 items-center w-full py-2 mono text-[12.5px] text-[var(--fg-dim)] bg-transparent border-0 border-b border-dashed border-[var(--line)] last-of-type:border-b-0 cursor-pointer text-left transition-colors hover:text-[var(--fg)]`}
        >
          <span className={`pkg-tag`} data-tag={tag}>{tag}</span>
          <span className={`truncate`}>{version}</span>
          <span className={`text-[var(--fg-mute)] text-[10.5px]`}>{registry.time?.[version] ? formatDateShort(registry.time[version]) : ``}</span>
        </button>
      ))}

      <div className={`mt-3 pt-3 border-t border-[var(--line)] flex items-center justify-between gap-2 text-[12px] text-[var(--fg-mute)]`}>
        <span>
          {infos.length.toLocaleString(`en-US`)} version{infos.length === 1 ? `` : `s`}
          {latest?.date && <>, last {relativeTime(latest.date)}</>}
        </span>
        <PackageLink to={versionsPath} className={`text-[var(--fg-dim)] no-underline hover:text-[var(--fg)] whitespace-nowrap`}>Timeline →</PackageLink>
      </div>
    </div>
  );
}
