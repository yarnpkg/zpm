/*
  Mobile browsers don't resize the window when a software keyboard shows up:
  the keyboard covers its bottom, and only the visual viewport gets smaller.
  What fills the window (the workbenches of the playground and of the package
  pages, the search dialog) fits in what the keyboard leaves visible instead,
  which is told here.
*/

// The visual viewport can be a few pixels shorter than the window for other
// reasons (a horizontal scrollbar, rounding); a keyboard takes more than that.
const MIN_KEYBOARD_HEIGHT = 40;

export type KeyboardViewport = {
  /** How far from the top of the window the visible part starts. */
  top: number;
  /** How tall the visible part is. */
  height: number;
  /** How much of the bottom of the window the keyboard covers. */
  inset: number;
};

/** What a software keyboard leaves visible of the window, or null without one. */
export function getKeyboardViewport(): KeyboardViewport | null {
  const viewport = window.visualViewport;

  // Zooming in shrinks the visual viewport as well.
  if (!viewport || Math.abs(viewport.scale - 1) > 0.01)
    return null;

  if (window.innerHeight - viewport.height < MIN_KEYBOARD_HEIGHT)
    return null;

  return {
    top: viewport.offsetTop,
    height: viewport.height,
    inset: Math.max(0, window.innerHeight - viewport.offsetTop - viewport.height),
  };
}

/** Calls `callback` right away, then whenever the keyboard shows up, moves, or goes away. */
export function watchKeyboardViewport(callback: (keyboard: KeyboardViewport | null) => void) {
  const viewport = window.visualViewport;
  const update = () => callback(getKeyboardViewport());

  update();

  if (!viewport)
    return () => {};

  viewport.addEventListener(`resize`, update);
  viewport.addEventListener(`scroll`, update);

  return () => {
    viewport.removeEventListener(`resize`, update);
    viewport.removeEventListener(`scroll`, update);
  };
}
