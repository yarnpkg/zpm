import type {IconData} from '../package/types';

/** The octicons used by the playground, resolved at build time by the page. */
export const PLAYGROUND_OCTICONS = {
  arrowLeft: `arrow-left-16`,
  arrowRight: `arrow-right-16`,
  check: `check-16`,
  chevronDown: `chevron-down-16`,
  chevronRight: `chevron-right-16`,
  cpu: `cpu-16`,
  explorer: `file-directory-16`,
  info: `info-16`,
  file: `file-16`,
  law: `law-16`,
  maximize: `screen-full-16`,
  play: `play-16`,
  reset: `sync-16`,
  skip: `skip-16`,
  symlink: `file-symlink-file-16`,
  terminal: `terminal-16`,
  timeline: `list-ordered-16`,
  trash: `trash-16`,
  tutorial: `mortar-board-16`,
  x: `x-16`,
} as const;

export type PlaygroundIcons = Record<keyof typeof PLAYGROUND_OCTICONS | `yarn`, IconData>;
