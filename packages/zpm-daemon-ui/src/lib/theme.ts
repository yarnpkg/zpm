import {useSyncExternalStore} from 'react';

export type Theme = `dark` | `light`;

// Same key as the website, so that the panel opens in the theme people
// picked there when both are served from the same origin (`yarn dev`).
const STORAGE_KEY = `yarn-theme`;

const listeners = new Set<() => void>();

function readStoredTheme(): Theme | null {
  try {
    const value = localStorage.getItem(STORAGE_KEY);
    return value === `light` || value === `dark` ? value : null;
  } catch {
    return null;
  }
}

function systemTheme(): Theme {
  return window.matchMedia?.(`(prefers-color-scheme: light)`).matches ? `light` : `dark`;
}

let current: Theme = readStoredTheme() ?? systemTheme();

function apply(theme: Theme) {
  document.documentElement.setAttribute(`data-theme`, theme);
}

apply(current);

window.matchMedia?.(`(prefers-color-scheme: light)`).addEventListener(`change`, () => {
  if (readStoredTheme() !== null)
    return;

  current = systemTheme();
  apply(current);
  for (const listener of listeners) {
    listener();
  }
});

export function setTheme(theme: Theme) {
  current = theme;
  apply(theme);

  try {
    localStorage.setItem(STORAGE_KEY, theme);
  } catch {
    // Private windows can refuse the storage; the theme still applies.
  }

  for (const listener of listeners) {
    listener();
  }
}

export function toggleTheme() {
  setTheme(current === `dark` ? `light` : `dark`);
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useTheme(): Theme {
  return useSyncExternalStore(subscribe, () => current);
}
