import {useEffect, useState}   from 'react';
import type {RefObject}        from 'react';

import {watchKeyboardViewport} from '../../scripts/keyboard';

/*
  What the workbenches (the playground, and the files view of the package
  pages) do while a software keyboard is shown: they get shorter so as to
  stay above it (see .pg-shell), and keep in view what's being typed.
*/

/** How much of the bottom of the window a software keyboard covers. */
export function useKeyboardInset() {
  const [inset, setInset] = useState(0);

  useEffect(() => {
    return watchKeyboardViewport(keyboard => setInset(Math.round(keyboard?.inset ?? 0)));
  }, []);

  return inset;
}

/**
 * The height to give the panel under the editor. The workbench gets shorter
 * while a software keyboard is shown (see .pg-shell): the editor and the
 * panel then share what's left the way they shared the whole, rather than
 * the editor giving up all of the room.
 */
export function useFittedPanelHeight(panelHeight: number, workbenchRef: RefObject<HTMLElement | null>) {
  const inset = useKeyboardInset();

  // The height of what the editor and the panel share, under the tabs.
  const [areaHeight, setAreaHeight] = useState(0);

  useEffect(() => {
    const workbench = workbenchRef.current;
    if (!workbench)
      return undefined;

    const observer = new ResizeObserver(() => {
      const tabs = workbench.querySelector<HTMLElement>(`:scope > .pg-tabs`);
      setAreaHeight(workbench.clientHeight - (tabs?.offsetHeight ?? 0));
    });

    observer.observe(workbench);

    return () => observer.disconnect();
  }, [workbenchRef]);

  // Pages too short for the workbench scroll instead of fitting it in the
  // window (see .pg-shell), keyboard or not.
  if (inset === 0 || areaHeight <= 0 || getComputedStyle(document.documentElement).overflowY !== `hidden`)
    return panelHeight;

  // The area was as much taller before the keyboard took its bottom.
  return Math.round(panelHeight * areaHeight / (areaHeight + inset));
}

/**
 * Brings the cursor of an editor back into view when the editor gets
 * shorter while it's typed in, as when a software keyboard shows up.
 */
export function keepCursorInView(editor: any, monaco: any) {
  editor.onDidLayoutChange(() => {
    const position = editor.getPosition();

    if (position && editor.hasTextFocus()) {
      editor.revealPosition(position, monaco.editor.ScrollType.Immediate);
    }
  });
}
