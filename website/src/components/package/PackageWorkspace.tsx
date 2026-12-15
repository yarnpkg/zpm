import {lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState}                                from 'react';

import {FileIcon}                                                                                         from '../playground/Explorer';
import type {PlaygroundIcons}                                                                             from '../playground/icons';
import {useFittedPanelHeight}                                                                             from '../playground/keyboard';
import type {BootStage}                                                                                   from '../playground/runtime';
import {useSiteTheme}                                                                                     from '../playground/theme';
import {IconButton, LANGUAGE_LABELS, NARROW_QUERY, describeStage, setupMonaco, useMediaQuery, useResizer} from '../playground/workbench';
import {formatPlaygroundYarn}                                                                             from '../playground/yarn';

import type {PackageTerminalHandle}                                                                       from './PackageTerminal';
import {findReadme, getFileUrl}                                                                           from './api';
import {usePackageContext}                                                                                from './contexts';
import {useFileList, useFileText}                                                                         from './hooks';
import {OctIcon}                                                                                          from './icons';
import {PackageLink, usePackageNavigate}                                                                  from './router';
import type {CompareBase, FileEntry, RegistryData, TreeNode}                                              from './types';
import {buildFileTree, canPrettify, formatBytes, formatWithPrettier, getVersionInfos, isListedByDefault}  from './utils';
import {isImage, langFromPath, packagePath, timeAgo}                                                      from './utils';

const MonacoEditor = lazy(() => import(`@monaco-editor/react`).then(m => ({default: m.default})));
const MonacoDiffEditor = lazy(() => import(`@monaco-editor/react`).then(m => ({default: m.DiffEditor})));

// The sandbox is only downloaded once a terminal is asked for.
const PackageTerminal = lazy(() => import(`./PackageTerminal`));

type SidePane = `explorer` | `versions`;
type Change = `added` | `removed` | `modified`;

const CHANGE_LETTERS: Record<Change, string> = {
  added: `A`,
  modified: `M`,
  removed: `D`,
};

// Past that, the editor would struggle; the file is better read elsewhere.
const MAX_DISPLAYED_SIZE = 4 * 1024 * 1024;

function basename(path: string) {
  return path.slice(path.lastIndexOf(`/`) + 1);
}

function ancestorsOf(path: string) {
  const segments = path.split(`/`).slice(0, -1);
  return segments.map((_, index) => segments.slice(0, index + 1).join(`/`));
}

function languageLabel(language: string) {
  return LANGUAGE_LABELS[language] ?? language.charAt(0).toUpperCase() + language.slice(1);
}

/** What the terminal types when it opens: a project that depends on the package, and a REPL when it can be required. */
export function getTerminalSetup(registry: RegistryData, name: string, version: string) {
  const steps = [`yarn init`, `yarn add ${name}@${version}`];

  // The sandbox has no Node.js of its own: `yarn node` runs the one of the
  // project (from its .node-version), with the dependencies resolvable.
  if (typeof registry.versions[version]?.main === `string`)
    steps.push(`yarn node -i -e "Object.assign(globalThis, require('${name}'))"`);

  return steps;
}

function diffFileLists(files: Array<FileEntry>, baseFiles: Array<FileEntry>) {
  const changes = new Map<string, Change>();

  const baseByPath = new Map(baseFiles.map(file => [file.name, file.hash]));
  const filePaths = new Set(files.map(file => file.name));

  for (const file of files) {
    const baseHash = baseByPath.get(file.name);

    if (baseHash === undefined) {
      changes.set(file.name, `added`);
    } else if (baseHash !== file.hash) {
      changes.set(file.name, `modified`);
    }
  }

  for (const file of baseFiles)
    if (!filePaths.has(file.name))
      changes.set(file.name, `removed`);

  return changes;
}

function usePrettified(text: string | null, path: string | null, enabled: boolean) {
  const [state, setState] = useState<{source: string, path: string, result: string} | null>(null);

  const active = enabled && text !== null && path !== null && canPrettify(path);

  useEffect(() => {
    if (!active)
      return undefined;

    let cancelled = false;

    formatWithPrettier(text!, path!).then(result => {
      if (!cancelled) {
        setState({source: text!, path: path!, result});
      }
    });

    return () => {
      cancelled = true;
    };
  }, [active, text, path]);

  if (!active)
    return {text, pending: false};

  const done = state !== null && state.source === text && state.path === path;
  return {text: done ? state.result : null, pending: !done};
}

function PackageTree({nodes, depth, ...props}: {
  activePath: string | null;
  changes: Map<string, Change> | null;
  depth: number;
  expanded: ReadonlySet<string>;
  icons: PlaygroundIcons;
  nodes: Array<TreeNode>;
  onOpen: (path: string) => void;
  onToggle: (path: string) => void;
}) {
  const {activePath, changes, expanded, icons, onOpen, onToggle} = props;

  return nodes.map(node => {
    // Folders show their chevron where files show their icon, as in the
    // playground.
    const style = {paddingLeft: 10 + depth * 14};

    if (node.children) {
      const isExpanded = expanded.has(node.path);

      return (
        <li key={node.path} role={`none`}>
          <button type={`button`} role={`treeitem`} aria-expanded={isExpanded} className={`pg-tree-item`} style={style} onClick={() => onToggle(node.path)}>
            <span className={`pg-tree-chevron`} aria-hidden={`true`}>
              <OctIcon icon={isExpanded ? icons.chevronDown : icons.chevronRight} size={12}/>
            </span>
            <span className={`pg-tree-label`}>{node.name}</span>
          </button>

          {isExpanded && (
            <ul role={`group`}>
              <PackageTree {...props} nodes={node.children} depth={depth + 1}/>
            </ul>
          )}
        </li>
      );
    }

    const change = changes?.get(node.path);

    return (
      <li key={node.path} role={`none`}>
        <button
          type={`button`}
          role={`treeitem`}
          aria-selected={activePath === node.path}
          className={`pg-tree-item`}
          data-change={change}
          style={style}
          title={node.size != null ? `${node.path} · ${formatBytes(node.size)}` : node.path}
          onClick={() => onOpen(node.path)}
        >
          <FileIcon icons={icons} path={node.path}/>
          <span className={`pg-tree-label`}>{node.name}</span>
          {change ? (
            <span className={`pkg-tree-change`} aria-label={change}>{CHANGE_LETTERS[change]}</span>
          ) : node.size != null && (
            <span className={`pkg-tree-meta`}>{formatBytes(node.size)}</span>
          )}
        </button>
      </li>
    );
  });
}

function VersionsPane({registry, version, base, onCompare, onSelect}: {
  registry: RegistryData;
  version: string;
  /** The version compared with, when it's one of this package. */
  base: string | null;
  onCompare: (version: string | null) => void;
  onSelect: (version: string) => void;
}) {
  const [filter, setFilter] = useState(``);
  const [showPrereleases, setShowPrereleases] = useState(false);

  const infos = getVersionInfos(registry);
  const hiddenCount = infos.filter(info => !isListedByDefault(info)).length;

  const listed = infos.filter(info => {
    if (filter)
      return info.version.includes(filter.trim());

    return showPrereleases || isListedByDefault(info) || info.version === version || info.version === base;
  });

  return (
    <>
      <div className={`pkg-pane-filter`}>
        <input
          type={`search`}
          value={filter}
          placeholder={`Filter ${infos.length} versions`}
          aria-label={`Filter versions`}
          onChange={event => setFilter(event.target.value)}
        />
      </div>

      <ul className={`pkg-version-list`} aria-label={`Versions`}>
        {listed.map(info => {
          const isCurrent = info.version === version;
          const isBase = info.version === base;

          return (
            <li key={info.version} className={`pkg-version-row`} data-current={isCurrent || undefined} data-base={isBase || undefined}>
              <button type={`button`} className={`pkg-version-select`} aria-current={isCurrent || undefined} onClick={() => onSelect(info.version)} title={info.date ? new Date(info.date).toLocaleString(`en-US`) : undefined}>
                <span className={`pkg-version-number`}>{info.version}</span>
                {info.tags.map(tag => <span key={tag} className={`pkg-tag`} data-tag={tag}>{tag}</span>)}
                {info.deprecated && <span className={`pkg-tag`} data-tag={`deprecated`} title={info.deprecated}>deprecated</span>}
                <span className={`pkg-version-ago`}>{info.date ? timeAgo(info.date) : ``}</span>
              </button>

              {!isCurrent && (
                <button
                  type={`button`}
                  className={`pkg-version-compare`}
                  aria-pressed={isBase}
                  title={isBase ? `Stop comparing with ${info.version}` : `Compare ${version} with ${info.version}`}
                  onClick={() => onCompare(isBase ? null : info.version)}
                >
                  {isBase ? `Base` : `Compare`}
                </button>
              )}
            </li>
          );
        })}

        {listed.length === 0 && <li className={`pkg-pane-empty`}>No version matches</li>}
      </ul>

      {hiddenCount > 0 && !filter && (
        <label className={`pkg-pane-footer`}>
          <input type={`checkbox`} checked={showPrereleases} onChange={event => setShowPrereleases(event.target.checked)}/>
          Show {hiddenCount} pre-release{hiddenCount === 1 ? `` : `s`}
        </label>
      )}
    </>
  );
}

export default function PackageWorkspace({registry, name, version, urlVersion, base, file, mode}: {
  registry: RegistryData;
  name: string;
  version: string;
  /** The version as the URL has it; links leave it out when it does. */
  urlVersion: string | null;
  base: CompareBase | null;
  /** The file shown in the editor, if any. */
  file: string | null;
  /** In `playground` mode, the terminal is open and has the editor area to itself. */
  mode: `files` | `playground`;
}) {
  const {playgroundIcons: icons, yarn} = usePackageContext();
  const nav = usePackageNavigate();

  const baseName = base ? base.name ?? name : null;
  const baseLabel = base ? (base.name === null ? base.version : `${base.name}@${base.version}`) : null;

  const pathTo = useCallback((overrides: {version?: string, file?: string | null, base?: CompareBase | null, playground?: boolean}) => {
    const nextFile = `file` in overrides ? overrides.file : file;
    const nextBase = `base` in overrides ? overrides.base : base;

    return packagePath(name, {
      // A comparison names both of its sides.
      version: overrides.version ?? urlVersion ?? (nextBase ? version : undefined),
      base: nextBase,
      tab: overrides.playground ? `playground` : `files`,
      filePath: overrides.playground ? null : nextFile,
    });
  }, [name, version, urlVersion, base, file]);

  // ── What's shown ──

  const fileList = useFileList(name, version);
  const baseFileList = useFileList(baseName, base?.version ?? null);

  const files = fileList?.files ?? null;
  const baseFiles = baseFileList?.files ?? null;

  const changes = useMemo(() => {
    return files && baseFiles ? diffFileLists(files, baseFiles) : null;
  }, [files, baseFiles]);

  const tree = useMemo(() => {
    if (!files)
      return null;

    if (!base)
      return buildFileTree(files, name);

    if (!changes || !baseFiles)
      return null;

    // Only what changed is listed, removed files included.
    const changed = [...files, ...baseFiles.filter(entry => changes.get(entry.name) === `removed`)]
      .filter(entry => changes.has(entry.name));

    return buildFileTree(changed, name);
  }, [files, baseFiles, changes, base, name]);

  const fileSizes = useMemo(() => {
    const sizes = new Map<string, number>();

    for (const entry of [...baseFiles ?? [], ...files ?? []])
      sizes.set(entry.name, entry.size);

    return sizes;
  }, [files, baseFiles]);

  const totalSize = files?.reduce((sum, entry) => sum + entry.size, 0) ?? null;

  // ── Layout ──

  const isNarrow = useMediaQuery(NARROW_QUERY);

  const [sidePanes, setSidePanes] = useState<Record<SidePane, boolean>>(() => ({
    explorer: mode !== `playground`,
    versions: false,
  }));

  const [overlay, setOverlay] = useState<SidePane | null>(null);

  const isPaneShown = (pane: SidePane) => isNarrow ? overlay === pane : sidePanes[pane];

  const togglePane = useCallback((pane: SidePane) => {
    if (isNarrow) {
      setOverlay(current => current === pane ? null : pane);
    } else {
      setSidePanes(panes => ({...panes, [pane]: !panes[pane]}));
    }
  }, [isNarrow]);

  const [versionsWidth, setVersionsWidth] = useState(240);
  const [explorerWidth, setExplorerWidth] = useState(260);
  const [panelHeight, setPanelHeight] = useState(() => Math.round(Math.min(360, Math.max(180, window.innerHeight * 0.32))));

  const versionsResizer = useResizer({axis: `x`, direction: 1, min: 180, max: 420, value: versionsWidth, onChange: setVersionsWidth});
  const explorerResizer = useResizer({axis: `x`, direction: 1, min: 160, max: 480, value: explorerWidth, onChange: setExplorerWidth});
  const panelResizer = useResizer({axis: `y`, direction: -1, min: 100, max: 640, value: panelHeight, onChange: setPanelHeight});

  const workbenchRef = useRef<HTMLDivElement>(null);
  const fittedPanelHeight = useFittedPanelHeight(panelHeight, workbenchRef);

  // ── Tabs ──

  const [tabs, setTabs] = useState<Array<string>>(() => file ? [file] : []);

  useEffect(() => {
    if (file === null)
      return;

    setTabs(previous => previous.includes(file) ? previous : [...previous, file]);
  }, [file]);

  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set(file ? ancestorsOf(file) : []));

  // The file shown is revealed in the tree; when comparing, so is everything
  // that changed (there's usually little of it).
  useEffect(() => {
    if (file === null)
      return;

    setExpanded(previous => {
      const missing = ancestorsOf(file).filter(directory => !previous.has(directory));
      return missing.length > 0 ? new Set([...previous, ...missing]) : previous;
    });
  }, [file]);

  useEffect(() => {
    if (!changes || changes.size > 200)
      return;

    setExpanded(previous => new Set([...previous, ...[...changes.keys()].flatMap(ancestorsOf)]));
  }, [changes]);

  const toggleDirectory = useCallback((path: string) => {
    setExpanded(previous => {
      const next = new Set(previous);

      if (!next.delete(path))
        next.add(path);

      return next;
    });
  }, []);

  const openFile = useCallback((path: string) => {
    setOverlay(null);
    nav(pathTo({file: path, playground: false}));
  }, [nav, pathTo]);

  const closeTab = useCallback((path: string) => {
    const index = tabs.indexOf(path);
    const remaining = tabs.filter(tab => tab !== path);

    setTabs(remaining);

    if (path === file) {
      const next = remaining[Math.min(index, remaining.length - 1)] ?? null;
      nav(pathTo({file: next, playground: false}), {replace: true});
    }
  }, [tabs, file, nav, pathTo]);

  // ── Terminal ──

  const terminalRef = useRef<PackageTerminalHandle>(null);

  const [terminalStarted, setTerminalStarted] = useState(mode === `playground`);
  const [showPanel, setShowPanel] = useState(true);
  const [stage, setStage] = useState<BootStage | null>(null);
  const [yarnLabel, setYarnLabel] = useState(() => formatPlaygroundYarn(yarn));

  useEffect(() => {
    if (mode === `playground`) {
      setTerminalStarted(true);
    }
  }, [mode]);

  // The terminal only reads it when it opens.
  const terminalSetup = useMemo(() => getTerminalSetup(registry, name, version), [registry, name, version]);

  const isTerminalMaximized = terminalStarted && (mode === `playground` || file === null);

  const openTerminal = useCallback(() => {
    setTerminalStarted(true);
    setShowPanel(true);
    setOverlay(null);

    // Without a file open, the terminal takes the editor area.
    if (file === null) {
      nav(pathTo({playground: true}));
    } else {
      terminalRef.current?.focus();
    }
  }, [file, nav, pathTo]);

  const toggleTerminalPanel = useCallback(() => {
    if (!terminalStarted || (!showPanel && !isTerminalMaximized)) {
      openTerminal();
    } else if (!isTerminalMaximized) {
      setShowPanel(false);
    }
  }, [terminalStarted, showPanel, isTerminalMaximized, openTerminal]);

  // ── Editor ──

  const activeFile = isTerminalMaximized ? null : file;
  const change = activeFile !== null ? changes?.get(activeFile) ?? null : null;
  const activeSize = activeFile !== null ? fileSizes.get(activeFile) ?? null : null;

  const isMissing = activeFile !== null && files !== null && !base && !files.some(entry => entry.name === activeFile);
  const isTooLarge = activeSize !== null && activeSize > MAX_DISPLAYED_SIZE;
  const isPicture = activeFile !== null && isImage(activeFile);

  const skipContent = isTooLarge || isPicture || isMissing;

  const content = useFileText(name, version, activeFile, {skip: skipContent || change === `removed`});
  const baseContent = useFileText(baseName, base?.version ?? null, base ? activeFile : null, {skip: skipContent || change === `added`});

  const [prettify, setPrettify] = useState(false);
  const shownContent = usePrettified(content.text, activeFile, prettify);
  const shownBaseContent = usePrettified(base ? baseContent.text : null, activeFile, prettify);

  const isBinary = content.text?.includes(`\0`) || baseContent.text?.includes(`\0`);

  const [monacoReady, setMonacoReady] = useState(false);
  const [cursor, setCursor] = useState({column: 1, line: 1});

  const handleMonacoMount = useCallback((instance: any, monaco: any) => {
    setupMonaco(monaco);
    setMonacoReady(true);

    // The diff editor has two; the one with the new content is what's followed.
    const editor = instance.getModifiedEditor?.() ?? instance;
    editor.onDidChangeCursorPosition((event: any) => {
      setCursor({column: event.position.column, line: event.position.lineNumber});
    });
  }, []);

  const siteTheme = useSiteTheme();
  const editorTheme = monacoReady ? `playground-${siteTheme}` : siteTheme === `light` ? `vs` : `vs-dark`;

  const language = activeFile !== null ? langFromPath(activeFile) : null;

  const readme = files ? findReadme(files) : null;
  const quickOpen = [`package.json`, readme, registry.versions[version]?.main?.replace(/^\.\//, ``)]
    .filter((path, index, all): path is string => !!path && all.indexOf(path) === index && !!files?.some(entry => entry.name === path));

  const changeCounts = useMemo(() => {
    const counts: Record<Change, number> = {added: 0, modified: 0, removed: 0};

    for (const kind of changes?.values() ?? [])
      counts[kind]++;

    return counts;
  }, [changes]);

  const editorOptions = {
    contextmenu: false,
    fontFamily: `'JetBrains Mono', ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace`,
    fontSize: 13,
    lineHeight: 20,
    minimap: {enabled: false},
    padding: {top: 12, bottom: 12},
    readOnly: true,
    renderLineHighlight: `line` as const,
    scrollBeyondLastLine: false,
    scrollbar: {horizontalScrollbarSize: 8, verticalScrollbarSize: 8},
  };

  let editorBody: React.ReactNode;

  if (activeFile === null) {
    editorBody = base ? (
      <div className={`pg-editor-empty`}>
        <OctIcon icon={icons.diff} size={28}/>
        <p className={`pkg-empty-title`}>{baseName === name ? `${name} ${base.version} → ${version}` : `${baseLabel} → ${name}@${version}`}</p>
        <p>
          {changes ? (
            changes.size === 0
              ? `The files are the same`
              : <>
                {changes.size} file{changes.size === 1 ? `` : `s`} changed:
                <span className={`pkg-change-count`} data-change={`added`}>{changeCounts.added} added</span>,
                <span className={`pkg-change-count`} data-change={`modified`}>{changeCounts.modified} modified</span>,
                <span className={`pkg-change-count`} data-change={`removed`}>{changeCounts.removed} removed</span>
              </>
          ) : baseFileList?.error ?? fileList?.error ?? `Comparing the files…`}
        </p>
        <p className={`pkg-empty-hint`}>Pick a file in the explorer to see what changed in it.</p>
      </div>
    ) : (
      <div className={`pg-editor-empty`}>
        <OctIcon icon={icons.package} size={28}/>
        <p className={`pkg-empty-title`}>{name}@{version}</p>
        <p>
          {fileList?.error ?? (files && totalSize !== null
            ? `${files.length.toLocaleString(`en-US`)} files, ${formatBytes(totalSize)}`
            : `Listing the files…`)}
        </p>

        <div className={`pkg-empty-actions`}>
          {quickOpen.map(path => (
            <button key={path} type={`button`} className={`pg-button`} onClick={() => openFile(path)}>
              <FileIcon icons={icons} path={path}/>
              {path}
            </button>
          ))}

          <button type={`button`} className={`pg-button`} data-primary={true} onClick={openTerminal}>
            <OctIcon icon={icons.terminal} size={14}/>
            Try it in a terminal
          </button>
        </div>
      </div>
    );
  } else if (isMissing) {
    editorBody = (
      <div className={`pg-editor-empty`}>
        <p>{activeFile} isn't part of {name}@{version}.</p>
      </div>
    );
  } else if (isTooLarge) {
    editorBody = (
      <div className={`pg-editor-empty`}>
        <p>This file is too large ({formatBytes(activeSize!)}) to be displayed in the editor.</p>
        <a className={`pg-button`} href={getFileUrl(name, version, activeFile)} target={`_blank`} rel={`noopener noreferrer`}>Open the raw file</a>
      </div>
    );
  } else if (isPicture) {
    const shownVersion = change === `removed` ? {name: baseName!, version: base!.version} : {name, version};

    editorBody = (
      <div className={`pkg-image-preview`}>
        <img src={getFileUrl(shownVersion.name, shownVersion.version, activeFile)} alt={activeFile}/>
      </div>
    );
  } else if (content.error || baseContent.error) {
    editorBody = (
      <div className={`pg-editor-empty`}>
        <p>Couldn't load {activeFile}</p>
        <p className={`pkg-empty-hint`}>{content.error ?? baseContent.error}</p>
      </div>
    );
  } else if (isBinary) {
    editorBody = (
      <div className={`pg-editor-empty`}>
        <p>This file is binary and can't be displayed in the editor.</p>
        <a className={`pg-button`} href={getFileUrl(name, version, activeFile)} target={`_blank`} rel={`noopener noreferrer`}>Open the raw file</a>
      </div>
    );
  } else if (shownContent.text === null || (base && shownBaseContent.text === null)) {
    editorBody = <div className={`pg-editor-loading`}>{shownContent.pending || shownBaseContent.pending ? `Formatting…` : `Loading ${basename(activeFile)}…`}</div>;
  } else if (base) {
    editorBody = (
      <div className={`pg-editor-mount`}>
        <Suspense fallback={<div className={`pg-editor-loading`}>Loading the editor…</div>}>
          <MonacoDiffEditor
            key={`${activeFile}:${prettify}`}
            height={`100%`}
            language={language!}
            original={shownBaseContent.text!}
            modified={shownContent.text}
            originalModelPath={`${baseName}@${base.version}/${activeFile}${prettify ? `?pretty` : ``}`}
            modifiedModelPath={`${name}@${version}/${activeFile}${prettify ? `?pretty` : ``}`}
            theme={editorTheme}
            onMount={handleMonacoMount}
            options={{...editorOptions, renderSideBySide: !isNarrow, automaticLayout: true}}
          />
        </Suspense>
      </div>
    );
  } else {
    editorBody = (
      <div className={`pg-editor-mount`}>
        <Suspense fallback={<div className={`pg-editor-loading`}>Loading the editor…</div>}>
          <MonacoEditor
            height={`100%`}
            language={language!}
            path={`${name}@${version}/${activeFile}${prettify ? `?pretty` : ``}`}
            value={shownContent.text}
            theme={editorTheme}
            onMount={handleMonacoMount}
            options={{...editorOptions, automaticLayout: true, wordWrap: `on`}}
          />
        </Suspense>
      </div>
    );
  }

  const isExplorerShown = isPaneShown(`explorer`);
  const showBreadcrumbs = activeFile !== null;

  return (
    <main className={`pg-shell`} aria-label={`Files of ${name}@${version}`}>
      <div className={`pg-ide`} data-narrow={isNarrow || undefined}>
        <header className={`pg-titlebar`}>
          <div className={`pg-titlebar-brand`}>
            <PackageLink to={packagePath(name, {version: urlVersion ?? undefined})} className={`pkg-titlebar-back`} title={`Back to the page of ${name}`}>
              <OctIcon icon={icons.arrowLeft} size={14}/>
              <span>{name}</span>
            </PackageLink>
          </div>

          <div className={`pg-titlebar-center`}>
            <button
              type={`button`}
              className={`pg-command-center pkg-command-center`}
              aria-pressed={isPaneShown(`versions`)}
              title={`Pick another version`}
              onClick={() => togglePane(`versions`)}
            >
              <OctIcon icon={base ? icons.diff : icons.versions} size={13}/>
              <span className={`pg-command-center-label`}>
                {base
                  ? baseName === name ? `${name} ${base.version} → ${version}` : `${baseLabel} → ${name}@${version}`
                  : `${name}@${version}`}
              </span>
              <OctIcon icon={icons.chevronDown} size={12}/>
            </button>

            {base && (
              <IconButton icon={icons.x} label={`Stop comparing`} size={14} onClick={() => nav(pathTo({base: null}))}/>
            )}
          </div>

          <div className={`pkg-titlebar-actions`}>
            <PackageLink className={`pkg-titlebar-link`} to={packagePath(name, {version, base, tab: `compare`})}>
              <OctIcon icon={icons.diff} size={13}/>
              <span>{base ? `Summary` : `Compare`}</span>
            </PackageLink>
          </div>
        </header>

        <div className={`pg-body`}>
          <nav className={`pg-activitybar`} aria-label={`Views`}>
            <button type={`button`} className={`pg-activity`} aria-label={`Explorer`} aria-pressed={isExplorerShown} title={`Explorer`} onClick={() => togglePane(`explorer`)}>
              <OctIcon icon={icons.explorer} size={22}/>
            </button>

            <button type={`button`} className={`pg-activity`} aria-label={`Versions`} aria-pressed={isPaneShown(`versions`)} title={`Versions`} onClick={() => togglePane(`versions`)}>
              <OctIcon icon={icons.versions} size={22}/>
            </button>

            <button
              type={`button`}
              className={`pg-activity`}
              aria-label={`Terminal`}
              aria-pressed={terminalStarted && (showPanel || isTerminalMaximized)}
              title={terminalStarted ? `Terminal` : `Open a terminal with ${name} installed`}
              onClick={toggleTerminalPanel}
            >
              <OctIcon icon={icons.terminal} size={22}/>
            </button>
          </nav>

          <aside className={`pg-side pkg-versions-pane`} hidden={!isPaneShown(`versions`)} style={{width: versionsWidth}} aria-label={`Versions`}>
            <header className={`pg-side-header`}>
              <span className={`pg-side-title`}>Versions</span>
              <IconButton icon={icons.x} label={`Hide the versions`} size={14} onClick={() => togglePane(`versions`)}/>
            </header>

            <div className={`pg-side-body pkg-versions-body`}>
              <VersionsPane
                registry={registry}
                version={version}
                base={base && base.name === null ? base.version : null}
                onSelect={selected => {
                  setOverlay(null);
                  nav(pathTo({version: selected, base: base?.version === selected && base.name === null ? null : base}));
                }}
                onCompare={compared => nav(pathTo({base: compared === null ? null : {name: null, version: compared}}))}
              />
            </div>

            <div {...versionsResizer} data-edge={`right`}/>
          </aside>

          <div
            ref={workbenchRef}
            className={`pg-workbench`}
            data-terminal-maximized={isTerminalMaximized || undefined}
            style={{[`--pg-explorer-width` as string]: isExplorerShown && !isNarrow ? `${explorerWidth}px` : `0px`}}
          >
            <aside className={`pg-side pg-explorer`} hidden={!isExplorerShown} aria-label={`Explorer`}>
              <header className={`pg-side-header`}>
                <span className={`pg-side-title`}>{base ? `Changes` : `${name}@${version}`}</span>
                <span className={`pg-side-meta`}>
                  {base ? changes?.size ?? `…` : files?.length.toLocaleString(`en-US`) ?? `…`}
                </span>
              </header>

              <div className={`pg-side-body`}>
                {tree ? (
                  tree.children?.length ? (
                    <ul className={`pg-tree`} role={`tree`} aria-label={base ? `Changed files` : `Files`}>
                      <PackageTree
                        nodes={tree.children}
                        depth={0}
                        activePath={activeFile}
                        changes={changes}
                        expanded={expanded}
                        icons={icons}
                        onOpen={openFile}
                        onToggle={toggleDirectory}
                      />
                    </ul>
                  ) : (
                    <p className={`pkg-pane-empty`}>{base ? `No file changed` : `No files`}</p>
                  )
                ) : (
                  <p className={`pkg-pane-empty`}>{fileList?.error ?? baseFileList?.error ?? `Listing the files…`}</p>
                )}
              </div>

              <div {...explorerResizer} data-edge={`right`}/>
            </aside>

            <div className={`pg-tabs`} role={`tablist`} aria-label={`Open views`}>
              {terminalStarted && (
                <div className={`pg-tab`} data-active={isTerminalMaximized || undefined}>
                  <button type={`button`} role={`tab`} aria-selected={isTerminalMaximized} className={`pg-tab-select`} onClick={() => nav(pathTo({playground: true}))}>
                    <span className={`pg-file-icon`} aria-hidden={`true`}>
                      <OctIcon icon={icons.terminal} size={13}/>
                    </span>
                    <span className={`pg-tab-label`}>Terminal</span>
                  </button>
                </div>
              )}

              {tabs.map(path => {
                const isActive = path === activeFile;
                const tabChange = changes?.get(path);

                return (
                  <div key={path} className={`pg-tab`} data-active={isActive || undefined} data-change={tabChange} title={path}>
                    <button type={`button`} role={`tab`} aria-selected={isActive} className={`pg-tab-select`} onClick={() => openFile(path)}>
                      <FileIcon icons={icons} path={path}/>
                      <span className={`pg-tab-label`}>{basename(path)}</span>
                      {path.includes(`/`) && <span className={`pg-tab-detail`}>{path.slice(0, path.lastIndexOf(`/`))}</span>}
                    </button>

                    <button type={`button`} className={`pg-tab-close`} aria-label={`Close ${basename(path)}`} onClick={() => closeTab(path)}>
                      <OctIcon icon={icons.x} size={12}/>
                    </button>
                  </div>
                );
              })}
            </div>

            <section className={`pg-editor`} hidden={isTerminalMaximized} aria-label={`Editor`}>
              {showBreadcrumbs && (
                <div className={`pg-breadcrumbs`} aria-label={`File path`}>
                  {[`${name}@${version}`, ...activeFile!.split(`/`)].map((segment, index, segments) => (
                    <span key={index} className={`pg-breadcrumb`}>
                      {index === segments.length - 1 && <FileIcon icons={icons} path={activeFile!}/>}
                      {segment}
                      {index < segments.length - 1 && <OctIcon icon={icons.chevronRight} size={11}/>}
                    </span>
                  ))}

                  {change && <span className={`pkg-breadcrumb-change`} data-change={change}>{change}</span>}

                  <span className={`pkg-breadcrumbs-actions`}>
                    {canPrettify(activeFile!) && !isTooLarge && (
                      <button type={`button`} className={`pkg-breadcrumb-button`} aria-pressed={prettify} title={`Format the code with Prettier, for minified files`} onClick={() => setPrettify(!prettify)}>
                        <OctIcon icon={icons.code} size={12}/>
                        Prettify
                      </button>
                    )}

                    {change !== `removed` && (
                      <a className={`pkg-breadcrumb-button`} href={getFileUrl(name, version, activeFile!)} target={`_blank`} rel={`noopener noreferrer`} title={`Open the file as served by jsDelivr`}>
                        <OctIcon icon={icons.linkExternal} size={12}/>
                        Raw
                      </a>
                    )}
                  </span>
                </div>
              )}

              <div className={`pg-editor-body`}>
                {editorBody}
              </div>
            </section>

            {/* As in the playground, the terminal is never unmounted or moved
                around in the DOM: it's laid out under the editor, or in place
                of it. */}
            {terminalStarted && (
              <section className={`pg-panel`} hidden={!showPanel && !isTerminalMaximized} style={{height: fittedPanelHeight}} aria-label={`Terminal`}>
                <div {...panelResizer} data-edge={`top`}/>

                <header className={`pg-panel-header`}>
                  <span className={`pg-panel-tab`} data-active={true}>Terminal</span>

                  <IconButton icon={icons.trash} label={`Kill the terminal and start a new one`} size={14} onClick={() => terminalRef.current?.restart()}/>
                  <IconButton icon={icons.maximize} label={`Open the terminal in a tab`} size={14} onClick={() => nav(pathTo({playground: true}))}/>
                  <IconButton icon={icons.x} label={`Hide the terminal panel`} size={14} onClick={() => setShowPanel(false)}/>
                </header>

                <div className={`pg-panel-body`}>
                  <Suspense fallback={<div className={`pg-editor-loading`}>Loading the terminal…</div>}>
                    <PackageTerminal ref={terminalRef} setup={terminalSetup} yarn={yarn} onStage={setStage} onYarnLabel={setYarnLabel}/>
                  </Suspense>
                </div>
              </section>
            )}
          </div>
        </div>

        <footer className={`pg-statusbar`}>
          {terminalStarted ? (
            <a className={`pg-status-item pg-status-remote`} href={`https://github.com/pithings/unkernel`} target={`_blank`} rel={`noreferrer`} title={`The sandbox is a Linux kernel compiled to WebAssembly, running in this tab`}>
              <OctIcon icon={icons.cpu} size={13}/>
              Unkernel
            </a>
          ) : (
            <a className={`pg-status-item pg-status-remote`} href={`https://www.jsdelivr.com/package/npm/${name}?version=${encodeURIComponent(version)}`} target={`_blank`} rel={`noreferrer`} title={`The files are served by jsDelivr`}>
              <OctIcon icon={icons.package} size={13}/>
              jsDelivr
            </a>
          )}

          {terminalStarted && stage && (
            <span className={`pg-status-item`} role={`status`} data-stage={stage.kind}>{describeStage(stage)}</span>
          )}

          {terminalStarted && <span className={`pg-status-item pg-status-optional`}>Yarn {yarnLabel}</span>}

          {!terminalStarted && files && totalSize !== null && (
            <span className={`pg-status-item pg-status-optional`}>{files.length.toLocaleString(`en-US`)} files · {formatBytes(totalSize)}</span>
          )}

          <span className={`pg-statusbar-spacer`}/>

          {activeFile !== null && (
            <>
              {!isPicture && !isTooLarge && <span className={`pg-status-item pg-status-optional`}>Ln {cursor.line}, Col {cursor.column}</span>}
              {activeSize !== null && <span className={`pg-status-item pg-status-optional`}>{formatBytes(activeSize)}</span>}
              {language && <span className={`pg-status-item`}>{languageLabel(language)}</span>}
            </>
          )}

          <a className={`pg-status-item`} href={`/playground/licenses/unkernel-THIRD-PARTY.md`} target={`_blank`} rel={`noreferrer`} hidden={!terminalStarted}>
            <OctIcon icon={icons.law} size={13}/>
            Licenses
          </a>
        </footer>
      </div>
    </main>
  );
}
