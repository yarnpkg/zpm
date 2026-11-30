import '@xterm/xterm/css/xterm.css';
import {FitAddon}                                           from '@xterm/addon-fit';
import {SearchAddon}                                        from '@xterm/addon-search';
import {WebLinksAddon}                                      from '@xterm/addon-web-links';
import {Terminal, type ITheme}                              from '@xterm/xterm';
import {forwardRef, useEffect, useImperativeHandle, useRef} from 'react';

import {useDaemon}                                          from '../lib/daemon-context';
import {streamTaskOutput}                                   from '../lib/output';
import {useTheme, type Theme}                               from '../lib/theme';

// The palettes of the terminal of the playground (website/src/components/
// playground/PlaygroundTerminal.tsx). Tasks mostly print with these sixteen
// colors, so what they printed follows the theme when it changes.
const DARK_THEME: ITheme = {
  background: `#00000000`,
  black: `#0f172a`,
  blue: `#7dd3fc`,
  brightBlack: `#64748b`,
  brightBlue: `#bae6fd`,
  brightCyan: `#a5f3fc`,
  brightGreen: `#bbf7d0`,
  brightMagenta: `#e9d5ff`,
  brightRed: `#fecaca`,
  brightWhite: `#f8fafc`,
  brightYellow: `#fef08a`,
  cursor: `#00000000`,
  cursorAccent: `#00000000`,
  cyan: `#67e8f9`,
  foreground: `#e8ecff`,
  green: `#86efac`,
  magenta: `#d8b4fe`,
  red: `#fca5a5`,
  selectionBackground: `#a4aaff44`,
  white: `#e2e8f0`,
  yellow: `#fde047`,
  scrollbarSliderBackground: `rgba(168, 176, 212, 0.18)`,
  scrollbarSliderHoverBackground: `rgba(168, 176, 212, 0.32)`,
  scrollbarSliderActiveBackground: `rgba(168, 176, 212, 0.4)`,
};

const LIGHT_THEME: ITheme = {
  background: `#00000000`,
  black: `#0c1030`,
  blue: `#0859ac`,
  brightBlack: `#5c6588`,
  brightBlue: `#2763d7`,
  brightCyan: `#007e8f`,
  brightGreen: `#008433`,
  brightMagenta: `#a32ebb`,
  brightRed: `#d40924`,
  brightWhite: `#0c1030`,
  brightYellow: `#966800`,
  cursor: `#00000000`,
  cursorAccent: `#00000000`,
  cyan: `#006b79`,
  foreground: `#0c1030`,
  green: `#006b2d`,
  magenta: `#86269b`,
  red: `#b71824`,
  selectionBackground: `#483eb533`,
  white: `#515a7a`,
  yellow: `#845b00`,
  scrollbarSliderBackground: `rgba(12, 16, 48, 0.16)`,
  scrollbarSliderHoverBackground: `rgba(12, 16, 48, 0.28)`,
  scrollbarSliderActiveBackground: `rgba(12, 16, 48, 0.36)`,
};

// Colors that aren't from the palette are adjusted until they're readable on
// the light background; dark colors on a dark background are rare enough to
// leave what tasks print as it is in the dark theme.
function terminalOptions(theme: Theme) {
  return theme === `light`
    ? {theme: LIGHT_THEME, minimumContrastRatio: 4.5}
    : {theme: DARK_THEME, minimumContrastRatio: 1};
}

const SEARCH_DECORATIONS = {
  matchBackground: `#a4aaff40`,
  matchBorder: `#a4aaff80`,
  matchOverviewRuler: `#a4aaff`,
  activeMatchBackground: `#a4aaffa0`,
  activeMatchBorder: `#ffffff`,
  activeMatchColorOverviewRuler: `#ffffff`,
};

export interface TaskTerminalHandle {
  findNext: (query: string) => boolean;
  findPrevious: (query: string) => boolean;
  clearSearch: () => void;
  clear: () => void;
  scrollToBottom: () => void;
}

export const TaskTerminal = forwardRef<TaskTerminalHandle, {
  taskId: string | null;
  onLineCount?: (count: number) => void;
  onSearchResults?: (results: {index: number, count: number}) => void;
}>(({taskId, onLineCount, onSearchResults}, ref) => {
  const daemon = useDaemon();
  const theme = useTheme();

  const containerRef = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const searchRef = useRef<SearchAddon | null>(null);
  const lineCountRef = useRef(0);

  const onLineCountRef = useRef(onLineCount);
  onLineCountRef.current = onLineCount;

  const onSearchResultsRef = useRef(onSearchResults);
  onSearchResultsRef.current = onSearchResults;

  useImperativeHandle(ref, () => ({
    findNext: query => searchRef.current?.findNext(query, {decorations: SEARCH_DECORATIONS}) ?? false,
    findPrevious: query => searchRef.current?.findPrevious(query, {decorations: SEARCH_DECORATIONS}) ?? false,
    clearSearch: () => searchRef.current?.clearDecorations(),
    clear: () => termRef.current?.clear(),
    scrollToBottom: () => termRef.current?.scrollToBottom(),
  }), []);

  useEffect(() => {
    const container = containerRef.current;
    if (!container)
      return undefined;

    const term = new Terminal({
      allowProposedApi: true,
      allowTransparency: true,
      convertEol: true,
      cursorBlink: false,
      cursorInactiveStyle: `none`,
      disableStdin: true,
      fontFamily: `"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace`,
      fontSize: 12.5,
      lineHeight: 1.35,
      scrollback: 10_000,
      ...terminalOptions(document.documentElement.getAttribute(`data-theme`) === `light` ? `light` : `dark`),
    });

    const fitAddon = new FitAddon();
    const searchAddon = new SearchAddon();

    term.loadAddon(fitAddon);
    term.loadAddon(searchAddon);
    term.loadAddon(new WebLinksAddon());
    term.open(container);

    searchAddon.onDidChangeResults(({resultIndex, resultCount}) => {
      onSearchResultsRef.current?.({index: resultIndex, count: resultCount});
    });

    termRef.current = term;
    searchRef.current = searchAddon;

    // The web font may load after the terminal measured its cells.
    let disposed = false;
    document.fonts?.ready.then(() => {
      if (!disposed) {
        fitAddon.fit();
      }
    });

    const resizeObserver = new ResizeObserver(() => {
      if (container.clientWidth > 0 && container.clientHeight > 0) {
        fitAddon.fit();
      }
    });

    resizeObserver.observe(container);
    fitAddon.fit();

    return () => {
      disposed = true;
      resizeObserver.disconnect();
      term.dispose();
      termRef.current = null;
      searchRef.current = null;
    };
  }, []);

  useEffect(() => {
    const term = termRef.current;
    if (!term)
      return;

    const {theme: palette, minimumContrastRatio} = terminalOptions(theme);
    term.options.theme = palette;
    term.options.minimumContrastRatio = minimumContrastRatio;
  }, [theme]);

  useEffect(() => {
    const term = termRef.current;
    if (!term)
      return undefined;

    term.reset();
    lineCountRef.current = 0;
    onLineCountRef.current?.(0);

    if (!daemon || !taskId)
      return undefined;

    return streamTaskOutput(daemon, taskId, lines => {
      term.write(lines.map(line => `${line.line}\r\n`).join(``));
      lineCountRef.current += lines.length;
      onLineCountRef.current?.(lineCountRef.current);
    });
  }, [daemon, taskId]);

  return (
    <div ref={containerRef} className={`task-terminal h-full w-full`} />
  );
});
