import {getEditPath, isEditApplied} from '../../playground/edits';
import type {PlaygroundCheck}       from '../../playground/types';

import type {ProjectFs}             from './runtime';

const MAX_EDITABLE_SIZE = 2 * 1024 * 1024;

const LANGUAGES_BY_NAME: Record<string, string> = {
  // Yarn's lockfile is a JSON document.
  'yarn.lock': `json`,
};

const LANGUAGES_BY_EXTENSION: Record<string, string> = {
  cjs: `javascript`,
  css: `css`,
  html: `html`,
  js: `javascript`,
  json: `json`,
  jsx: `javascript`,
  md: `markdown`,
  mjs: `javascript`,
  mts: `typescript`,
  sh: `shell`,
  ts: `typescript`,
  tsx: `typescript`,
  yaml: `yaml`,
  yml: `yaml`,
};

export type FileBadge = {
  /** A token of the playground's stylesheet, as badges follow the theme. */
  color: string;
  label: string;
};

const BADGES_BY_LANGUAGE: Record<string, FileBadge> = {
  css: {label: `#`, color: `var(--pg-badge-blue)`},
  html: {label: `<>`, color: `var(--pg-badge-orange)`},
  javascript: {label: `JS`, color: `var(--pg-badge-yellow)`},
  json: {label: `{}`, color: `var(--pg-badge-yellow)`},
  markdown: {label: `M`, color: `var(--pg-badge-blue)`},
  shell: {label: `$`, color: `var(--pg-badge-green)`},
  typescript: {label: `TS`, color: `var(--pg-badge-blue)`},
  yaml: {label: `!`, color: `var(--pg-badge-purple)`},
};

export type DirectoryEntry = {
  kind: `dir` | `file` | `symlink`;
  name: string;
  /** Relative to the project root, without a leading slash. */
  path: string;
};

export type EditorBuffer =
  /**
   * The revision changes each time the content is read from the project
   * folder, as opposed to typed in the editor.
   */
  | {content: string, revision: number}
  | {unsupported: string};

let lastRevision = 0;

export function basename(path: string) {
  return path.slice(path.lastIndexOf(`/`) + 1);
}

export function languageForPath(path: string) {
  const name = basename(path);

  return LANGUAGES_BY_NAME[name]
    ?? LANGUAGES_BY_EXTENSION[name.slice(name.lastIndexOf(`.`) + 1)]
    ?? `plaintext`;
}

/** Files that belong to Yarn itself get its logo rather than a language badge. */
export function isYarnFile(path: string) {
  const name = basename(path);
  return name === `yarn.lock` || name.startsWith(`.yarnrc.`) || name.startsWith(`.pnp.`);
}

export function badgeForPath(path: string): FileBadge | null {
  return BADGES_BY_LANGUAGE[languageForPath(path)] ?? null;
}

export function listDirectory(fs: ProjectFs, directory: string): Array<DirectoryEntry> {
  let names: Array<string>;
  try {
    names = fs.list(`/${directory}`);
  } catch {
    return [];
  }

  const entries = names.map((name): DirectoryEntry => {
    const path = directory ? `${directory}/${name}` : name;

    return {
      kind: fs.stat(`/${path}`)?.type ?? `file`,
      name,
      path,
    };
  });

  return entries.sort((a, b) => {
    if ((a.kind === `dir`) !== (b.kind === `dir`))
      return a.kind === `dir` ? -1 : 1;

    return a.name.localeCompare(b.name, `en`, {numeric: true});
  });
}

/** Returns null when the path doesn't point to a file (anymore). */
export function readEditorBuffer(fs: ProjectFs, path: string): EditorBuffer | null {
  const attr = fs.stat(`/${path}`);
  if (attr?.type !== `file`)
    return null;

  if ((attr.size ?? 0) > MAX_EDITABLE_SIZE)
    return {unsupported: `This file is too large to be displayed in the editor.`};

  const bytes = fs.readFile(`/${path}`);
  if (bytes.includes(0))
    return {unsupported: `This file is binary and can't be displayed in the editor.`};

  return {content: new TextDecoder().decode(bytes), revision: ++lastRevision};
}

export function isSameBuffer(a: EditorBuffer | undefined, b: EditorBuffer) {
  if (!a)
    return false;

  if (`content` in a && `content` in b)
    return a.content === b.content;

  return `unsupported` in a && `unsupported` in b;
}

/** Returns null when the path doesn't point to a file that can be read as text. */
export function readProjectText(fs: ProjectFs, path: string) {
  try {
    return fs.readText(`/${path}`);
  } catch {
    return null;
  }
}

export function evaluateCheck(fs: ProjectFs, check: PlaygroundCheck) {
  return isEditApplied(readProjectText(fs, getEditPath(check)), check);
}
