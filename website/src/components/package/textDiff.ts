/*
  Line diffs of the files of two versions, shown as unified hunks. Files of
  packages can be large (bundles of tens of thousands of lines), so lines
  are compared as numbers, what the texts share at their ends is set aside,
  and the rest goes through Myers' algorithm, which is fast when the texts
  differ little. When they differ too much, there's no diff: the editor is
  better at showing those.
*/

export type DiffLineKind = `context` | `add` | `remove`;

export interface DiffLine {
  kind: DiffLineKind;
  text: string;
  /** Its number in the old text, if it's there (from 1). */
  oldLine: number | null;
  /** Its number in the new text, if it's there (from 1). */
  newLine: number | null;
}

export interface DiffHunk {
  oldStart: number;
  oldLines: number;
  newStart: number;
  newLines: number;
  lines: Array<DiffLine>;
}

export interface TextDiff {
  hunks: Array<DiffHunk>;
  added: number;
  removed: number;
}

export function splitLines(text: string) {
  const lines = text.split(/\r?\n/);

  // What follows the final line break isn't a line of its own.
  if (lines[lines.length - 1] === ``)
    lines.pop();

  return lines;
}

type Op = {kind: DiffLineKind, oldIndex: number, newIndex: number};

/**
 * The shortest edit script from `a` to `b`, or null when it takes more than
 * `maxEdits` insertions and deletions. Keeps every frontier for the way back,
 * which takes about maxEdits² numbers at most.
 */
function myers(a: Int32Array, b: Int32Array, maxEdits: number): Array<Op> | null {
  const n = a.length;
  const m = b.length;
  const limit = Math.min(n + m, maxEdits);

  // v[offset + k]: how far along `a` the furthest path on diagonal k got.
  const offset = limit + 1;
  const v = new Int32Array(2 * limit + 3);
  const trace: Array<Int32Array> = [];

  for (let d = 0; d <= limit; d++) {
    // The diagonals -d-1..d+1, which step d reads.
    trace.push(v.slice(offset - d - 1, offset + d + 2));

    for (let k = -d; k <= d; k += 2) {
      let x = k === -d || (k !== d && v[offset + k - 1] < v[offset + k + 1])
        ? v[offset + k + 1]
        : v[offset + k - 1] + 1;

      let y = x - k;
      while (x < n && y < m && a[x] === b[y]) {
        x += 1;
        y += 1;
      }

      v[offset + k] = x;

      if (x >= n && y >= m) {
        return backtrack(trace, n, m);
      }
    }
  }

  return null;
}

function backtrack(trace: Array<Int32Array>, n: number, m: number) {
  const ops: Array<Op> = [];

  let x = n;
  let y = m;

  for (let d = trace.length - 1; d >= 0; d--) {
    const frontier = trace[d];
    const at = (k: number) => frontier[k + d + 1];

    const k = x - y;
    const previousK = k === -d || (k !== d && at(k - 1) < at(k + 1)) ? k + 1 : k - 1;

    const previousX = at(previousK);
    const previousY = previousX - previousK;

    while (x > previousX && y > previousY) {
      x -= 1;
      y -= 1;
      ops.push({kind: `context`, oldIndex: x, newIndex: y});
    }

    if (d > 0) {
      if (x === previousX) {
        ops.push({kind: `add`, oldIndex: -1, newIndex: y - 1});
      } else {
        ops.push({kind: `remove`, oldIndex: x - 1, newIndex: -1});
      }
    }

    x = previousX;
    y = previousY;
  }

  return ops.reverse();
}

/**
 * The changes from `before` to `after`, in hunks with `context` lines
 * around them; null when there are more than `maxEdits` lines to add and
 * remove.
 */
export function diffTexts(before: string, after: string, {context = 3, maxEdits = 1500}: {context?: number, maxEdits?: number} = {}): TextDiff | null {
  const a = splitLines(before);
  const b = splitLines(after);

  let prefix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix])
    prefix += 1;

  let suffix = 0;
  while (suffix < a.length - prefix && suffix < b.length - prefix && a[a.length - 1 - suffix] === b[b.length - 1 - suffix])
    suffix += 1;

  // Lines are compared by number, the same text getting the same one.
  const ids = new Map<string, number>();
  const toIds = (lines: Array<string>, start: number, end: number) => {
    const out = new Int32Array(end - start);

    for (let index = start; index < end; index++) {
      let id = ids.get(lines[index]);
      if (id === undefined) {
        id = ids.size;
        ids.set(lines[index], id);
      }

      out[index - start] = id;
    }

    return out;
  };

  const middle = myers(toIds(a, prefix, a.length - suffix), toIds(b, prefix, b.length - suffix), maxEdits);
  if (middle === null)
    return null;

  // The whole edit script, the shared ends included.
  const script: Array<Op> = [];

  for (let index = 0; index < prefix; index++)
    script.push({kind: `context`, oldIndex: index, newIndex: index});

  for (const op of middle) {
    script.push({
      kind: op.kind,
      oldIndex: op.oldIndex === -1 ? -1 : op.oldIndex + prefix,
      newIndex: op.newIndex === -1 ? -1 : op.newIndex + prefix,
    });
  }

  for (let index = 0; index < suffix; index++)
    script.push({kind: `context`, oldIndex: a.length - suffix + index, newIndex: b.length - suffix + index});

  let added = 0;
  let removed = 0;

  for (const op of script) {
    if (op.kind === `add`) {
      added += 1;
    } else if (op.kind === `remove`) {
      removed += 1;
    }
  }

  // Changes closer than twice the context share a hunk.
  const hunks: Array<DiffHunk> = [];
  let index = 0;

  while (index < script.length) {
    if (script[index].kind === `context`) {
      index += 1;
      continue;
    }

    const start = Math.max(0, index - context);
    let lastChange = index;
    let cursor = index;

    while (cursor < script.length) {
      if (script[cursor].kind !== `context`) {
        lastChange = cursor;
        cursor += 1;
        continue;
      }

      let runEnd = cursor;
      while (runEnd < script.length && script[runEnd].kind === `context`)
        runEnd += 1;

      if (runEnd < script.length && runEnd - cursor <= 2 * context) {
        cursor = runEnd;
      } else {
        break;
      }
    }

    const end = Math.min(script.length, lastChange + 1 + context);
    const ops = script.slice(start, end);

    const lines = ops.map(op => ({
      kind: op.kind,
      text: op.oldIndex !== -1 ? a[op.oldIndex] : b[op.newIndex],
      oldLine: op.oldIndex !== -1 ? op.oldIndex + 1 : null,
      newLine: op.newIndex !== -1 ? op.newIndex + 1 : null,
    }));

    const firstOld = lines.find(line => line.oldLine !== null)?.oldLine ?? null;
    const firstNew = lines.find(line => line.newLine !== null)?.newLine ?? null;

    hunks.push({
      oldStart: firstOld ?? 0,
      oldLines: lines.filter(line => line.oldLine !== null).length,
      newStart: firstNew ?? 0,
      newLines: lines.filter(line => line.newLine !== null).length,
      lines,
    });

    index = end;
  }

  return {hunks, added, removed};
}
