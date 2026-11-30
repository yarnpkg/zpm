import {useEffect, useState} from 'react';

/**
 * The current time, refreshed every `intervalMs` while `enabled`; for the
 * durations of the runs that haven't finished yet.
 */
export function useNow(intervalMs = 1000, enabled = true): number {
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (!enabled)
      return undefined;

    setNow(Date.now());
    const id = window.setInterval(() => setNow(Date.now()), intervalMs);
    return () => window.clearInterval(id);
  }, [intervalMs, enabled]);

  return now;
}

export function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement))
    return false;

  // The terminals don't take input; their textarea only gets the focus.
  if (target.classList.contains(`xterm-helper-textarea`))
    return false;

  return target.isContentEditable || target.tagName === `INPUT` || target.tagName === `TEXTAREA` || target.tagName === `SELECT`;
}

export const isMac = typeof navigator !== `undefined` && /Mac|iPhone|iPad/.test(navigator.platform);
