import '@wterm/dom/css';
import type {TerminalCore}                                            from '@wterm/core';
import type {WTerm}                                                   from '@wterm/dom';
import ghosttyWasmUrl                                                 from '@wterm/ghostty/ghostty-vt.wasm?url';
import {forwardRef, useEffect, useImperativeHandle, useRef, useState} from 'react';

import {getKeyboardViewport}                                          from '../../scripts/keyboard';

import {COMMAND_REPORT_OSC}                                           from './runtime';
import type {BootStage, PlaygroundRuntime, PlaygroundShell}           from './runtime';

export type PlaygroundTerminalHandle = {
  focus(): void;
  /** Hangs up the current shell and starts a new one on a cleared screen. */
  restart(): void;
  /**
   * Types a command into the shell, as soon as there is one. With
   * `interrupt`, the command keeps running until stopped, which is then
   * done with Ctrl+C (see watchForInterrupt). With `settle`, it's typed once
   * the shell stopped printing (see whenSettled): right after a command
   * ended, its prompt isn't on the screen yet.
   */
  run(command: string, options?: {interrupt?: {until: string | null} | null, settle?: boolean}): void;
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

// The palettes of the terminal, one for each theme of the site, are in
// playground.css: wterm takes its colors and font from CSS variables.

/**
 * Takes the reports of COMMAND_REPORT_OSC out of what the shell prints: they
 * are for the page, not for the screen. Each one is handed to `onReport` in
 * order with the output around it, even when cut across chunks.
 */
function createReportFilter(onOutput: (bytes: Uint8Array) => void, onReport: (report: string) => void) {
  const prefix = new TextEncoder().encode(`\x1b]${COMMAND_REPORT_OSC};`);
  const decoder = new TextDecoder();

  // A report longer than that isn't one: the command line is in it, but
  // nobody types that much.
  const maxLength = 8192;

  // What a chunk ended with that may be the start of a report.
  let held: Uint8Array | null = null;

  const output = (bytes: Uint8Array) => {
    if (bytes.length > 0) {
      onOutput(bytes);
    }
  };

  return (chunk: Uint8Array) => {
    let data = chunk;
    if (held !== null) {
      data = new Uint8Array(held.length + chunk.length);
      data.set(held);
      data.set(chunk, held.length);
      held = null;
    }

    let flushed = 0;
    let index = 0;

    while (true) {
      const escape = data.indexOf(0x1b, index);
      if (escape === -1)
        break;

      let matched = 0;
      while (matched < prefix.length && escape + matched < data.length && data[escape + matched] === prefix[matched])
        matched += 1;

      if (matched < prefix.length) {
        // Cut by the end of the chunk: the next one tells.
        if (escape + matched === data.length) {
          output(data.subarray(flushed, escape));
          held = data.slice(escape);
          return;
        }

        index = escape + 1;
        continue;
      }

      // It ends with BEL, or with ST (ESC \).
      const payloadStart = escape + prefix.length;
      let end = -1;
      let endLength = 0;

      for (let position = payloadStart; position < data.length; position++) {
        if (data[position] === 0x07) {
          end = position;
          endLength = 1;
          break;
        }

        if (data[position] === 0x1b && data[position + 1] === 0x5c) {
          end = position;
          endLength = 2;
          break;
        }
      }

      if (end === -1) {
        if (data.length - escape > maxLength) {
          index = escape + 1;
          continue;
        }

        output(data.subarray(flushed, escape));
        held = data.slice(escape);
        return;
      }

      output(data.subarray(flushed, escape));
      onReport(decoder.decode(data.subarray(payloadStart, end)));

      flushed = index = end + endLength;
    }

    output(data.subarray(flushed));
  };
}

/**
 * Keeps the cursor in view when the terminal changes size: wterm follows the
 * end of the output only when it's still scrolled to it by the time it gets
 * resized, which it isn't anymore when it got shorter (as when a software
 * keyboard shows up). The end is brought back into view once the screen is
 * redrawn at its new size, if it was shown before, or if the terminal is
 * being typed in. Returns what stops it.
 */
function followEndOnResize(term: WTerm) {
  const element = term.element;

  let wasAtEnd = true;
  let frame = 0;

  const onScroll = () => {
    wasAtEnd = element.scrollHeight - element.scrollTop - element.clientHeight < 5;
  };

  const observer = new ResizeObserver(() => {
    const isTyping = element.contains(document.activeElement) && getKeyboardViewport() !== null;
    if (!wasAtEnd && !isTyping)
      return;

    // wterm redraws on the next frame, before this runs.
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(() => {
      element.scrollTop = element.scrollHeight;
    });
  });

  element.addEventListener(`scroll`, onScroll, {passive: true});
  observer.observe(element);

  return () => {
    cancelAnimationFrame(frame);
    observer.disconnect();
    element.removeEventListener(`scroll`, onScroll);
  };
}

/** What the terminal shows on a row of its screen. */
function screenRowText(core: TerminalCore, row: number, cols: number) {
  let text = ``;

  for (let col = 0; col < cols; col++) {
    const cell = core.getCell(row, col);
    if (cell.width === 0)
      continue;

    text += cell.chars ?? (cell.char > 0 ? String.fromCodePoint(cell.char) : ` `);
  }

  return text;
}

/** What the terminal shows on a row of its history (0 is the most recent). */
function historyRowText(core: TerminalCore, offset: number) {
  let text = ``;

  for (let col = 0, length = core.getScrollbackLineLen(offset); col < length; col++) {
    const cell = core.getScrollbackCell(offset, col);
    if (cell.width === 0)
      continue;

    text += cell.chars ?? (cell.char > 0 ? String.fromCodePoint(cell.char) : ` `);
  }

  return text;
}

/** How many rows went to the history, including the ones it dropped since. */
function historyLength(core: TerminalCore) {
  return core.getScrollbackCount() + (core.getScrollbackDiscardedCount?.() ?? 0);
}

type ScreenMark = {history: number, row: number};

/** Where the cursor is, in a way that survives the screen scrolling. */
function markCursor(core: TerminalCore): ScreenMark {
  return {history: historyLength(core), row: core.getCursor().row};
}

/**
 * Scrolls what the terminal shows so that the line the cursor is on (the
 * prompt) becomes its first one, leaving the rest of the screen to what
 * comes next. What was above stays reachable by scrolling back.
 */
function bringPromptToTop(term: WTerm, core: TerminalCore) {
  term.element.scrollTop = term.element.scrollHeight;

  if (core.getCursor().row === 0)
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

/**
 * Whether `text` was printed below a line, whether it's still on the screen
 * or went to the history since.
 */
function hasPrinted(core: TerminalCore, rows: number, cols: number, from: ScreenMark, text: string) {
  const scrolled = historyLength(core) - from.history;

  // The rows that scrolled away since, past the ones above the mark
  const fromHistory = Math.min(scrolled - from.row, core.getScrollbackCount(), 1000);
  for (let offset = 0; offset < fromHistory; offset++) {
    if (historyRowText(core, offset).includes(text)) {
      return true;
    }
  }

  for (let row = Math.max(0, from.row - scrolled); row < rows; row++) {
    if (screenRowText(core, row, cols).includes(text)) {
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
 * for instance, only detaches from a persistent task once it has handed it
 * over to the daemon, before which Ctrl+C would cancel the whole command.
 *
 * Returns what to call with the output of the command, and when it ends
 * before that.
 */
function watchForInterrupt(term: WTerm, core: TerminalCore, until: string | null, interrupt: () => void) {
  // The command is typed on the line the cursor is on.
  const from = markCursor(core);

  let lineFeeds = 0;
  let quietTimer: number | undefined;
  let maxTimer: number | undefined;
  let started = false;
  let done = false;

  const dispose = () => {
    done = true;
    window.clearTimeout(quietTimer);
    window.clearTimeout(maxTimer);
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

  if (until !== null)
    maxTimer = window.setTimeout(fire, INTERRUPT_UNTIL_MAX_MS);

  const onOutput = (bytes: Uint8Array) => {
    if (done)
      return;

    if (until !== null) {
      if (hasPrinted(core, term.rows, term.cols, from, until)) {
        // Whatever comes along with it gets printed first.
        dispose();
        quietTimer = window.setTimeout(interrupt, 500);
      }

      return;
    }

    // The first line feed ends the line the command was typed on.
    for (const byte of bytes) {
      if (byte === 0x0a) {
        lineFeeds += 1;
      }
    }

    if (lineFeeds >= 2 || core.usingAltScreen())
      start();

    onActivity();
  };

  return {dispose, onOutput};
}

type InterruptWatcher = ReturnType<typeof watchForInterrupt>;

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

// What's typed ahead of the prompt is echoed, then printed again once the
// prompt shows up. Commands typed for the user wait for the shell to have
// printed something, then for it to be quiet for a moment; for a while at
// most, should it keep printing.
const SETTLE_QUIET_MS = 150;
const SETTLE_MAX_MS = 3000;

// Asks for a blinking bar cursor, like a program would: the shell doesn't,
// and the terminal shows a block until something does.
const BAR_CURSOR = `\x1b[5 q`;

export const PlaygroundTerminal = forwardRef<PlaygroundTerminalHandle, Props>(({onCommand, runtime, stage, versionLabel}, ref) => {
  const hostRef = useRef<HTMLDivElement>(null);

  const termRef = useRef<WTerm | null>(null);
  const coreRef = useRef<TerminalCore | null>(null);
  const shellRef = useRef<PlaygroundShell | null>(null);
  const startShellRef = useRef<(() => void) | null>(null);
  const pendingCommandsRef = useRef<Array<string>>([]);
  const interruptRef = useRef<InterruptWatcher | null>(null);

  // When the current shell last printed something, if it did.
  const lastOutputRef = useRef<number | null>(null);

  // Whether a shell ever took over the screen; the boot progress isn't
  // reported past that point.
  const shellAttachedRef = useRef(false);

  const [termReady, setTermReady] = useState(false);

  const onCommandRef = useRef(onCommand);
  onCommandRef.current = onCommand;

  const stopInterrupt = () => {
    interruptRef.current?.dispose();
    interruptRef.current = null;
  };

  const whenSettled = (callback: () => void) => {
    const start = performance.now();

    const check = () => {
      const now = performance.now();
      const last = lastOutputRef.current;

      if ((last !== null && now - last >= SETTLE_QUIET_MS) || now - start >= SETTLE_MAX_MS) {
        callback();
      } else {
        setTimeout(check, SETTLE_QUIET_MS / 3);
      }
    };

    check();
  };

  useImperativeHandle(ref, () => ({
    focus() {
      termRef.current?.focus();
    },

    restart() {
      pendingCommandsRef.current = [];
      stopInterrupt();
      startShellRef.current?.();
    },

    run(command, options) {
      const shell = shellRef.current;
      const term = termRef.current;
      const core = coreRef.current;

      term?.focus();

      if (!shell || !term || !core) {
        pendingCommandsRef.current.push(command);
        return;
      }

      // The command is typed at the top of the screen, so that its output
      // has the whole of it. That's worked out once the terminal has its
      // final size: it may just have been given more room.
      const type = () => requestAnimationFrame(() => {
        // The shell may have been restarted in the meantime.
        if (shellRef.current !== shell)
          return;

        term.fit();
        bringPromptToTop(term, core);

        stopInterrupt();
        if (options?.interrupt)
          interruptRef.current = watchForInterrupt(term, core, options.interrupt.until, () => shellRef.current?.write(`\x03`).catch(() => {}));

        shell.write(`${command}\r`).catch(() => {});
      });

      if (options?.settle) {
        whenSettled(type);
      } else {
        type();
      }
    },
  }), []);

  useEffect(() => {
    const host = hostRef.current;
    if (!host)
      return undefined;

    let disposed = false;
    let term: WTerm | null = null;
    let core: (TerminalCore & {dispose(): void}) | null = null;
    let stopFollowingEnd: (() => void) | null = null;

    // Bumped whenever a shell is started, so that whatever a previous one
    // still has in flight (its spawn, its output, its exit) gets ignored.
    let generation = 0;
    let awaitingRestart = false;

    // What a report of the wrapper of a command tells: its exit status, and
    // the command (see createCommandWrapper).
    const onReport = (report: string) => {
      // Whatever was going to be stopped is over.
      stopInterrupt();

      const separator = report.indexOf(`;`);
      const exitCode = Number(report.slice(0, separator));

      if (separator !== -1 && Number.isInteger(exitCode)) {
        onCommandRef.current?.(report.slice(separator + 1).trim(), exitCode);
      }
    };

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

      // A full reset, which also clears the boot progress.
      term.write(`\x1bc${BAR_CURSOR}`);

      shellRef.current = shell;
      shellAttachedRef.current = true;

      // The terminal may have been resized while the shell was starting.
      shell.resize(term.cols, term.rows);

      // Typed once the prompt is there.
      lastOutputRef.current = null;
      whenSettled(() => {
        if (shellRef.current !== shell)
          return;

        for (const command of pendingCommandsRef.current.splice(0)) {
          shell.write(`${command}\r`).catch(() => {});
        }
      });

      const filter = createReportFilter(bytes => {
        term?.write(bytes);
        interruptRef.current?.onOutput(bytes);
      }, onReport);

      shell.output.pipeTo(new WritableStream({
        write(bytes) {
          if (!disposed && current === generation) {
            lastOutputRef.current = performance.now();
            filter(bytes);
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
      const [{WTerm}, {GhosttyCore}] = await Promise.all([
        import(`@wterm/dom`),
        import(`@wterm/ghostty`),
      ]);

      const loaded = await GhosttyCore.load({wasmPath: ghosttyWasmUrl, scrollbackLines: 5000});

      if (disposed) {
        loaded.dispose();
        return;
      }

      core = loaded;

      term = new WTerm(mount, {
        core,
        cursorBlink: true,
        onData(data) {
          if (awaitingRestart) {
            if (data.includes(`\r`))
              startShell();

            return;
          }

          shellRef.current?.write(data).catch(() => {});
        },
        onResize(cols, rows) {
          shellRef.current?.resize(cols, rows);
        },
      });

      await term.init();

      if (disposed)
        return;

      term.fit();
      term.write(BAR_CURSOR);

      stopFollowingEnd = followEndOnResize(term);

      termRef.current = term;
      coreRef.current = core;
      startShellRef.current = startShell;

      setTermReady(true);
      startShell();
    }

    start(host).catch(() => {
      // The terminal couldn't start (the browser lacks WebAssembly); the
      // stage still tells how the sandbox is doing.
    });

    return () => {
      disposed = true;
      shellAttachedRef.current = false;

      stopInterrupt();

      shellRef.current?.close().catch(() => {});
      shellRef.current = null;

      termRef.current = null;
      coreRef.current = null;
      startShellRef.current = null;

      stopFollowingEnd?.();
      term?.destroy();
      core?.dispose();
    };
  }, [runtime]);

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
      className={`pg-terminal-mount`}
      onPointerDown={() => termRef.current?.focus()}
    >
      <div ref={hostRef} className={`pg-terminal`} />
    </div>
  );
});
