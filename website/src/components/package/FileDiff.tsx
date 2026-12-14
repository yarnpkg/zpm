import {Fragment, useEffect, useMemo, useRef, useState} from 'react';

import {getFileUrl}                                     from './api';
import {useFileText}                                    from './hooks';
import {PackageLink}                                    from './router';
import {diffTexts, splitLines}                          from './textDiff';
import type {DiffHunk}                                  from './textDiff';
import {formatBytes, isImage}                           from './utils';

export type FileChange = `added` | `removed` | `changed`;

// Past these, the editor is the better place to look at a file.
const MAX_COMPARED_SIZE = 1024 * 1024;
const MAX_SHOWN_LINES = 500;
const MAX_LINE_LENGTH = 1000;

/** Whether an element got close to the screen once; what it shows is loaded from then on. */
function useSeen(ref: React.RefObject<HTMLElement | null>) {
  const [seen, setSeen] = useState(false);

  useEffect(() => {
    const element = ref.current;
    if (seen || !element)
      return undefined;

    if (typeof IntersectionObserver === `undefined`) {
      setSeen(true);
      return undefined;
    }

    const observer = new IntersectionObserver(entries => {
      if (entries.some(entry => entry.isIntersecting)) {
        setSeen(true);
      }
    }, {rootMargin: `600px 0px`});

    observer.observe(element);

    return () => observer.disconnect();
  }, [ref, seen]);

  return seen;
}

/** Takes as many lines from the hunks as can be shown. */
function capHunks(hunks: Array<DiffHunk>, max: number) {
  const shown: Array<DiffHunk> = [];
  let count = 0;
  let total = 0;

  for (const hunk of hunks) {
    total += hunk.lines.length;

    if (count >= max)
      continue;

    const lines = hunk.lines.slice(0, max - count);
    count += lines.length;
    shown.push({...hunk, lines});
  }

  return {shown, hidden: total - count};
}

function DiffBody({hunks}: {hunks: Array<DiffHunk>}) {
  const {shown, hidden} = capHunks(hunks, MAX_SHOWN_LINES);

  return (
    <>
      <div className={`pkg-fd-body`}>
        <div className={`pkg-fd-lines`}>
          {shown.map((hunk, index) => (
            <Fragment key={index}>
              <div className={`pkg-fd-hunk`}>
                <span className={`pkg-fd-num`}/>
                <span className={`pkg-fd-num`}/>
                <span className={`pkg-fd-code`}>@@ -{hunk.oldStart},{hunk.oldLines} +{hunk.newStart},{hunk.newLines} @@</span>
              </div>
              {hunk.lines.map((line, lineIndex) => (
                <div key={lineIndex} className={`pkg-fd-line`} data-kind={line.kind}>
                  <span className={`pkg-fd-num`}>{line.oldLine ?? ``}</span>
                  <span className={`pkg-fd-num`}>{line.newLine ?? ``}</span>
                  <span className={`pkg-fd-code`}>
                    {line.text.length > MAX_LINE_LENGTH ? `${line.text.slice(0, MAX_LINE_LENGTH)}…` : line.text}
                  </span>
                </div>
              ))}
            </Fragment>
          ))}
        </div>
      </div>

      {hidden > 0 && <div className={`pkg-fd-message`}>{hidden.toLocaleString(`en-US`)} more line{hidden === 1 ? `` : `s`}: open the file in the editor to see them all.</div>}
    </>
  );
}

/**
 * The changes of one file between two versions, as a unified diff. Nothing
 * is downloaded until it's about to be on the screen: a comparison can
 * expand hundreds of files at once.
 */
export function FileDiff({name, version, baseName, baseVersion, path, change, size, baseSize, editorPath}: {
  name: string;
  version: string;
  baseName: string;
  baseVersion: string;
  path: string;
  change: FileChange;
  size: number | undefined;
  baseSize: number | undefined;
  /** Where the file is shown in the editor. */
  editorPath: string;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const seen = useSeen(ref);

  const isPicture = isImage(path);
  const isTooLarge = Math.max(size ?? 0, baseSize ?? 0) > MAX_COMPARED_SIZE;
  const skip = !seen || isPicture || isTooLarge;

  const after = useFileText(name, version, change === `removed` ? null : path, {skip});
  const before = useFileText(baseName, baseVersion, change === `added` ? null : path, {skip});

  const afterText = change === `removed` ? `` : after.text;
  const beforeText = change === `added` ? `` : before.text;

  const isBinary = Boolean(afterText?.includes(`\0`) || beforeText?.includes(`\0`));

  const diff = useMemo(() => {
    if (skip || isBinary || afterText === null || beforeText === null)
      return undefined;

    return diffTexts(beforeText, afterText);
  }, [skip, isBinary, afterText, beforeText]);

  let body: React.ReactNode;

  if (isPicture) {
    body = (
      <div className={`pkg-fd-images`}>
        {change !== `added` && (
          <figure data-side={`before`}>
            <img src={getFileUrl(baseName, baseVersion, path)} alt={`${path}, before`} loading={`lazy`}/>
            <figcaption>{baseVersion}{baseSize !== undefined ? ` · ${formatBytes(baseSize)}` : ``}</figcaption>
          </figure>
        )}
        {change !== `removed` && (
          <figure data-side={`after`}>
            <img src={getFileUrl(name, version, path)} alt={`${path}, after`} loading={`lazy`}/>
            <figcaption>{version}{size !== undefined ? ` · ${formatBytes(size)}` : ``}</figcaption>
          </figure>
        )}
      </div>
    );
  } else if (isTooLarge) {
    body = <div className={`pkg-fd-message`}>This file is too large to be compared here.</div>;
  } else if (after.error || before.error) {
    body = <div className={`pkg-fd-message`}>Couldn't load the file: {after.error ?? before.error}</div>;
  } else if (isBinary) {
    body = <div className={`pkg-fd-message`}>Binary file, not shown.</div>;
  } else if (diff === undefined) {
    body = <div className={`pkg-fd-message`}>Loading the diff…</div>;
  } else if (diff === null) {
    body = <div className={`pkg-fd-message`}>Too many lines changed to be shown here.</div>;
  } else if (diff.hunks.length === 0) {
    body = <div className={`pkg-fd-message`}>{splitLines(afterText ?? ``).length === 0 ? `Empty file.` : `Same lines; only the line endings changed.`}</div>;
  } else {
    body = <DiffBody hunks={diff.hunks}/>;
  }

  return (
    <div className={`pkg-fd`} ref={ref}>
      <div className={`pkg-fd-bar`}>
        {diff ? (
          <span className={`pkg-fd-stats`}>
            <span data-kind={`add`}>+{diff.added.toLocaleString(`en-US`)}</span>
            <span data-kind={`remove`}>−{diff.removed.toLocaleString(`en-US`)}</span>
          </span>
        ) : <span/>}
        <PackageLink className={`pkg-fd-open`} to={editorPath}>Open in the editor</PackageLink>
      </div>
      {body}
    </div>
  );
}
