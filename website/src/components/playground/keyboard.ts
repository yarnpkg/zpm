import {useEffect, useState} from 'react';
import type {RefObject}      from 'react';

import {getKeyboardViewport} from '../../scripts/keyboard';

/*
  What the workbenches (the playground, and the files view of the package
  pages) do while a software keyboard is shown: they get shorter so as to
  stay above it (see .pg-shell), and keep in view what's being typed.
*/

/**
 * The height to give the panel under the editor. The workbench gets shorter
 * while a software keyboard is shown (see .pg-shell): the editor and the
 * panel then share what's left the way they shared the whole, rather than
 * the editor giving up all of the room.
 */
export function useFittedPanelHeight(panelHeight: number, workbenchRef: RefObject<HTMLElement | null>) {
  // The height of what the editor and the panel share, under the tabs: as it
  // is, and as it is without a keyboard.
  const [area, setArea] = useState<{current: number, full: number} | null>(null);

  useEffect(() => {
    const workbench = workbenchRef.current;
    if (!workbench)
      return undefined;

    const observer = new ResizeObserver(() => {
      const tabs = workbench.querySelector<HTMLElement>(`:scope > .pg-tabs`);
      const height = workbench.clientHeight - (tabs?.offsetHeight ?? 0);

      setArea(previous => ({
        current: height,
        full: previous === null || getKeyboardViewport() === null ? height : previous.full,
      }));
    });

    observer.observe(workbench);

    return () => observer.disconnect();
  }, [workbenchRef]);

  // Without a keyboard the area is as tall as it gets; with one, it may stay
  // as tall still (pages too short for the workbench scroll to what's typed
  // in instead, see .pg-shell) or get taller (the navigation bar went away).
  if (area === null || area.full <= 0 || area.current >= area.full)
    return panelHeight;

  return Math.round(panelHeight * area.current / area.full);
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
