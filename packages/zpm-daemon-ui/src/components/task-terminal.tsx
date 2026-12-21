import '@wterm/dom/css';
import {WTerm}                                                        from '@wterm/dom';
import ghosttyWasmUrl                                                 from '@wterm/ghostty/ghostty-vt.wasm?url';
import {GhosttyCore}                                                  from '@wterm/ghostty';
import {forwardRef, useEffect, useImperativeHandle, useRef, useState} from 'react';

import {useDaemon}                                                    from '../lib/daemon-context';
import {streamTaskOutput}                                             from '../lib/output';

// A full reset, which also drops the history.
const RESET = `\x1bc\x1b[3J`;

// Clears the screen and the history, as `clear` does.
const CLEAR = `\x1b[H\x1b[2J\x1b[3J`;

// What tasks print as links, minus the punctuation that usually follows them.
const URL_PATTERN = /https?:\/\/[^\s"'<>`]*[^\s"'<>`.,;:!?)\]}]/g;

function caretFromPoint(x: number, y: number): {node: Node, offset: number} | null {
  if (typeof document.caretPositionFromPoint === `function`) {
    const position = document.caretPositionFromPoint(x, y);
    return position ? {node: position.offsetNode, offset: position.offset} : null;
  }

  const range = document.caretRangeFromPoint?.(x, y);
  return range ? {node: range.startContainer, offset: range.startOffset} : null;
}

/**
 * The URL printed under the pointer, if any: wterm only links what tasks
 * print as OSC 8 hyperlinks, while most of them print bare URLs (the address
 * of a development server, for instance).
 */
function linkFromPoint(x: number, y: number): string | null {
  const caret = caretFromPoint(x, y);
  if (!caret)
    return null;

  const element = caret.node instanceof Element ? caret.node : caret.node.parentElement;
  const row = element?.closest(`.term-row`);
  if (!row)
    return null;

  const range = document.createRange();
  range.setStart(row, 0);
  range.setEnd(caret.node, caret.offset);

  const offset = range.toString().length;

  for (const match of (row.textContent ?? ``).matchAll(URL_PATTERN))
    if (match.index <= offset && offset <= match.index + match[0].length)
      return match[0];

  return null;
}

export interface TaskTerminalHandle {
  findNext: (query: string) => void;
  findPrevious: (query: string) => void;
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

  const containerRef = useRef<HTMLDivElement>(null);
  const [term, setTerm] = useState<WTerm | null>(null);
  const lineCountRef = useRef(0);

  const onLineCountRef = useRef(onLineCount);
  onLineCountRef.current = onLineCount;

  const onSearchResultsRef = useRef(onSearchResults);
  onSearchResultsRef.current = onSearchResults;

  useImperativeHandle(ref, () => {
    // A new query starts a new search, which shows its first match; the same
    // one moves through its matches.
    const find = (query: string, direction: 1 | -1) => {
      if (!term)
        return;

      if (term.getSearchState().query !== query) {
        term.search(query);
      } else if (direction === 1) {
        term.findNext();
      } else {
        term.findPrevious();
      }
    };

    return {
      findNext: query => find(query, 1),
      findPrevious: query => find(query, -1),
      clearSearch: () => term?.clearSearch(),
      clear: () => term?.write(CLEAR),
      scrollToBottom: () => term?.element.scrollTo({top: term.element.scrollHeight}),
    };
  }, [term]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container)
      return undefined;

    let disposed = false;
    let instance: WTerm | null = null;
    let core: GhosttyCore | null = null;

    (async () => {
      core = await GhosttyCore.load({wasmPath: ghosttyWasmUrl, scrollbackLines: 10_000});
      if (disposed) {
        core.dispose();
        return;
      }

      instance = new WTerm(container, {
        core,
        cursorBlink: false,
        onSearchChange: ({activeIndex, count}) => {
          onSearchResultsRef.current?.({index: Math.max(activeIndex, 0), count});
        },
      });

      await instance.init();
      if (disposed)
        return;

      // The web font may load after the terminal measured its cells.
      document.fonts?.ready.then(() => {
        if (!disposed) {
          instance?.fit();
        }
      });

      setTerm(instance);
    })().catch(error => {
      console.error(`The terminal failed to start`, error);
    });

    // Bare URLs open in a new tab; the pointer shows which text is one.
    const onPointerMove = (event: PointerEvent) => {
      container.style.cursor = linkFromPoint(event.clientX, event.clientY) ? `pointer` : ``;
    };

    const onClick = (event: MouseEvent) => {
      if (instance?.getSelectionText())
        return;

      const link = linkFromPoint(event.clientX, event.clientY);
      if (link) {
        window.open(link, `_blank`, `noopener,noreferrer`);
      }
    };

    container.addEventListener(`pointermove`, onPointerMove);
    container.addEventListener(`click`, onClick);

    return () => {
      disposed = true;
      container.removeEventListener(`pointermove`, onPointerMove);
      container.removeEventListener(`click`, onClick);
      instance?.destroy();
      core?.dispose();
      setTerm(null);
    };
  }, []);

  useEffect(() => {
    if (!term)
      return undefined;

    term.clearSearch();
    term.write(RESET);
    lineCountRef.current = 0;
    onLineCountRef.current?.(0);

    if (!daemon || !taskId)
      return undefined;

    return streamTaskOutput(daemon, taskId, lines => {
      term.write(lines.map(line => `${line.line}\r\n`).join(``));
      lineCountRef.current += lines.length;
      onLineCountRef.current?.(lineCountRef.current);
    });
  }, [term, daemon, taskId]);

  return (
    <div ref={containerRef} className={`task-terminal h-full w-full`} />
  );
});
