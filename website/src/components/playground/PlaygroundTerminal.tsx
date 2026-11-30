import '@xterm/xterm/css/xterm.css';
import type {FitAddon}                                                from '@xterm/addon-fit';
import type {Terminal as XtermTerminal}                               from '@xterm/xterm';
import {forwardRef, useEffect, useImperativeHandle, useRef, useState} from 'react';

import {COMMAND_REPORT_OSC}                                           from './runtime';
import type {BootStage, PlaygroundRuntime, PlaygroundShell}           from './runtime';
import {useSiteTheme}                                                 from './theme';
import type {SiteTheme}                                               from './theme';

export type PlaygroundTerminalHandle = {
  focus(): void;
  /** Hangs up the current shell and starts a new one on a cleared screen. */
  restart(): void;
  /**
   * Types a command into the shell, as soon as there is one. With
   * `interrupt`, the command keeps running until stopped, which is then
   * done with Ctrl+C (see watchForInterrupt).
   */
  run(command: string, options?: {interrupt?: {until: string | null} | null}): void;
};

interface Props {
  /** Called when a command reported by the shell completes (see COMMAND_REPORT_OSC). */
  onCommand?: (command: string, exitCode: number) => void;
  runtime: PlaygroundRuntime;
  stage: BootStage;
  versionLabel: string;
}

// Colors of the palette (see below), for them to follow the theme.
const blue = `\x1b[34m`;
const dim = `\x1b[38;2;148;163;184m`;
const red = `\x1b[31m`;
const yellow = `\x1b[33m`;
const reset = `\x1b[0m`;

// The palette of the light theme. Yarn and git only use these sixteen colors,
// so what they printed follows the theme when it changes; each of them is
// readable on the background, the "white" ones included (they are what
// programs use for text that should stand out).
//
// The background is the --pg-editor of the light theme. It's spelled out for
// programs asking for it to tell that the terminal is a light one.
const lightTheme = {
  background: `#fcfdff`,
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
  cursor: `#0c1030`,
  cyan: `#006b79`,
  foreground: `#0c1030`,
  green: `#006b2d`,
  magenta: `#86269b`,
  red: `#b71824`,
  selectionBackground: `#2763d733`,
  white: `#515a7a`,
  yellow: `#845b00`,
};

const theme = {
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
  cursor: `#f8fafc`,
  cyan: `#67e8f9`,
  foreground: `#e8ecff`,
  green: `#86efac`,
  magenta: `#d8b4fe`,
  red: `#fca5a5`,
  selectionBackground: `#7dd3fc44`,
  white: `#e2e8f0`,
  yellow: `#fde047`,
};

/**
 * The colors of the terminal in a theme of the site.
 *
 * Colors that aren't from the palette (such as the ones bat picks out of 256
 * on a dark terminal, which stay on screen when the theme changes) are
 * adjusted by the terminal until they reach the minimum contrast. Dark colors
 * on a dark background are rare enough for the dark theme to leave what
 * programs print as it is.
 */
function getTerminalColors(siteTheme: SiteTheme) {
  return siteTheme === `light`
    ? {minimumContrastRatio: 4.5, theme: lightTheme}
    : {minimumContrastRatio: 1, theme};
}

/**
 * Scrolls what the terminal shows so that the line the cursor is on (the
 * prompt) becomes its first one, leaving the rest of the screen to what
 * comes next. What was above stays reachable by scrolling back.
 */
function bringPromptToTop(term: XtermTerminal) {
  term.scrollToBottom();

  if (term.buffer.active.cursorY === 0)
    return;

  // Line feeds take the cursor to the last row, then push the lines above
  // the prompt out of the screen; the cursor is put back on the prompt.
  const below = term.rows - 1;
  term.write(`${`\n`.repeat(below)}\x1b[${below}A`);
}

// How long a command that keeps running is left alone before being stopped,
// once it printed something: until it goes quiet, or for a while if it never
// does (interactive interfaces redraw parts of the screen all the time).
const INTERRUPT_QUIET_MS = 2000;
const INTERRUPT_MAX_MS = 8000;

// When waiting for a given text, how long it's given to show up: enough for
// a compiler to go through a project in the sandbox, which is slow.
const INTERRUPT_UNTIL_MAX_MS = 5 * 60 * 1000;

/** Whether the screen shows `text` below the line the command was typed on. */
function hasPrinted(term: XtermTerminal, fromLine: number, text: string) {
  const buffer = term.buffer.active;

  for (let y = Math.min(fromLine, buffer.length); y < buffer.length; y++) {
    if (buffer.getLine(y)?.translateToString(true).includes(text)) {
      return true;
    }
  }

  return false;
}

/**
 * Presses Ctrl+C for a command typed into the terminal, once it has gone far
 * enough to be stopped the way people would: when it printed `until`, which
 * the tutorial asks the reader to wait for, or else when it printed
 * something (a line of output, or a full-screen interface) and settled. Yarn,
 * for instance, only detaches from a long-lived task once it has handed it
 * over to the daemon, before which Ctrl+C would cancel the whole command.
 *
 * Returns a function to call when the command ends before that.
 */
function watchForInterrupt(term: XtermTerminal, until: string | null, interrupt: () => void) {
  const disposables: Array<{dispose(): void}> = [];

  // The command is typed on the line the cursor is on.
  const fromLine = term.buffer.active.baseY + term.buffer.active.cursorY;

  let lineFeeds = 0;
  let quietTimer: number | undefined;
  let maxTimer: number | undefined;
  let started = false;

  const dispose = () => {
    window.clearTimeout(quietTimer);
    window.clearTimeout(maxTimer);

    for (const disposable of disposables.splice(0)) {
      disposable.dispose();
    }
  };

  const fire = () => {
    dispose();
    interrupt();
  };

  const onActivity = () => {
    if (!started)
      return;

    window.clearTimeout(quietTimer);
    quietTimer = window.setTimeout(fire, INTERRUPT_QUIET_MS);
  };

  const start = () => {
    if (started)
      return;

    started = true;
    maxTimer = window.setTimeout(fire, INTERRUPT_MAX_MS);
    onActivity();
  };

  if (until !== null) {
    maxTimer = window.setTimeout(fire, INTERRUPT_UNTIL_MAX_MS);

    disposables.push(term.onWriteParsed(() => {
      if (hasPrinted(term, fromLine, until)) {
        // Whatever comes along with it gets printed first.
        dispose();
        quietTimer = window.setTimeout(interrupt, 500);
      }
    }));

    return dispose;
  }

  disposables.push(term.onLineFeed(() => {
    // The first one ends the line the command was typed on.
    lineFeeds += 1;
    if (lineFeeds >= 2)
      start();

    onActivity();
  }));

  disposables.push(term.buffer.onBufferChange(buffer => {
    if (buffer.type === `alternate`) {
      start();
    }
  }));

  disposables.push(term.onWriteParsed(onActivity));

  return dispose;
}

function describeStage(stage: BootStage, versionLabel: string) {
  switch (stage.kind) {
    case `download`: {
      const progress = stage.ratio === null ? `` : ` ${Math.round(stage.ratio * 100)}%`;
      return `${dim}Downloading Yarn ${versionLabel}…${progress}${reset}`;
    }

    case `setup`:
      return `${dim}Starting the sandbox…${reset}`;

    case `error`:
      return `${red}${stage.message}${reset}`;

    default:
      return null;
  }
}

export const PlaygroundTerminal = forwardRef<PlaygroundTerminalHandle, Props>(({onCommand, runtime, stage, versionLabel}, ref) => {
  const containerRef = useRef<HTMLDivElement>(null);

  const termRef = useRef<XtermTerminal | null>(null);
  const shellRef = useRef<PlaygroundShell | null>(null);
  const startShellRef = useRef<(() => void) | null>(null);
  const pendingCommandsRef = useRef<Array<string>>([]);
  const stopInterruptRef = useRef<(() => void) | null>(null);
  const fitRef = useRef<(() => void) | null>(null);

  // Whether a shell ever took over the screen; the boot progress isn't
  // reported past that point.
  const shellAttachedRef = useRef(false);

  const [termReady, setTermReady] = useState(false);

  const siteTheme = useSiteTheme();
  const siteThemeRef = useRef(siteTheme);
  siteThemeRef.current = siteTheme;

  const onCommandRef = useRef(onCommand);
  onCommandRef.current = onCommand;

  useImperativeHandle(ref, () => ({
    focus() {
      termRef.current?.focus();
    },

    restart() {
      pendingCommandsRef.current = [];
      stopInterruptRef.current?.();
      stopInterruptRef.current = null;
      startShellRef.current?.();
    },

    run(command, options) {
      const shell = shellRef.current;
      const term = termRef.current;

      term?.focus();

      if (!shell || !term) {
        pendingCommandsRef.current.push(command);
        return;
      }

      // The command is typed at the top of the screen, so that its output
      // has the whole of it. That's worked out once the terminal has its
      // final size (it may just have been given more room) and has drawn
      // what it received so far.
      requestAnimationFrame(() => {
        fitRef.current?.();

        term.write(``, () => {
          bringPromptToTop(term);

          stopInterruptRef.current?.();
          stopInterruptRef.current = options?.interrupt
            ? watchForInterrupt(term, options.interrupt.until, () => shellRef.current?.write(`\x03`).catch(() => {}))
            : null;

          shell.write(`${command}\r`).catch(() => {});
        });
      });
    },
  }), []);

  useEffect(() => {
    const container = containerRef.current;
    if (!container)
      return undefined;

    let disposed = false;
    let term: XtermTerminal | null = null;
    let fitAddon: FitAddon | null = null;
    let resizeObserver: ResizeObserver | null = null;

    // Bumped whenever a shell is started, so that whatever a previous one
    // still has in flight (its spawn, its output, its exit) gets ignored.
    let generation = 0;
    let awaitingRestart = false;

    function fit() {
      // Fitting a hidden terminal would collapse it to a single column.
      if (term && fitAddon && container!.clientWidth > 0 && container!.clientHeight > 0) {
        fitAddon.fit();
      }
    }

    fitRef.current = fit;

    async function startShell() {
      if (!term)
        return;

      const current = ++generation;
      awaitingRestart = false;

      const previous = shellRef.current;
      shellRef.current = null;
      previous?.close().catch(() => {});

      let shell: PlaygroundShell;
      try {
        shell = await runtime.spawnShell({cols: term.cols, rows: term.rows});
      } catch {
        // Boot failures are reported through the stage.
        return;
      }

      if (disposed || current !== generation) {
        shell.close().catch(() => {});
        return;
      }

      // A full reset, sent through the write queue so that it's applied after
      // whatever the terminal hasn't rendered yet (the boot progress).
      term.write(`\x1bc`);

      shellRef.current = shell;
      shellAttachedRef.current = true;

      // The terminal may have been resized while the shell was starting.
      shell.resize(term.cols, term.rows);

      for (const command of pendingCommandsRef.current.splice(0))
        shell.write(`${command}\r`).catch(() => {});

      shell.output.pipeTo(new WritableStream({
        write(bytes) {
          if (!disposed && current === generation) {
            term?.write(bytes);
          }
        },
      })).catch(() => {});

      shell.ended.catch(() => null).then(() => {
        if (disposed || current !== generation)
          return;

        shellRef.current = null;
        awaitingRestart = true;

        term?.write(`\r\n${yellow}The shell exited${reset}${dim} — press Enter to start a new one.${reset}\r\n`);
      });
    }

    async function start(mount: HTMLDivElement) {
      const [{Terminal}, {FitAddon}] = await Promise.all([
        import(`@xterm/xterm`),
        import(`@xterm/addon-fit`),
      ]);

      if (disposed)
        return;

      fitAddon = new FitAddon();
      term = new Terminal({
        allowTransparency: true,
        cursorBlink: true,
        cursorStyle: `bar`,
        fontFamily: `'JetBrains Mono', ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace`,
        fontSize: 13,
        lineHeight: 1.35,
        scrollback: 5000,
        ...getTerminalColors(siteThemeRef.current),
      });

      term.loadAddon(fitAddon);
      term.open(mount);

      term.onData(data => {
        if (awaitingRestart) {
          if (data.includes(`\r`))
            startShell();

          return;
        }

        shellRef.current?.write(data).catch(() => {});
      });

      term.parser.registerOscHandler(COMMAND_REPORT_OSC, data => {
        // Whatever was going to be stopped is over.
        stopInterruptRef.current?.();
        stopInterruptRef.current = null;

        const separator = data.indexOf(`;`);
        const exitCode = Number(data.slice(0, separator));

        if (separator !== -1 && Number.isInteger(exitCode))
          onCommandRef.current?.(data.slice(separator + 1).trim(), exitCode);

        return true;
      });

      term.onResize(({cols, rows}) => {
        shellRef.current?.resize(cols, rows);
      });

      resizeObserver = new ResizeObserver(fit);
      resizeObserver.observe(mount);

      fit();

      termRef.current = term;
      startShellRef.current = startShell;

      setTermReady(true);
      startShell();
    }

    start(container);

    return () => {
      disposed = true;
      shellAttachedRef.current = false;

      stopInterruptRef.current?.();
      stopInterruptRef.current = null;

      resizeObserver?.disconnect();

      shellRef.current?.close().catch(() => {});
      shellRef.current = null;

      termRef.current = null;
      startShellRef.current = null;

      term?.dispose();
    };
  }, [runtime]);

  // The theme can change while the terminal is running: what's on screen is
  // then painted again, in the new colors.
  useEffect(() => {
    const term = termRef.current;
    if (!term || !termReady)
      return;

    const colors = getTerminalColors(siteTheme);

    term.options.minimumContrastRatio = colors.minimumContrastRatio;
    term.options.theme = colors.theme;
  }, [siteTheme, termReady]);

  // Until the shell takes over the screen, it shows how the boot is going.
  useEffect(() => {
    // Effects can be flushed late: without the second check, the last report
    // could land on top of the prompt of a shell that already started.
    const term = termRef.current;
    if (!term || !termReady || shellAttachedRef.current)
      return;

    const description = describeStage(stage, versionLabel);
    if (description === null)
      return;

    term.write(`\r\x1b[K${blue}▸${reset} ${description}`);
  }, [stage, termReady, versionLabel]);

  return (
    <div
      ref={containerRef}
      className={`pg-terminal-mount`}
      onPointerDown={() => termRef.current?.focus()}
    />
  );
});
