import {lazy, Suspense, useCallback, useEffect, useMemo, useReducer, useRef, useState}             from 'react';

import {applyEdit, getEditPath}                                                                    from '../../playground/edits';
import type {PlaygroundCheck, PlaygroundTutorial}                                                  from '../../playground/types';
import {BrandIcon, OctIcon}                                                                        from '../package/icons';
import type {IconData}                                                                             from '../package/types';

import {Explorer, FileIcon}                                                                        from './Explorer';
import {PlaygroundTerminal}                                                                        from './PlaygroundTerminal';
import type {PlaygroundTerminalHandle}                                                             from './PlaygroundTerminal';
import {TutorialPane}                                                                              from './TutorialPane';
import {TutorialTimeline}                                                                          from './TutorialTimeline';
import {WelcomeDialog}                                                                             from './WelcomeDialog';
import {basename, evaluateCheck, isSameBuffer, languageForPath, readEditorBuffer, readProjectText} from './files';
import type {EditorBuffer}                                                                         from './files';
import type {PlaygroundIcons}                                                                      from './icons';
import {diffLines}                                                                                 from './lineDiff';
import type {LineDiff}                                                                             from './lineDiff';
import {createPlaygroundRuntime}                                                                   from './runtime';
import type {BootStage, ProjectFs}                                                                 from './runtime';
import {useSiteTheme}                                                                              from './theme';
import {formatPlaygroundYarn}                                                                      from './yarn';
import type {PlaygroundYarn}                                                                       from './yarn';

const MonacoEditor = lazy(() => import(`@monaco-editor/react`).then(m => ({default: m.default})));

const COMPLETED_STORAGE_KEY = `yarn-playground:completed`;
const WELCOMED_STORAGE_KEY = `yarn-playground:welcomed`;
const NARROW_QUERY = `(max-width: 960px)`;

type SidePane = `explorer` | `timeline` | `tutorial`;

const LANGUAGE_LABELS: Record<string, string> = {
  css: `CSS`,
  html: `HTML`,
  javascript: `JavaScript`,
  json: `JSON`,
  markdown: `Markdown`,
  plaintext: `Plain Text`,
  shell: `Shell Script`,
  typescript: `TypeScript`,
  yaml: `YAML`,
};

interface Props {
  icons: PlaygroundIcons;
  tutorials: Array<PlaygroundTutorial>;
  /** The Yarn the sandbox runs. */
  yarn: PlaygroundYarn;
}

type EditorState = {
  active: string | null;
  buffers: Record<string, EditorBuffer>;
  tabs: Array<string>;
};

type EditorAction =
  | {type: `close`, path: string}
  | {type: `edit`, path: string, content: string}
  | {type: `open`, path: string, buffer: EditorBuffer}
  | {type: `reset`, buffers: Record<string, EditorBuffer>}
  | {type: `select`, path: string}
  /** What the file system now holds for the given paths; null when a file is gone. */
  | {type: `sync`, updates: Record<string, EditorBuffer | null>};

function closeTab(state: EditorState, path: string): EditorState {
  const index = state.tabs.indexOf(path);
  if (index === -1)
    return state;

  const tabs = state.tabs.filter(tab => tab !== path);
  const {[path]: _closed, ...buffers} = state.buffers;

  const active = state.active === path
    ? tabs[Math.min(index, tabs.length - 1)] ?? null
    : state.active;

  return {active, buffers, tabs};
}

function editorReducer(state: EditorState, action: EditorAction): EditorState {
  switch (action.type) {
    case `open`: {
      return {
        active: action.path,
        buffers: {...state.buffers, [action.path]: action.buffer},
        tabs: state.tabs.includes(action.path) ? state.tabs : [...state.tabs, action.path],
      };
    }

    case `close`: {
      return closeTab(state, action.path);
    }

    case `select`: {
      return state.tabs.includes(action.path) ? {...state, active: action.path} : state;
    }

    case `edit`: {
      const buffer = state.buffers[action.path];

      return buffer && `content` in buffer
        ? {...state, buffers: {...state.buffers, [action.path]: {...buffer, content: action.content}}}
        : state;
    }

    case `sync`: {
      let next = state;

      for (const [path, buffer] of Object.entries(action.updates)) {
        if (!(path in next.buffers))
          continue;

        if (buffer === null) {
          next = closeTab(next, path);
        } else if (!isSameBuffer(next.buffers[path], buffer)) {
          next = {...next, buffers: {...next.buffers, [path]: buffer}};
        }
      }

      return next;
    }

    case `reset`: {
      const tabs = Object.keys(action.buffers);
      return {active: tabs[0] ?? null, buffers: action.buffers, tabs};
    }

    default: {
      return state;
    }
  }
}

function readBuffers(fs: ProjectFs, paths: Array<string>) {
  const buffers: Record<string, EditorBuffer> = {};

  for (const path of paths) {
    const buffer = readEditorBuffer(fs, path);

    if (buffer) {
      buffers[path] = buffer;
    }
  }

  return buffers;
}

function ancestorsOf(path: string) {
  const segments = path.split(`/`).slice(0, -1);
  return segments.map((_, index) => segments.slice(0, index + 1).join(`/`));
}

/** Tabs that share their file name are told apart by their folder. */
function tabDetail(path: string, tabs: Array<string>) {
  const name = basename(path);
  if (!path.includes(`/`) || !tabs.some(tab => tab !== path && basename(tab) === name))
    return null;

  return path.slice(0, -name.length - 1);
}

// Spellings of the same command that the tutorials shouldn't tell apart.
const COMMAND_ALIASES: Record<string, string> = {
  '-A': `--all`,
  '-D': `--dev`,
  '-R': `--recursive`,
};

const CURL_IGNORED_FLAGS = /^(-[fsSL]+|--fail|--silent|--show-error|--location)$/;

function normalizeCommand(line: string) {
  // The shell reports its arguments once it's done with their quotes.
  const words = line.trim().split(/\s+/).map(word => COMMAND_ALIASES[word] ?? word.replace(/^(["'])(.*)\1$/, `$2`));

  // Different curl flag combinations (`-sS`, `-L`, `-fsSL`, ...) and optional
  // scheme all run the same installer when piped to bash.
  if (words[0] === `curl`)
    return words
      .filter((word, index) => index === 0 || !CURL_IGNORED_FLAGS.test(word))
      .map(word => word.replace(/^https?:\/\//, ``))
      .join(` `);


  // Installing is what Yarn does when it isn't asked for anything.
  return words.join(` `) === `yarn` ? `yarn install` : words.join(` `);
}

function initialDirectories(tutorial: PlaygroundTutorial) {
  return new Set(tutorial.files.flatMap(file => ancestorsOf(file.path)));
}

function requestedTutorialId(tutorials: Array<PlaygroundTutorial>) {
  const requested = new URLSearchParams(window.location.search).get(`tutorial`);
  return tutorials.some(tutorial => tutorial.id === requested) ? requested : null;
}

function syncTutorialToUrl(id: string) {
  const url = new URL(window.location.href);
  url.searchParams.set(`tutorial`, id);
  window.history.replaceState(null, ``, url);
}

function loadCompleted(tutorials: Array<PlaygroundTutorial>) {
  try {
    const stored = JSON.parse(window.localStorage.getItem(COMPLETED_STORAGE_KEY) ?? `[]`) as unknown;

    if (Array.isArray(stored)) {
      return new Set(tutorials.map(tutorial => tutorial.id).filter(id => stored.includes(id)));
    }
  } catch {
    // Progress is a nicety; private browsing or a mangled entry starts fresh.
  }

  return new Set<string>();
}

function saveCompleted(completed: ReadonlySet<string>) {
  try {
    window.localStorage.setItem(COMPLETED_STORAGE_KEY, JSON.stringify([...completed]));
  } catch {}
}

function wasWelcomed() {
  try {
    return window.localStorage.getItem(WELCOMED_STORAGE_KEY) !== null;
  } catch {
    // Without storage the welcome shows on every visit, which beats never.
    return false;
  }
}

function saveWelcomed() {
  try {
    window.localStorage.setItem(WELCOMED_STORAGE_KEY, `1`);
  } catch {}
}

function describeStage(stage: BootStage) {
  switch (stage.kind) {
    case `download`:
      return stage.ratio === null ? `Downloading Yarn…` : `Downloading Yarn… ${Math.round(stage.ratio * 100)}%`;

    case `setup`:
      return `Starting the sandbox…`;

    case `ready`:
      return `Sandbox ready`;

    default:
      return `Sandbox failed to start`;
  }
}

function setupMonaco(monaco: any) {
  monaco.editor.defineTheme(`playground-dark`, {
    base: `vs-dark`,
    inherit: true,
    rules: [
      {token: `comment`, foreground: `6872a0`},
      {token: `keyword`, foreground: `c4a0f5`},
      {token: `string`, foreground: `a0dbb0`},
      {token: `number`, foreground: `d4c080`},
      {token: `type`, foreground: `90c8e8`},
      {token: `function`, foreground: `90c8e8`},
    ],
    colors: {
      'editor.background': `#00000000`,
      'editor.foreground': `#d6daf5`,
      'editor.lineHighlightBackground': `#ffffff08`,
      'editorLineNumber.foreground': `#6872a0`,
      'editorLineNumber.activeForeground': `#a8b0d4`,
      'editor.selectionBackground': `#7dd3fc44`,
      'editor.inactiveSelectionBackground': `#ffffff0d`,
      'editorIndentGuide.background': `#ffffff0a`,
      'editorIndentGuide.activeBackground': `#ffffff18`,
      'scrollbarSlider.background': `#a8b0d428`,
      'scrollbarSlider.hoverBackground': `#a8b0d440`,
    },
  });

  // The colors of the site's light syntax tokens, on the --pg-editor of the
  // light theme (the editor itself is transparent).
  monaco.editor.defineTheme(`playground-light`, {
    base: `vs`,
    inherit: true,
    rules: [
      {token: `comment`, foreground: `646e94`},
      {token: `keyword`, foreground: `6731a8`},
      {token: `string`, foreground: `286840`},
      {token: `string.key.json`, foreground: `00648e`},
      {token: `string.value.json`, foreground: `286840`},
      {token: `number`, foreground: `885510`},
      {token: `type`, foreground: `205878`},
      {token: `function`, foreground: `205878`},
    ],
    colors: {
      'editor.background': `#00000000`,
      'editor.foreground': `#0c1030`,
      'editor.lineHighlightBackground': `#0c103008`,
      'editorLineNumber.foreground': `#6b7494`,
      'editorLineNumber.activeForeground': `#252d50`,
      'editor.selectionBackground': `#2763d733`,
      'editor.inactiveSelectionBackground': `#0c103012`,
      'editorIndentGuide.background': `#0c103010`,
      'editorIndentGuide.activeBackground': `#0c103020`,
      'editorBracketHighlight.foreground1': `#6731a8`,
      'editorBracketHighlight.foreground2': `#00648e`,
      'editorBracketHighlight.foreground3': `#885510`,
      'scrollbarSlider.background': `#0c103018`,
      'scrollbarSlider.hoverBackground': `#0c103028`,
    },
  });

  // The editor only sees the files that are opened, so anything relying on
  // the rest of the project (such as imports) would be reported as broken.
  for (const defaults of [monaco.languages.typescript?.typescriptDefaults, monaco.languages.typescript?.javascriptDefaults]) {
    defaults?.setDiagnosticsOptions({noSemanticValidation: true});
  }
}

function useMediaQuery(query: string) {
  const [matches, setMatches] = useState(() => window.matchMedia(query).matches);

  useEffect(() => {
    const media = window.matchMedia(query);
    const update = () => setMatches(media.matches);

    update();
    media.addEventListener(`change`, update);

    return () => media.removeEventListener(`change`, update);
  }, [query]);

  return matches;
}

/**
 * Returns the props of a separator that resizes a pane when dragged.
 * `direction` is 1 when dragging towards the bottom/right grows the pane.
 */
function useResizer({axis, direction, max, min, onChange, value}: {
  axis: `x` | `y`;
  direction: 1 | -1;
  max: number;
  min: number;
  onChange: (value: number) => void;
  value: number;
}) {
  const startRef = useRef<{position: number, value: number} | null>(null);

  return {
    role: `separator`,
    'aria-orientation': axis === `x` ? `vertical` as const : `horizontal` as const,
    className: `pg-resizer`,
    'data-axis': axis,

    onPointerDown: (event: React.PointerEvent<HTMLDivElement>) => {
      event.preventDefault();
      event.currentTarget.setPointerCapture(event.pointerId);

      startRef.current = {position: axis === `x` ? event.clientX : event.clientY, value};
    },

    onPointerMove: (event: React.PointerEvent<HTMLDivElement>) => {
      const start = startRef.current;
      if (!start)
        return;

      const delta = (axis === `x` ? event.clientX : event.clientY) - start.position;
      onChange(Math.min(max, Math.max(min, start.value + delta * direction)));
    },

    onPointerUp: () => {
      startRef.current = null;
    },
  };
}

function IconButton({active, icon, label, onClick, size = 16}: {
  active?: boolean;
  icon: IconData;
  label: string;
  onClick: () => void;
  size?: number;
}) {
  return (
    <button type={`button`} className={`pg-icon-button`} aria-label={label} aria-pressed={active} title={label} onClick={onClick}>
      <OctIcon icon={icon} size={size} />
    </button>
  );
}

export function PlaygroundWorkspace({icons, tutorials, yarn}: Props) {
  // This component renders with client:only, so the ?tutorial= deep link can
  // be read right away: the sandbox is only ever seeded with one project.
  const [tutorialId, setTutorialId] = useState(() => requestedTutorialId(tutorials) ?? tutorials[0].id);

  const tutorialIndex = Math.max(0, tutorials.findIndex(tutorial => tutorial.id === tutorialId));
  const tutorial = tutorials[tutorialIndex];

  const [stage, setStage] = useState<BootStage>({kind: `download`, ratio: null});

  // Which Yarn the sandbox ends up with is only known once it's downloaded.
  const [versionLabel, setVersionLabel] = useState(() => formatPlaygroundYarn(yarn));

  const terminalRef = useRef<PlaygroundTerminalHandle>(null);
  const openFileRef = useRef<(path: string) => void>(() => {});

  const [runtime] = useState(() => {
    const runtime = createPlaygroundRuntime({
      onOpenFile: path => openFileRef.current(path),
      onStage: setStage,
      onYarnLabel: setVersionLabel,
      yarn,
    });

    runtime.loadProject(tutorial.files, {init: tutorial.init});

    return runtime;
  });

  useEffect(() => {
    runtime.start();

    return () => runtime.dispose();
  }, [runtime]);

  const [editor, dispatch] = useReducer(editorReducer, null, (): EditorState => {
    const buffers = readBuffers(runtime.fs, tutorial.open);
    const tabs = Object.keys(buffers);

    return {active: tabs[0] ?? null, buffers, tabs};
  });

  const [expanded, setExpanded] = useState(() => initialDirectories(tutorial));
  const [completed, setCompleted] = useState(() => loadCompleted(tutorials));

  // First-time visitors are told what they're looking at before they start.
  const [isWelcomeOpen, setIsWelcomeOpen] = useState(() => !wasWelcomed());

  const closeWelcome = useCallback(() => {
    saveWelcomed();
    setIsWelcomeOpen(false);
  }, []);

  // How far the user got into the current tutorial; its text is revealed one
  // step at a time.
  const [completedSteps, setCompletedSteps] = useState(0);

  // The step the user asked to jump to, if any: the ones before it are
  // being done for them, one after the other.
  const [fastForwardTarget, setFastForwardTarget] = useState<number | null>(null);

  const monacoEditorRef = useRef<any>(null);
  const isSyncingEditorRef = useRef(false);

  // The paths git ignores, shown as such in the explorer.
  const [ignoredPaths, setIgnoredPaths] = useState<ReadonlySet<string>>(() => new Set());

  // Bumped whenever the project folder changes, to re-read what's derived
  // from it (the explorer, the goals).
  const [fsVersion, setFsVersion] = useState(0);

  // Editor models are keyed by path; tutorials reuse the same paths, so each
  // gets its own namespace.
  const [projectGeneration, setProjectGeneration] = useState(0);

  const [cursor, setCursor] = useState({column: 1, line: 1});
  const [monacoReady, setMonacoReady] = useState(false);

  // Bumped each time an editor is mounted, for what's drawn on top of it.
  const [editorGeneration, setEditorGeneration] = useState(0);

  // What the edits made on the user's behalf changed, by file, shown in the
  // editor until the file changes again. The revision is the one of the
  // buffer the lines were computed for.
  const [annotations, setAnnotations] = useState<Record<string, {diff: LineDiff, revision: number}>>({});
  const annotationToRevealRef = useRef<string | null>(null);

  const isNarrow = useMediaQuery(NARROW_QUERY);

  // The panes around the editor. They sit side by side when there's room for
  // them; on narrow screens they turn into overlays, shown one at a time.
  const [sidePanes, setSidePanes] = useState<Record<SidePane, boolean>>(() => ({
    explorer: true,
    timeline: window.innerWidth >= 1280,
    tutorial: true,
  }));

  const [overlay, setOverlay] = useState<SidePane | null>(`tutorial`);

  const isPaneShown = (pane: SidePane) => isNarrow ? overlay === pane : sidePanes[pane];

  const togglePane = useCallback((pane: SidePane) => {
    if (isNarrow) {
      setOverlay(current => current === pane ? null : pane);
    } else {
      setSidePanes(panes => ({...panes, [pane]: !panes[pane]}));
    }
  }, [isNarrow]);

  const revealWorkbench = useCallback(() => {
    setOverlay(null);
  }, []);

  // The terminal lives in the panel under the editor; selecting its tab gives
  // it the whole editor area instead. It also takes over when no file is
  // opened, rather than leaving that area empty.
  const [showPanel, setShowPanel] = useState(true);
  const [terminalTabSelected, setTerminalTabSelected] = useState(true);

  const [timelineWidth, setTimelineWidth] = useState(230);
  const [tutorialWidth, setTutorialWidth] = useState(380);
  const [explorerWidth, setExplorerWidth] = useState(200);
  const [panelHeight, setPanelHeight] = useState(() => Math.round(Math.min(360, Math.max(180, window.innerHeight * 0.32))));

  useEffect(() => {
    let frame: number | null = null;
    const dirty = new Set<string>();

    const flush = () => {
      frame = null;

      // A file the editor is writing goes through states that aren't worth
      // showing (it's emptied first), and ends up as the editor has it.
      const updates: Record<string, EditorBuffer | null> = {};
      for (const path of dirty)
        if (!runtime.isWriting(path))
          updates[path] = readEditorBuffer(runtime.fs, path);

      dirty.clear();

      setFsVersion(version => version + 1);
      dispatch({type: `sync`, updates});
    };

    const unsubscribe = runtime.fs.onChange(change => {
      dirty.add(change.path.slice(1));

      if (change.type === `rename` && change.to)
        dirty.add(change.to.slice(1));

      frame ??= requestAnimationFrame(flush);
    });

    return () => {
      unsubscribe();

      if (frame !== null) {
        cancelAnimationFrame(frame);
      }
    };
  }, [runtime]);

  const openFile = useCallback((path: string) => {
    const buffer = readEditorBuffer(runtime.fs, path);
    if (!buffer)
      return null;

    dispatch({type: `open`, path, buffer});
    setTerminalTabSelected(false);

    setExpanded(previous => {
      const missing = ancestorsOf(path).filter(directory => !previous.has(directory));
      return missing.length > 0 ? new Set([...previous, ...missing]) : previous;
    });

    // The file may just have been created by the page (`code new-file`).
    setFsVersion(version => version + 1);

    revealWorkbench();

    return buffer;
  }, [revealWorkbench, runtime]);

  openFileRef.current = openFile;

  const toggleDirectory = useCallback((path: string) => {
    setExpanded(previous => {
      const next = new Set(previous);

      if (!next.delete(path))
        next.add(path);

      return next;
    });
  }, []);

  const handleEditorChange = useCallback((path: string, content: string) => {
    // The editor being brought in line with the file isn't an edit.
    if (isSyncingEditorRef.current)
      return;

    dispatch({type: `edit`, path, content});

    // The lines an edit was shown on aren't where they were anymore.
    setAnnotations(previous => {
      if (!(path in previous))
        return previous;

      const {[path]: _, ...rest} = previous;
      return rest;
    });

    // What's derived from the project folder is read again once the write
    // has reached it.
    runtime.writeFile(path, content).then(() => {
      setFsVersion(version => version + 1);
    });
  }, [runtime]);

  /**
   * Makes the edit a check is about. An edit the file is in no state to take
   * (a manifest that doesn't parse anymore, a line that's gone) is made to
   * the file the tutorial started with instead.
   */
  const applyCheck = useCallback(async (check: PlaygroundCheck, {reveal}: {reveal: boolean}) => {
    const path = getEditPath(check);
    const before = readProjectText(runtime.fs, path);

    const content = applyEdit(before, check)
      ?? applyEdit(tutorial.files.find(file => file.path === path)?.content ?? null, check);

    if (content === null)
      return;

    await runtime.writeFile(path, content);

    if (!reveal) {
      dispatch({type: `sync`, updates: {[path]: readEditorBuffer(runtime.fs, path)}});
      setFsVersion(version => version + 1);

      return;
    }

    // The file is brought up with what changed in it pointed out, the way a
    // diff would.
    const buffer = openFile(path);

    if (buffer && `content` in buffer) {
      annotationToRevealRef.current = path;
      setAnnotations(previous => ({...previous, [path]: {diff: diffLines(before ?? ``, content), revision: buffer.revision}}));
    }
  }, [openFile, runtime, tutorial]);

  const selectTutorial = useCallback((id: string) => {
    const next = tutorials.find(tutorial => tutorial.id === id);
    if (!next)
      return;

    runtime.loadProject(next.files, {init: next.init});

    setTutorialId(id);
    setProjectGeneration(generation => generation + 1);
    setExpanded(initialDirectories(next));
    setFsVersion(version => version + 1);
    setCompletedSteps(0);
    setFastForwardTarget(null);
    setTerminalTabSelected(true);
    setAnnotations({});

    dispatch({type: `reset`, buffers: readBuffers(runtime.fs, next.open)});

    terminalRef.current?.restart();
    syncTutorialToUrl(id);

    // What was just picked is what should be shown next, whether the text
    // was hidden or (on narrow screens) covered by the list of tutorials.
    setSidePanes(panes => panes.tutorial ? panes : {...panes, tutorial: true});
    setOverlay(`tutorial`);
  }, [runtime, tutorials]);

  const checkResults = useMemo(() => {
    return Object.fromEntries(tutorial.checks.map(check => [check.id, evaluateCheck(runtime.fs, check)]));
  }, [fsVersion, runtime, tutorial]);

  const currentStep = tutorial.steps[completedSteps] ?? null;

  // Steps that don't end with a command are done once their checks pass
  // (right away for those that have none, such as a conclusion).
  useEffect(() => {
    if (currentStep && currentStep.command === null && currentStep.checks.every(id => checkResults[id])) {
      setCompletedSteps(completedSteps + 1);
    }
  }, [checkResults, completedSteps, currentStep]);

  // The others wait for their command to be run in the terminal, whether it
  // was typed or started from its button. An edit the step asks for has to
  // be there by then: running the command first doesn't count.
  const handleCommand = (line: string, exitCode: number) => {
    const command = currentStep?.command;
    if (!command || normalizeCommand(line) !== normalizeCommand(command.line))
      return;

    if (exitCode !== 0 && !command.mayFail) {
      // Something went wrong; better to leave the user look at it than to
      // pile more commands on top.
      setFastForwardTarget(null);
      return;
    }

    const pendingChecks = tutorial.checks.filter(check => {
      return currentStep.checks.includes(check.id) && !evaluateCheck(runtime.fs, check);
    });

    if (pendingChecks.length === 0) {
      setCompletedSteps(completedSteps + 1);
    }
  };

  const markCompleted = useCallback((id: string) => {
    setCompleted(previous => {
      if (previous.has(id))
        return previous;

      const next = new Set(previous).add(id);
      saveCompleted(next);

      return next;
    });
  }, []);

  useEffect(() => {
    if (completedSteps >= tutorial.steps.length) {
      markCompleted(tutorial.id);
    }
  }, [completedSteps, markCompleted, tutorial]);

  const isSandboxReady = stage.kind === `ready`;

  useEffect(() => {
    if (!isSandboxReady)
      return undefined;

    let cancelled = false;

    // Debounced: installs change thousands of files in a row.
    const timer = setTimeout(async () => {
      const paths = await runtime.listIgnoredPaths();

      if (!cancelled) {
        setIgnoredPaths(new Set(paths));
      }
    }, 400);

    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [fsVersion, isSandboxReady, runtime]);

  const previousTutorial = tutorials[tutorialIndex - 1];
  const nextTutorial = tutorials[tutorialIndex + 1];

  const goToPrevious = previousTutorial
    ? () => selectTutorial(previousTutorial.id)
    : null;

  const goToNext = nextTutorial
    ? () => selectTutorial(nextTutorial.id)
    : null;

  const runCommand = useCallback((command: string, options?: {interrupt?: {until: string | null} | null}) => {
    setShowPanel(true);
    setTerminalTabSelected(true);
    revealWorkbench();

    terminalRef.current?.run(command, options);
  }, [revealWorkbench]);

  // Fast-forwarding does what the user would: the edits the step to work
  // on asks for, then its command, typed into the terminal (and stopped with
  // Ctrl+C when it keeps running). Each step completes the way it normally
  // does, which brings up the next one.
  const fastForwardedStepRef = useRef<string | null>(null);
  const isApplyingChecksRef = useRef(false);

  useEffect(() => {
    if (fastForwardTarget === null)
      return;

    if (!currentStep || completedSteps >= fastForwardTarget) {
      setFastForwardTarget(null);
      return;
    }

    if (!isSandboxReady || isApplyingChecksRef.current)
      return;

    const pendingChecks = tutorial.checks.filter(check => {
      return currentStep.checks.includes(check.id) && !checkResults[check.id];
    });

    if (pendingChecks.length > 0) {
      isApplyingChecksRef.current = true;

      // One at a time: several may be about the same file.
      (async () => {
        try {
          for (const check of pendingChecks) {
            await applyCheck(check, {reveal: false});
          }
        } finally {
          isApplyingChecksRef.current = false;
        }
      })();

      return;
    }

    const stepKey = `${projectGeneration}/${completedSteps}`;

    if (currentStep.command && fastForwardedStepRef.current !== stepKey) {
      fastForwardedStepRef.current = stepKey;
      runCommand(currentStep.command.line, {interrupt: currentStep.command.interactive});
    }
  }, [applyCheck, checkResults, completedSteps, currentStep, fastForwardTarget, isSandboxReady, projectGeneration, runCommand, tutorial]);

  const handleMonacoMount = useCallback((instance: any, monaco: any) => {
    monacoEditorRef.current = instance;

    setupMonaco(monaco);
    setMonacoReady(true);
    setEditorGeneration(generation => generation + 1);

    instance.onDidChangeCursorPosition((event: any) => {
      setCursor({column: event.position.column, line: event.position.lineNumber});
    });
  }, []);

  const timelineResizer = useResizer({axis: `x`, direction: 1, min: 170, max: 400, value: timelineWidth, onChange: setTimelineWidth});
  const tutorialResizer = useResizer({axis: `x`, direction: 1, min: 260, max: 640, value: tutorialWidth, onChange: setTutorialWidth});
  const explorerResizer = useResizer({axis: `x`, direction: 1, min: 140, max: 420, value: explorerWidth, onChange: setExplorerWidth});
  const panelResizer = useResizer({axis: `y`, direction: -1, min: 100, max: 640, value: panelHeight, onChange: setPanelHeight});

  const activePath = editor.active;
  const activeBuffer = activePath === null ? null : editor.buffers[activePath] ?? null;

  // The editor owns what's typed in it: feeding it its own content back
  // through React would undo the keystrokes that came in before a render
  // was committed. Only what was read from the project folder (a file that
  // changed behind its back, a tab that's shown again) is written into it.
  const activeContent = activeBuffer !== null && `content` in activeBuffer ? activeBuffer.content : null;
  const activeRevision = activeBuffer !== null && `content` in activeBuffer ? activeBuffer.revision : null;

  useEffect(() => {
    const model = monacoEditorRef.current?.getModel();
    if (!model || activeContent === null || model.getValue() === activeContent)
      return;

    isSyncingEditorRef.current = true;

    try {
      monacoEditorRef.current.executeEdits(`sync`, [{forceMoveMarkers: true, range: model.getFullModelRange(), text: activeContent}]);
      monacoEditorRef.current.pushUndoStop();
    } finally {
      isSyncingEditorRef.current = false;
    }
    // The content is left out on purpose: typing changes it without changing
    // the revision.
  }, [activePath, activeRevision, monacoReady, projectGeneration]);

  // Runs after the effect above, so that the lines are those of the content
  // the editor now shows.
  const annotationDecorationsRef = useRef<any>(null);
  const annotationZonesRef = useRef<Array<string>>([]);

  const activeAnnotation = activePath !== null && annotations[activePath]?.revision === activeRevision
    ? annotations[activePath].diff
    : null;

  useEffect(() => {
    const instance = monacoEditorRef.current;
    if (!instance?.getModel())
      return;

    annotationDecorationsRef.current?.clear();
    annotationDecorationsRef.current = null;

    instance.changeViewZones((accessor: any) => {
      for (const id of annotationZonesRef.current)
        accessor.removeZone(id);

      annotationZonesRef.current = [];

      // Removed lines aren't in the file anymore: they're shown between
      // its lines, where they were.
      for (const {afterLine, lines} of activeAnnotation?.removed ?? []) {
        const createNode = (className: string, text: (line: string) => string) => {
          const node = document.createElement(`div`);
          node.className = className;

          for (const line of lines) {
            const row = document.createElement(`div`);
            row.textContent = text(line);
            node.appendChild(row);
          }

          return node;
        };

        annotationZonesRef.current.push(accessor.addZone({
          afterLineNumber: afterLine,
          domNode: createNode(`pg-editor-removed`, line => line),
          heightInLines: lines.length,
          marginDomNode: createNode(`pg-editor-removed-margin`, () => `-`),
        }));
      }
    });

    if (activeAnnotation === null)
      return;

    annotationDecorationsRef.current = instance.createDecorationsCollection(activeAnnotation.added.map(({end, start}) => ({
      options: {className: `pg-editor-added`, isWholeLine: true, linesDecorationsClassName: `pg-editor-added-margin`},
      range: {startLineNumber: start, startColumn: 1, endLineNumber: end, endColumn: 1},
    })));

    if (annotationToRevealRef.current !== activePath)
      return;

    annotationToRevealRef.current = null;

    const touched = [
      ...activeAnnotation.added.flatMap(({end, start}) => [start, end]),
      ...activeAnnotation.removed.map(({afterLine}) => Math.max(afterLine, 1)),
    ];

    if (touched.length > 0) {
      instance.revealLinesInCenter(Math.min(...touched), Math.max(...touched));
    }
  }, [activeAnnotation, activePath, editorGeneration, projectGeneration]);

  const activeLanguage = activePath === null ? null : languageForPath(activePath);

  const isTerminalMaximized = terminalTabSelected || activePath === null;
  const isExplorerShown = isPaneShown(`explorer`);

  // Until the themes of the playground are defined, the closest built-in one
  // stands in for them.
  const siteTheme = useSiteTheme();
  const editorTheme = monacoReady ? `playground-${siteTheme}` : siteTheme === `light` ? `vs` : `vs-dark`;

  return (
    <div className={`pg-ide`} data-narrow={isNarrow || undefined}>
      <header className={`pg-titlebar`}>
        <div className={`pg-titlebar-brand`}>
          <span className={`pg-titlebar-logo`} aria-hidden={`true`}>
            <BrandIcon icon={icons.yarn} size={15} />
          </span>
          <span>Yarn Playground</span>
        </div>

        <div className={`pg-titlebar-center`}>
          <button type={`button`} className={`pg-icon-button`} aria-label={`Previous tutorial`} title={`Previous tutorial`} disabled={!goToPrevious} onClick={goToPrevious ?? undefined}>
            <OctIcon icon={icons.arrowLeft} size={14} />
          </button>

          <div className={`pg-command-center`} title={tutorial.description}>
            <OctIcon icon={icons.tutorial} size={13} />
            <span className={`pg-command-center-label`}>{tutorialIndex + 1}. {tutorial.title}</span>
          </div>

          <button type={`button`} className={`pg-icon-button`} aria-label={`Next tutorial`} title={`Next tutorial`} disabled={!goToNext} onClick={goToNext ?? undefined}>
            <OctIcon icon={icons.arrowRight} size={14} />
          </button>
        </div>
      </header>

      <div className={`pg-body`}>
        <nav className={`pg-activitybar`} aria-label={`Views`}>
          <button type={`button`} className={`pg-activity`} aria-label={`Tutorials`} aria-pressed={isPaneShown(`timeline`)} title={`Tutorials`} onClick={() => togglePane(`timeline`)}>
            <OctIcon icon={icons.timeline} size={22} />
          </button>

          <button type={`button`} className={`pg-activity`} aria-label={`Instructions`} aria-pressed={isPaneShown(`tutorial`)} title={`Instructions`} onClick={() => togglePane(`tutorial`)}>
            <OctIcon icon={icons.tutorial} size={22} />
          </button>

          <button type={`button`} className={`pg-activity`} aria-label={`Explorer`} aria-pressed={isExplorerShown} title={`Explorer`} onClick={() => togglePane(`explorer`)}>
            <OctIcon icon={icons.explorer} size={22} />
          </button>

          <button type={`button`} className={`pg-activity`} aria-label={`Terminal panel`} aria-pressed={showPanel} title={`Terminal panel`} onClick={() => setShowPanel(shown => !shown)}>
            <OctIcon icon={icons.terminal} size={22} />
          </button>

          <span className={`pg-activitybar-spacer`} />

          <button type={`button`} className={`pg-activity`} aria-label={`Reset this tutorial`} title={`Reset this tutorial`} onClick={() => selectTutorial(tutorial.id)}>
            <OctIcon icon={icons.reset} size={20} />
          </button>
        </nav>

        <aside className={`pg-side pg-timeline-pane`} hidden={!isPaneShown(`timeline`)} style={{width: timelineWidth}} aria-label={`Tutorials`}>
          <header className={`pg-side-header`}>
            <span className={`pg-side-title`}>Tutorials</span>
            <span className={`pg-side-meta`}>{completed.size}/{tutorials.length}</span>
          </header>

          <div className={`pg-side-body pg-side-body-timeline`}>
            <TutorialTimeline
              completed={completed}
              currentId={tutorial.id}
              icons={icons}
              tutorials={tutorials}
              onSelect={selectTutorial}
            />
          </div>

          <div {...timelineResizer} data-edge={`right`} />
        </aside>

        <aside className={`pg-side pg-tutorial`} hidden={!isPaneShown(`tutorial`)} style={{width: tutorialWidth}} aria-label={`Instructions`}>
          <header className={`pg-side-header`}>
            <span className={`pg-side-title`}>Tutorial {tutorialIndex + 1} of {tutorials.length}</span>
            <IconButton icon={icons.x} label={`Hide the instructions`} size={14} onClick={() => togglePane(`tutorial`)} />
          </header>

          <TutorialPane
            key={tutorial.id}
            checkResults={checkResults}
            completedSteps={completedSteps}
            icons={icons}
            tutorial={tutorial}
            onApplyCheck={id => {
              const check = tutorial.checks.find(check => check.id === id);

              if (!check)
                return;

              // A change that's already there is shown rather than made.
              if (checkResults[id]) {
                openFile(getEditPath(check));
              } else {
                applyCheck(check, {reveal: true});
              }
            }}
            canFastForward={isSandboxReady}
            fastForwardTarget={fastForwardTarget}
            onFastForward={setFastForwardTarget}
            onNext={goToNext}
            onOpenFile={openFile}
            onPrevious={goToPrevious}
            onRunCommand={runCommand}
            onSkipStep={() => setCompletedSteps(completedSteps + 1)}
          />

          <div {...tutorialResizer} data-edge={`right`} />
        </aside>

        <div
          className={`pg-workbench`}
          data-terminal-maximized={isTerminalMaximized || undefined}
          style={{[`--pg-explorer-width` as string]: isExplorerShown && !isNarrow ? `${explorerWidth}px` : `0px`}}
        >
          <aside className={`pg-side pg-explorer`} hidden={!isExplorerShown} aria-label={`Explorer`}>
            <header className={`pg-side-header`}>
              <span className={`pg-side-title`}>Project</span>
            </header>

            <div className={`pg-side-body`}>
              <Explorer
                activePath={isTerminalMaximized ? null : activePath}
                expanded={expanded}
                fs={runtime.fs}
                fsVersion={fsVersion}
                icons={icons}
                ignoredPaths={ignoredPaths}
                onOpenFile={openFile}
                onToggleDirectory={toggleDirectory}
              />
            </div>

            <div {...explorerResizer} data-edge={`right`} />
          </aside>

          <div className={`pg-tabs`} role={`tablist`} aria-label={`Open views`}>
            <div className={`pg-tab`} data-active={isTerminalMaximized || undefined}>
              <button
                type={`button`}
                role={`tab`}
                aria-selected={isTerminalMaximized}
                className={`pg-tab-select`}
                onClick={() => setTerminalTabSelected(true)}
              >
                <span className={`pg-file-icon`} aria-hidden={`true`}>
                  <OctIcon icon={icons.terminal} size={13} />
                </span>
                <span className={`pg-tab-label`}>Terminal</span>
              </button>
            </div>

            {editor.tabs.map(path => {
              const isActive = !isTerminalMaximized && path === activePath;
              const detail = tabDetail(path, editor.tabs);

              return (
                <div key={path} className={`pg-tab`} data-active={isActive || undefined} title={path}>
                  <button
                    type={`button`}
                    role={`tab`}
                    aria-selected={isActive}
                    className={`pg-tab-select`}
                    onClick={() => {
                      dispatch({type: `select`, path});
                      setTerminalTabSelected(false);
                    }}
                  >
                    <FileIcon icons={icons} path={path} />
                    <span className={`pg-tab-label`}>{basename(path)}</span>
                    {detail !== null && <span className={`pg-tab-detail`}>{detail}</span>}
                  </button>

                  <button type={`button`} className={`pg-tab-close`} aria-label={`Close ${basename(path)}`} onClick={() => dispatch({type: `close`, path})}>
                    <OctIcon icon={icons.x} size={12} />
                  </button>
                </div>
              );
            })}
          </div>

          <section className={`pg-editor`} hidden={isTerminalMaximized} aria-label={`Editor`}>
            {activePath !== null && (
              <div className={`pg-breadcrumbs`} aria-label={`File path`}>
                {[`project`, ...activePath.split(`/`)].map((segment, index, segments) => (
                  <span key={index} className={`pg-breadcrumb`}>
                    {index === segments.length - 1 && <FileIcon icons={icons} path={activePath} />}
                    {segment}
                    {index < segments.length - 1 && <OctIcon icon={icons.chevronRight} size={11} />}
                  </span>
                ))}
              </div>
            )}

            <div className={`pg-editor-body`}>
              {activeBuffer !== null && `unsupported` in activeBuffer && (
                <div className={`pg-editor-empty`}>
                  <p>{activeBuffer.unsupported}</p>
                </div>
              )}

              {activePath !== null && activeBuffer !== null && `content` in activeBuffer && (
                <div className={`pg-editor-mount`}>
                  <Suspense fallback={<div className={`pg-editor-loading`}>Loading the editor…</div>}>
                    <MonacoEditor
                      height={`100%`}
                      language={activeLanguage ?? `plaintext`}
                      onChange={value => handleEditorChange(activePath, value ?? ``)}
                      onMount={handleMonacoMount}
                      options={{
                        automaticLayout: true,
                        contextmenu: false,
                        fontFamily: `'JetBrains Mono', ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace`,
                        fontSize: 13,
                        lineHeight: 20,
                        minimap: {enabled: false},
                        padding: {top: 12, bottom: 12},
                        renderLineHighlight: `line`,
                        scrollBeyondLastLine: false,
                        scrollbar: {
                          horizontalScrollbarSize: 8,
                          verticalScrollbarSize: 8,
                        },
                        wordWrap: `on`,
                      }}
                      path={`${projectGeneration}/${activePath}`}
                      theme={editorTheme}
                      defaultValue={activeBuffer.content}
                    />
                  </Suspense>
                </div>
              )}
            </div>
          </section>

          {/* The terminal is never unmounted or moved around in the DOM: the
              panel is either laid out under the editor, or in place of it. */}
          <section className={`pg-panel`} hidden={!showPanel && !isTerminalMaximized} style={{height: panelHeight}} aria-label={`Terminal`}>
            <div {...panelResizer} data-edge={`top`} />

            <header className={`pg-panel-header`}>
              <span className={`pg-panel-tab`} data-active={true}>Terminal</span>

              <IconButton icon={icons.trash} label={`Kill the terminal and start a new one`} size={14} onClick={() => terminalRef.current?.restart()} />
              <IconButton icon={icons.maximize} label={`Open the terminal in a tab`} size={14} onClick={() => setTerminalTabSelected(true)} />
              <IconButton icon={icons.x} label={`Hide the terminal panel`} size={14} onClick={() => setShowPanel(false)} />
            </header>

            <div className={`pg-panel-body`}>
              <PlaygroundTerminal ref={terminalRef} runtime={runtime} stage={stage} versionLabel={versionLabel} onCommand={handleCommand} />
            </div>
          </section>
        </div>
      </div>

      <footer className={`pg-statusbar`}>
        <a className={`pg-status-item pg-status-remote`} href={`https://github.com/pithings/unkernel`} target={`_blank`} rel={`noreferrer`} title={`The sandbox is a Linux kernel compiled to WebAssembly, running in this tab`}>
          <OctIcon icon={icons.cpu} size={13} />
          Unkernel
        </a>

        <span className={`pg-status-item`} role={`status`} data-stage={stage.kind}>
          {describeStage(stage)}
        </span>

        <span className={`pg-status-item pg-status-optional`}>Yarn {versionLabel}</span>

        <span className={`pg-statusbar-spacer`} />

        {!isTerminalMaximized && activeLanguage !== null && (
          <>
            <span className={`pg-status-item pg-status-optional`}>Ln {cursor.line}, Col {cursor.column}</span>
            <span className={`pg-status-item pg-status-optional`}>{LANGUAGE_LABELS[activeLanguage] ?? activeLanguage}</span>
          </>
        )}

        <button type={`button`} className={`pg-status-item`} onClick={() => setIsWelcomeOpen(true)}>
          <OctIcon icon={icons.info} size={13} />
          Welcome
        </button>

        <a className={`pg-status-item`} href={`/playground/licenses/unkernel-THIRD-PARTY.md`} target={`_blank`} rel={`noreferrer`}>
          <OctIcon icon={icons.law} size={13} />
          Licenses
        </a>
      </footer>

      <WelcomeDialog isOpen={isWelcomeOpen} versionLabel={versionLabel} onClose={closeWelcome} />
    </div>
  );
}
