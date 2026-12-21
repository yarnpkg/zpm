export type LineDiff = {
  /** The lines of the new text the old one didn't have, as inclusive ranges (the first line is 1). */
  added: Array<{end: number, start: number}>;
  /** The lines of the old text that are gone, with the line of the new text they came after (0 for its top). */
  removed: Array<{afterLine: number, lines: Array<string>}>;
};

function splitLines(text: string) {
  const lines = text.split(`\n`);

  // What follows the final line break isn't a line of its own.
  if (lines[lines.length - 1] === ``)
    lines.pop();

  return lines;
}

/**
 * Tells which lines an edit added and removed. Meant for the files of a
 * tutorial, which are small: the lines that differ are compared pairwise.
 */
export function diffLines(before: string, after: string): LineDiff {
  const a = splitLines(before);
  const b = splitLines(after);

  let prefix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix])
    prefix += 1;

  let suffix = 0;
  while (suffix < a.length - prefix && suffix < b.length - prefix && a[a.length - 1 - suffix] === b[b.length - 1 - suffix])
    suffix += 1;

  const n = a.length - prefix - suffix;
  const m = b.length - prefix - suffix;

  // common[i][j]: how many lines the texts share from their lines i and j on.
  const common = Array.from({length: n + 1}, () => new Array<number>(m + 1).fill(0));

  for (let i = n - 1; i >= 0; --i) {
    for (let j = m - 1; j >= 0; --j) {
      common[i][j] = a[prefix + i] === b[prefix + j]
        ? common[i + 1][j + 1] + 1
        : Math.max(common[i + 1][j], common[i][j + 1]);
    }
  }

  const diff: LineDiff = {added: [], removed: []};

  let hunk: {added: number, removed: Array<string>, start: number} | null = null;

  const flush = () => {
    if (hunk === null)
      return;

    if (hunk.removed.length > 0)
      diff.removed.push({afterLine: hunk.start - 1, lines: hunk.removed});

    if (hunk.added > 0)
      diff.added.push({start: hunk.start, end: hunk.start + hunk.added - 1});

    hunk = null;
  };

  let i = 0;
  let j = 0;

  while (i < n || j < m) {
    if (i < n && j < m && a[prefix + i] === b[prefix + j]) {
      flush();

      i += 1;
      j += 1;

      continue;
    }

    hunk ??= {added: 0, removed: [], start: prefix + j + 1};

    if (j < m && (i === n || common[i][j + 1] >= common[i + 1][j])) {
      hunk.added += 1;
      j += 1;
    } else {
      hunk.removed.push(a[prefix + i]);
      i += 1;
    }
  }

  flush();

  return diff;
}
