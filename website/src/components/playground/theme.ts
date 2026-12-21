import {useSyncExternalStore} from 'react';

export type SiteTheme = `dark` | `light`;

function subscribe(onChange: () => void) {
  window.addEventListener(`themechange`, onChange);
  return () => window.removeEventListener(`themechange`, onChange);
}

function getSiteTheme(): SiteTheme {
  return document.documentElement.getAttribute(`data-theme`) === `light` ? `light` : `dark`;
}

/**
 * The theme of the site, which is picked with the toggle of its header (see
 * Nav.astro). The stylesheet follows it by itself; this is for what gets its
 * colors from scripts, namely the editor and the terminal.
 */
export function useSiteTheme() {
  return useSyncExternalStore(subscribe, getSiteTheme, () => `dark` as const);
}
