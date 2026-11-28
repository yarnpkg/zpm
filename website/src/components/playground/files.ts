import type {PlaygroundCheck} from '../../playground/types';

import type {ProjectFs}       from './runtime';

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
  color: string;
  label: string;
};

const BADGES_BY_LANGUAGE: Record<string, FileBadge> = {
  css: {label: `#`, color: `#519aba`},
  html: {label: `<>`, color: `#e37933`},
  javascript: {label: `JS`, color: `#cbcb41`},
  json: {label: `{}`, color: `#cbcb41`},
  markdown: {label: `M`, color: `#519aba`},
  shell: {label: `$`, color: `#8dc149`},
  typescript: {label: `TS`, color: `#519aba`},
  yaml: {label: `!`, color: `#a074c4`},
};

export type DirectoryEntry = {
  kind: `dir` | `file` | `symlink`;
  name: string;
  /** Relative to the project root, without a leading slash. */
  path: string;
};

export type EditorBuffer =
  | {content: string}
  | {unsupported: string};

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

  return {content: new TextDecoder().decode(bytes)};
}

export function isSameBuffer(a: EditorBuffer | undefined, b: EditorBuffer) {
  if (!a)
    return false;

  if (`content` in a && `content` in b)
    return a.content === b.content;

  return `unsupported` in a && `unsupported` in b;
}

function fileIncludes(fs: ProjectFs, path: string, text: string) {
  try {
    return fs.readText(`/${path}`).includes(text);
  } catch {
    return null;
  }
}

export function evaluateCheck(fs: ProjectFs, check: PlaygroundCheck) {
  if (`exists` in check)
    return fs.exists(`/${check.exists}`);

  if (`missing` in check)
    return !fs.exists(`/${check.missing}`);

  if (`contains` in check)
    return fileIncludes(fs, check.contains.path, check.contains.text) === true;

  // A missing file doesn't count: the check is about what the file says.
  return fileIncludes(fs, check.lacks.path, check.lacks.text) === false;
}
