import {parseDocument}       from 'yaml';

import type {PlaygroundEdit} from './types';

// The changes tutorials ask for are described rather than merely detected:
// the same description tells whether the change was made, and makes it when
// the user asks for it to be done for them.

type DataFormat = `json` | `yaml`;

function dataFormatOf(path: string): DataFormat | null {
  if (path.endsWith(`.json`))
    return `json`;

  if (path.endsWith(`.yml`) || path.endsWith(`.yaml`))
    return `yaml`;

  return null;
}

/** The file an edit applies to, relative to the project root. */
export function getEditPath(edit: PlaygroundEdit) {
  if (`set` in edit)
    return edit.set.path;

  if (`unset` in edit)
    return edit.unset.path;

  if (`replace` in edit)
    return edit.replace.path;

  return edit.add.path;
}

/** Tells what's wrong with the definition of an edit, if anything. */
export function validateEdit(edit: PlaygroundEdit): string | null {
  const data = `set` in edit ? edit.set : `unset` in edit ? edit.unset : null;

  if (data !== null) {
    if (dataFormatOf(data.path) === null)
      return `"set" and "unset" only work on .json, .yml and .yaml files`;

    if (!Array.isArray(data.key) || data.key.length === 0 || !data.key.every(segment => typeof segment === `string`))
      return `"key" must be a non-empty list of strings`;

    if (`set` in edit && edit.set.value === undefined)
      return `"set" needs a "value"`;

    return null;
  }

  if (`replace` in edit) {
    const {line, with: replacement} = edit.replace;

    if (typeof line !== `string` || typeof replacement !== `string` || line.includes(`\n`) || replacement.includes(`\n`))
      return `"replace" needs a "line" and a "with", both a single line`;

    return line.trim() === replacement.trim() ? `"replace" doesn't change anything` : null;
  }

  const {after, text} = edit.add;

  if (typeof text !== `string` || text.trim() === ``)
    return `"add" needs a non-empty "text"`;

  if (after !== undefined && (typeof after !== `string` || after.includes(`\n`)))
    return `"after" must be a single line when set`;

  return null;
}

function isEqual(a: unknown, b: unknown): boolean {
  if (a === b)
    return true;

  if (typeof a !== `object` || typeof b !== `object` || a === null || b === null || Array.isArray(a) !== Array.isArray(b))
    return false;

  const keysA = Object.keys(a);
  const keysB = Object.keys(b);

  return keysA.length === keysB.length
    && keysA.every(key => Object.hasOwn(b, key) && isEqual((a as any)[key], (b as any)[key]));
}

function getIn(value: unknown, key: Array<string>): unknown {
  let current = value;

  for (const segment of key) {
    if (typeof current !== `object` || current === null || Array.isArray(current) || !Object.hasOwn(current, segment))
      return undefined;

    current = (current as Record<string, unknown>)[segment];
  }

  return current;
}

/** Returns undefined when the content isn't a valid document. */
function parseData(content: string, format: DataFormat): unknown {
  try {
    if (format === `json`)
      return JSON.parse(content);

    const document = parseDocument(content);
    return document.errors.length === 0 ? document.toJS() ?? {} : undefined;
  } catch {
    return undefined;
  }
}

// Lines are compared regardless of how they're indented: what's typed by
// hand rarely matches to the space.
function toLines(content: string) {
  return content.split(`\n`).map(line => line.trim());
}

/** Prefers the line that matches down to its indentation. */
function findLine(lines: Array<string>, line: string) {
  const exact = lines.findIndex(candidate => candidate.trimEnd() === line.trimEnd());

  return exact !== -1
    ? exact
    : lines.findIndex(candidate => candidate.trim() === line.trim());
}

function findBlock(lines: Array<string>, block: Array<string>) {
  for (let start = 0; start + block.length <= lines.length; start++)
    if (block.every((line, offset) => lines[start + offset] === line))
      return start;

  return -1;
}

/**
 * Whether a file reflects an edit. A file that's missing (null), or that
 * isn't valid JSON or YAML when the edit is about its data, never does.
 */
export function isEditApplied(content: string | null, edit: PlaygroundEdit): boolean {
  if (`set` in edit || `unset` in edit) {
    const {key, path} = `set` in edit ? edit.set : edit.unset;

    const data = content === null ? undefined : parseData(content, dataFormatOf(path)!);
    if (data === undefined)
      return false;

    return `set` in edit
      ? isEqual(getIn(data, key), edit.set.value)
      : getIn(data, key) === undefined;
  }

  if (content === null)
    return false;

  const lines = toLines(content);

  if (`replace` in edit)
    return lines.includes(edit.replace.with.trim()) && !lines.includes(edit.replace.line.trim());

  return findBlock(lines, toLines(edit.add.text.replace(/\n+$/, ``))) !== -1;
}

function detectIndent(content: string) {
  return content.match(/^([ \t]+)\S/m)?.[1] ?? `  `;
}

function applyDataEdit(content: string | null, edit: Extract<PlaygroundEdit, {set: unknown} | {unset: unknown}>): string | null {
  const {key, path} = `set` in edit ? edit.set : edit.unset;
  const parents = key.slice(0, -1);
  const name = key[key.length - 1];

  if (dataFormatOf(path) === `yaml`) {
    const document = parseDocument(content ?? ``);
    if (document.errors.length > 0)
      return null;

    if (`set` in edit)
      document.setIn(key, edit.set.value);
    else
      document.deleteIn(key);


    return document.toString();
  }

  let data: unknown;
  try {
    data = content === null ? {} : JSON.parse(content);
  } catch {
    return null;
  }

  let parent = data;

  for (const segment of parents) {
    if (typeof parent !== `object` || parent === null || Array.isArray(parent))
      return null;

    const container = parent as Record<string, unknown>;

    if (!Object.hasOwn(container, segment)) {
      if (`unset` in edit)
        return content;

      container[segment] = {};
    }

    parent = container[segment];
  }

  if (typeof parent !== `object` || parent === null || Array.isArray(parent))
    return null;

  if (`set` in edit)
    (parent as Record<string, unknown>)[name] = edit.set.value;
  else
    delete (parent as Record<string, unknown>)[name];


  return `${JSON.stringify(data, null, content === null ? `  ` : detectIndent(content))}\n`;
}

/**
 * Makes an edit to a file (null when it doesn't exist yet), returning its
 * new content. Returns null when the file is in no state to take the edit:
 * it can't be parsed, or the line the edit refers to is gone.
 */
export function applyEdit(content: string | null, edit: PlaygroundEdit): string | null {
  if (isEditApplied(content, edit))
    return content;

  if (`set` in edit || `unset` in edit)
    return applyDataEdit(content, edit);

  if (`replace` in edit) {
    if (content === null)
      return null;

    const lines = content.split(`\n`);
    const index = findLine(lines, edit.replace.line);

    if (index === -1)
      return null;

    lines[index] = edit.replace.with;
    return lines.join(`\n`);
  }

  const {after, text} = edit.add;
  const block = text.replace(/\n+$/, ``).split(`\n`);

  if (after === undefined) {
    // New blocks are set apart from what precedes them.
    const existing = (content ?? ``).replace(/\n+$/, ``);
    return `${existing === `` ? `` : `${existing}\n\n`}${block.join(`\n`)}\n`;
  }

  if (content === null)
    return null;

  const lines = content.split(`\n`);
  const index = findLine(lines, after);

  if (index === -1)
    return null;

  lines.splice(index + 1, 0, ...block);
  return lines.join(`\n`);
}
