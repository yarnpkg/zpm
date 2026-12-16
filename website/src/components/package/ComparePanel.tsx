import {useEffect, useMemo, useState}                                                     from 'react';

import {FileDiff}                                                                         from './FileDiff';
import {fetchPackument}                                                                   from './api';
import {useIcons}                                                                         from './contexts';
import {useFileList, usePackument}                                                        from './hooks';
import {OctIcon}                                                                          from './icons';
import {PackageLink, usePackageNavigate}                                                  from './router';
import type {CompareBase, FileEntry, RegistryData, VersionManifest}                       from './types';
import {formatBytes, formatDate, formatDelta, formatDuration, getLicense, getVersionInfo} from './utils';
import {getVersionInfos, packagePath}                                                     from './utils';

type Change = `added` | `removed` | `changed`;

const CHANGE_LETTERS: Record<Change, string> = {
  added: `+`,
  removed: `−`,
  changed: `~`,
};

const DEPENDENCY_FIELDS = [
  [`dependencies`, `Dependencies`],
  [`peerDependencies`, `Peer dependencies`],
  [`optionalDependencies`, `Optional dependencies`],
] as const;

// The fields of a manifest that change how a package is used.
const MANIFEST_FIELDS: Array<[label: string, read: (manifest: VersionManifest) => unknown]> = [
  [`license`, manifest => manifest.license === undefined ? undefined : getLicense(manifest.license)],
  [`type`, manifest => manifest.type],
  [`main`, manifest => manifest.main],
  [`module`, manifest => manifest.module],
  [`types`, manifest => manifest.types ?? manifest.typings],
  [`exports`, manifest => manifest.exports],
  [`bin`, manifest => manifest.bin],
  [`engines`, manifest => manifest.engines],
  [`sideEffects`, manifest => manifest.sideEffects],
];

const MAX_LISTED_FILES = 100;

function diffRecords(before: Record<string, string> = {}, after: Record<string, string> = {}) {
  const rows: Array<{name: string, change: Change, before?: string, after?: string}> = [];

  for (const [name, range] of Object.entries(after)) {
    if (!(name in before)) {
      rows.push({name, change: `added`, after: range});
    } else if (before[name] !== range) {
      rows.push({name, change: `changed`, before: before[name], after: range});
    }
  }

  for (const [name, range] of Object.entries(before))
    if (!(name in after))
      rows.push({name, change: `removed`, before: range});

  return rows.sort((a, b) => a.name.localeCompare(b.name));
}

function diffFiles(before: Array<FileEntry>, after: Array<FileEntry>) {
  const beforeByPath = new Map(before.map(file => [file.name, file]));
  const afterPaths = new Set(after.map(file => file.name));

  const rows: Array<{path: string, change: Change, before?: number, after?: number}> = [];

  for (const file of after) {
    const previous = beforeByPath.get(file.name);

    if (!previous) {
      rows.push({path: file.name, change: `added`, after: file.size});
    } else if (previous.hash !== file.hash) {
      rows.push({path: file.name, change: `changed`, before: previous.size, after: file.size});
    }
  }

  for (const file of before)
    if (!afterPaths.has(file.name))
      rows.push({path: file.name, change: `removed`, before: file.size});

  return rows.sort((a, b) => a.path.localeCompare(b.path, `en`, {numeric: true}));
}

function formatValue(value: unknown) {
  if (value === undefined)
    return null;

  return typeof value === `string` ? value : JSON.stringify(value, null, 2);
}

function Section({title, meta, actions, children}: {title: string, meta?: React.ReactNode, actions?: React.ReactNode, children: React.ReactNode}) {
  return (
    <section className={`border border-[var(--line-strong)] rounded-[14px] bg-[var(--card)] backdrop-blur-lg overflow-hidden`}>
      <header className={`flex items-center flex-wrap gap-x-2.5 gap-y-2 py-3 px-[18px] max-sm:px-4 border-b border-[var(--line)]`}>
        <span className={`mono text-[11.5px] tracking-[0.1em] text-[var(--fg-dim)] uppercase`}>{title}</span>
        {meta && <span className={`mono text-[11px] text-[var(--fg-mute)]`}>{meta}</span>}
        {actions && <div className={`ml-auto flex items-center gap-2`}>{actions}</div>}
      </header>
      {children}
    </section>
  );
}

function SummaryCell({label, before, after, delta}: {label: string, before: React.ReactNode, after: React.ReactNode, delta?: React.ReactNode}) {
  return (
    <div className={`border-r border-b border-[var(--line)] py-3.5 px-4 min-w-0`}>
      <div className={`mono text-[10px] tracking-[0.12em] text-[var(--fg-mute)] uppercase mb-1.5`}>{label}</div>
      <div className={`text-[var(--fg-mute)] text-[12.5px] whitespace-nowrap overflow-hidden text-ellipsis`}>{before} →</div>
      <div className={`text-lg text-[var(--fg)] font-medium tracking-[-0.01em] whitespace-nowrap overflow-hidden text-ellipsis`}>{after}</div>
      {delta && <div className={`mono text-[11px] text-[var(--fg-mute)] mt-1`}>{delta}</div>}
    </div>
  );
}

function VersionSelect({registry, value, onChange, label}: {registry: RegistryData, value: string, onChange: (version: string) => void, label: string}) {
  const infos = getVersionInfos(registry);

  return (
    <select className={`pkg-select`} value={value} aria-label={label} onChange={event => onChange(event.target.value)}>
      {infos.map(info => (
        <option key={info.version} value={info.version}>
          {info.version}{info.tags.length ? ` (${info.tags.join(`, `)})` : ``}{info.date ? ` — ${formatDate(info.date)}` : ``}
        </option>
      ))}
    </select>
  );
}

/**
 * Compares the version of the package being viewed with a base: another of
 * its versions (by default, the one it follows), or any version of another
 * package.
 */
export function ComparePanel({registry, name, version, base}: {
  registry: RegistryData;
  name: string;
  version: string;
  /** The base the URL asks for, if any. */
  base: CompareBase | null;
}) {
  const {oct} = useIcons();
  const nav = usePackageNavigate();

  const previous = getVersionInfo(registry, version)?.previous ?? null;
  const effectiveBase: CompareBase | null = base ?? (previous ? {name: null, version: previous} : null);

  const baseName = effectiveBase ? effectiveBase.name ?? name : name;
  const isSamePackage = baseName === name;

  const basePackument = usePackument(isSamePackage ? null : baseName);
  const baseRegistry = isSamePackage ? registry : basePackument?.registry ?? null;

  const manifest = registry.versions[version];
  const baseManifest = effectiveBase ? baseRegistry?.versions[effectiveBase.version] ?? null : null;

  const files = useFileList(name, version);
  const baseFiles = useFileList(effectiveBase ? baseName : null, effectiveBase?.version ?? null);

  const [nameDraft, setNameDraft] = useState(baseName);
  const [nameError, setNameError] = useState<string | null>(null);

  useEffect(() => {
    setNameDraft(baseName);
    setNameError(null);
  }, [baseName]);

  const compareWith = (next: CompareBase | null) => {
    nav(packagePath(name, {version, tab: `compare`, base: next}));
  };

  const changeBasePackage = async (nextName: string) => {
    nextName = nextName.trim();
    if (!nextName || nextName === baseName)
      return;

    setNameError(null);

    try {
      const next = nextName === name ? registry : await fetchPackument(nextName);
      const nextVersion = next[`dist-tags`]?.latest ?? Object.keys(next.versions).pop();

      if (!nextVersion)
        throw new Error(`${nextName} has no version`);

      compareWith({name: nextName === name ? null : nextName, version: nextVersion});
    } catch (error) {
      setNameError((error as Error).message);
    }
  };

  const swap = () => {
    if (!effectiveBase)
      return;

    nav(packagePath(baseName, {
      version: effectiveBase.version,
      tab: `compare`,
      base: {name: isSamePackage ? null : name, version},
    }));
  };

  const fileRows = useMemo(() => {
    return files?.files && baseFiles?.files ? diffFiles(baseFiles.files, files.files) : null;
  }, [files, baseFiles]);

  const [showAllFiles, setShowAllFiles] = useState(false);

  // The files whose diff is shown, for the comparison they were opened in.
  const comparisonKey = `${name}@${version}..${effectiveBase ? `${baseName}@${effectiveBase.version}` : ``}`;
  const [expandedState, setExpandedState] = useState<{key: string, paths: Set<string>}>({key: comparisonKey, paths: new Set()});
  const expanded = expandedState.key === comparisonKey ? expandedState.paths : new Set<string>();

  const setExpanded = (paths: Set<string>) => {
    setExpandedState({key: comparisonKey, paths});
  };

  const toggleFile = (path: string) => {
    const next = new Set(expanded);

    if (!next.delete(path))
      next.add(path);

    setExpanded(next);
  };

  const listedFiles = fileRows ? (showAllFiles ? fileRows : fileRows.slice(0, MAX_LISTED_FILES)) : [];
  const allExpanded = listedFiles.length > 0 && listedFiles.every(row => expanded.has(row.path));

  const dependencyRows = baseManifest
    ? DEPENDENCY_FIELDS.map(([field, label]) => ({field, label, rows: diffRecords(baseManifest[field], manifest?.[field])})).filter(group => group.rows.length > 0)
    : [];

  const manifestRows = baseManifest && manifest
    ? MANIFEST_FIELDS
      .map(([field, read]) => ({field, before: formatValue(read(baseManifest)), after: formatValue(read(manifest))}))
      .filter(row => row.before !== row.after)
    : [];

  const baseTitle = effectiveBase ? `${baseName}@${effectiveBase.version}` : null;
  const workspaceBase = effectiveBase ? {name: isSamePackage ? null : baseName, version: effectiveBase.version} : null;

  // ── Summary ──

  const date = registry.time?.[version];
  const baseDate = effectiveBase ? baseRegistry?.time?.[effectiveBase.version] : undefined;

  const sizeOf = (manifest: VersionManifest | null | undefined, list: Array<FileEntry> | null | undefined) => {
    return manifest?.dist?.unpackedSize ?? list?.reduce((sum, file) => sum + file.size, 0) ?? null;
  };

  const size = sizeOf(manifest, files?.files);
  const baseSize = sizeOf(baseManifest, baseFiles?.files);

  const depCount = Object.keys(manifest?.dependencies ?? {}).length;
  const baseDepCount = Object.keys(baseManifest?.dependencies ?? {}).length;

  const fileCounts = fileRows ? {
    added: fileRows.filter(row => row.change === `added`).length,
    changed: fileRows.filter(row => row.change === `changed`).length,
    removed: fileRows.filter(row => row.change === `removed`).length,
  } : null;

  const pickers = (
    <div className={`pkg-compare-picker`}>
      <div className={`pkg-compare-side`}>
        <span className={`pkg-compare-label`}>Base</span>
        <form
          className={`pkg-compare-fields`}
          onSubmit={event => {
            event.preventDefault();
            changeBasePackage(nameDraft);
          }}
        >
          <input
            className={`pkg-input pkg-compare-name`}
            value={nameDraft}
            aria-label={`Package to compare with`}
            spellCheck={false}
            title={`Type the name of another package and press Enter to compare with it`}
            onChange={event => setNameDraft(event.target.value)}
          />
          {baseRegistry && effectiveBase ? (
            <VersionSelect registry={baseRegistry} value={effectiveBase.version} label={`Base version`} onChange={next => compareWith({name: effectiveBase.name, version: next})}/>
          ) : (
            <span className={`text-[12px] text-[var(--fg-mute)]`}>{basePackument?.error ?? (effectiveBase ? `Loading…` : `No earlier version`)}</span>
          )}
        </form>
        {nameError && <span className={`text-[12px] text-[var(--pkg-danger)]`}>{nameError}</span>}
      </div>

      <button type={`button`} className={`pkg-icon-button`} onClick={swap} disabled={!effectiveBase} title={`Swap the two sides`} aria-label={`Swap the two sides`}>
        <OctIcon icon={oct[`arrow-switch`]} size={14}/>
      </button>

      <div className={`pkg-compare-side`}>
        <span className={`pkg-compare-label`}>Compared</span>
        <div className={`pkg-compare-fields`}>
          <span className={`pkg-compare-name mono`}>{name}</span>
          <VersionSelect registry={registry} value={version} label={`Compared version`} onChange={next => nav(packagePath(name, {version: next, tab: `compare`, base}))}/>
        </div>
      </div>
    </div>
  );

  if (!effectiveBase) {
    return (
      <div className={`flex flex-col gap-6`}>
        {pickers}
        <div className={`py-10 text-center text-sm text-[var(--fg-mute)]`}>
          {version} is the first version of {name}: pick a package to compare it with.
        </div>
      </div>
    );
  }

  return (
    <div className={`flex flex-col gap-6`}>
      {pickers}

      {basePackument?.error ? (
        <div className={`py-10 text-center text-sm text-[var(--fg-mute)]`}>{basePackument.error}</div>
      ) : effectiveBase && baseRegistry && !baseManifest ? (
        <div className={`py-10 text-center text-sm text-[var(--fg-mute)]`}>{baseName} has no version {effectiveBase.version}</div>
      ) : (
        <>
          <div className={`grid grid-cols-4 max-md:grid-cols-2 border-t border-l border-[var(--line)]`}>
            <SummaryCell
              label={`Published`}
              before={baseDate ? formatDate(baseDate) : `—`}
              after={date ? formatDate(date) : `—`}
              delta={baseDate && date ? `${formatDuration(new Date(date).getTime() - new Date(baseDate).getTime())} ${date >= baseDate ? `later` : `earlier`}` : undefined}
            />
            <SummaryCell
              label={`Unpacked size`}
              before={baseSize !== null ? formatBytes(baseSize) : `—`}
              after={size !== null ? formatBytes(size) : `—`}
              delta={size !== null && baseSize !== null ? `${formatDelta(size - baseSize, formatBytes)}${baseSize > 0 ? ` (${formatDelta(Math.round((size - baseSize) / baseSize * 1000) / 10, n => `${n}%`)})` : ``}` : undefined}
            />
            <SummaryCell
              label={`Files`}
              before={baseFiles?.files?.length.toLocaleString(`en-US`) ?? `…`}
              after={files?.files?.length.toLocaleString(`en-US`) ?? `…`}
              delta={fileCounts ? `${fileCounts.added} added · ${fileCounts.changed} changed · ${fileCounts.removed} removed` : undefined}
            />
            <SummaryCell
              label={`Dependencies`}
              before={baseManifest ? String(baseDepCount) : `…`}
              after={String(depCount)}
              delta={baseManifest ? formatDelta(depCount - baseDepCount) : undefined}
            />
          </div>

          {dependencyRows.length > 0 && (
            <Section title={`Dependencies`} meta={`${dependencyRows.reduce((sum, group) => sum + group.rows.length, 0)} changed`}>
              {dependencyRows.map(group => (
                <div key={group.field} className={`pkg-diff-group`}>
                  <div className={`pkg-diff-group-title`}>{group.label}</div>
                  {group.rows.map(row => (
                    <div key={row.name} className={`pkg-diff-row`} data-change={row.change}>
                      <span className={`pkg-diff-letter`}>{CHANGE_LETTERS[row.change]}</span>
                      <PackageLink className={`pkg-diff-name`} to={packagePath(row.name)}>{row.name}</PackageLink>
                      <span className={`pkg-diff-values`}>
                        {row.before && <span className={`pkg-diff-before`}>{row.before}</span>}
                        {row.before && row.after && <span className={`pkg-diff-arrow`}>→</span>}
                        {row.after && <span className={`pkg-diff-after`}>{row.after}</span>}
                      </span>
                    </div>
                  ))}
                </div>
              ))}
            </Section>
          )}

          {manifestRows.length > 0 && (
            <Section title={`Manifest`} meta={`${manifestRows.length} field${manifestRows.length === 1 ? `` : `s`} changed`}>
              {manifestRows.map(row => (
                <div key={row.field} className={`pkg-manifest-row`}>
                  <span className={`pkg-manifest-field`}>{row.field}</span>
                  <pre className={`pkg-manifest-value`} data-side={`before`}>{row.before ?? `(not set)`}</pre>
                  <pre className={`pkg-manifest-value`} data-side={`after`}>{row.after ?? `(not set)`}</pre>
                </div>
              ))}
            </Section>
          )}

          <Section
            title={`Files`}
            meta={fileRows ? `${fileRows.length} changed` : undefined}
            actions={fileRows && fileRows.length > 0 && (
              <>
                <button
                  type={`button`}
                  className={`pkg-small-button`}
                  aria-pressed={allExpanded}
                  onClick={() => setExpanded(allExpanded ? new Set() : new Set(listedFiles.map(row => row.path)))}
                >
                  <OctIcon icon={allExpanded ? oct.fold : oct.unfold} size={12}/>
                  {allExpanded ? `Shrink all` : `Expand all`}
                </button>
                <PackageLink className={`pkg-small-button`} to={packagePath(name, {version, tab: `files`, base: workspaceBase})}>
                  <OctIcon icon={oct.diff} size={12}/>
                  Open in the editor
                </PackageLink>
              </>
            )}
          >
            {!fileRows ? (
              <div className={`py-6 text-center text-sm text-[var(--fg-mute)]`}>{files?.error ?? baseFiles?.error ?? `Comparing the files…`}</div>
            ) : fileRows.length === 0 ? (
              <div className={`py-6 text-center text-sm text-[var(--fg-mute)]`}>{baseTitle} and {name}@{version} have the same files</div>
            ) : (
              <>
                {listedFiles.map(row => {
                  const isExpanded = expanded.has(row.path);

                  return (
                    <div key={row.path} className={`pkg-diff-file`}>
                      <button
                        type={`button`}
                        className={`pkg-diff-row pkg-diff-toggle`}
                        data-change={row.change}
                        aria-expanded={isExpanded}
                        onClick={() => toggleFile(row.path)}
                      >
                        <span className={`pkg-diff-chevron`}><OctIcon icon={oct[`chevron-right`]} size={12}/></span>
                        <span className={`pkg-diff-letter`}>{CHANGE_LETTERS[row.change]}</span>
                        <span className={`pkg-diff-name`}>{row.path}</span>
                        <span className={`pkg-diff-values`}>
                          {row.change === `changed`
                            ? <span className={`pkg-diff-size`}>{formatDelta(row.after! - row.before!, formatBytes)}</span>
                            : <span className={`pkg-diff-size`}>{formatBytes((row.after ?? row.before)!)}</span>}
                        </span>
                      </button>

                      {isExpanded && effectiveBase && (
                        <FileDiff
                          name={name}
                          version={version}
                          baseName={baseName}
                          baseVersion={effectiveBase.version}
                          path={row.path}
                          change={row.change}
                          size={row.after}
                          baseSize={row.before}
                          editorPath={packagePath(name, {version, tab: `files`, filePath: row.path, base: workspaceBase})}
                        />
                      )}
                    </div>
                  );
                })}

                {!showAllFiles && fileRows.length > MAX_LISTED_FILES && (
                  <div className={`p-3`}>
                    <button type={`button`} className={`pkg-small-button w-full justify-center`} onClick={() => setShowAllFiles(true)}>
                      Show the {fileRows.length - MAX_LISTED_FILES} other files
                    </button>
                  </div>
                )}
              </>
            )}
          </Section>
        </>
      )}
    </div>
  );
}
