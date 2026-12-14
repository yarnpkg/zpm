import type {FileEntry, VersionManifest}       from './types';
import {formatBytes, formatDate, relativeTime} from './utils';

function StatCell({label, value, detail}: {label: string, value: string, detail?: string}) {
  return (
    <div className={`border-r border-b border-[var(--line)] py-3.5 px-4 min-w-0`}>
      <div className={`mono text-[10px] tracking-[0.12em] text-[var(--fg-mute)] uppercase mb-1.5`}>{label}</div>
      <div className={`text-lg text-[var(--fg)] font-medium tracking-[-0.01em] whitespace-nowrap overflow-hidden text-ellipsis`}>{value}</div>
      {detail && <div className={`mono text-[11px] text-[var(--fg-mute)] mt-0.5`}>{detail}</div>}
    </div>
  );
}

export function StatGrid({versionData, publishedAt, files}: {
  versionData: VersionManifest | undefined;
  publishedAt: string | undefined;
  files: Array<FileEntry> | null;
}) {
  const unpackedSize = versionData?.dist?.unpackedSize ?? files?.reduce((sum, file) => sum + file.size, 0);
  const fileCount = versionData?.dist?.fileCount ?? files?.length;
  const depCount = Object.keys(versionData?.dependencies ?? {}).length;
  const peerCount = Object.keys(versionData?.peerDependencies ?? {}).length;

  return (
    <div className={`grid grid-cols-4 max-sm:grid-cols-2 border-t border-l border-[var(--line)] mb-7`}>
      <StatCell label={`Unpacked size`} value={unpackedSize ? formatBytes(unpackedSize) : `—`}/>
      <StatCell label={`Files`} value={fileCount !== undefined ? fileCount.toLocaleString(`en-US`) : `—`}/>
      <StatCell label={`Dependencies`} value={String(depCount)} detail={peerCount > 0 ? `+ ${peerCount} peer` : undefined}/>
      <StatCell label={`Published`} value={publishedAt ? formatDate(publishedAt) : `—`} detail={publishedAt ? relativeTime(publishedAt) : undefined}/>
    </div>
  );
}
