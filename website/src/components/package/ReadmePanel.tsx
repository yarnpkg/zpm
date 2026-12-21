import {useEffect, useState} from 'react';

import {useIcons}            from './contexts';
import {OctIcon}             from './icons';
import type {ReadmeContext}  from './readme';

/** Renders a readme; the Markdown pipeline is only downloaded once there's one to render. */
export function ReadmePanel({readme, fileName, context}: {
  /** null while it loads, empty when the package has none. */
  readme: string | null;
  fileName: string | null;
  context: ReadmeContext;
}) {
  const {oct} = useIcons();
  const [html, setHtml] = useState<{source: string, html: string} | null>(null);

  const contextKey = JSON.stringify(context);

  useEffect(() => {
    if (!readme)
      return undefined;

    let cancelled = false;

    import(`./readme`).then(({renderReadme}) => {
      if (!cancelled) {
        setHtml({source: readme, html: renderReadme(readme, context)});
      }
    });

    return () => {
      cancelled = true;
    };
    // The context is compared by value.
  }, [readme, contextKey]);

  const rendered = html !== null && html.source === readme ? html.html : null;

  return (
    <article className={`border border-[var(--line-strong)] rounded-[14px] bg-[var(--card)] backdrop-blur-lg`}>
      <header className={`flex items-center gap-2.5 py-3.5 px-[18px] border-b border-[var(--line)]`}>
        <span className={`w-6 h-6 inline-flex items-center justify-center border border-[var(--line-strong)] rounded-md text-[var(--fg-mute)]`}>
          <OctIcon icon={oct.file} size={12}/>
        </span>
        <span className={`mono text-[11.5px] tracking-[0.1em] text-[var(--fg-dim)] uppercase`}>{fileName ?? `Readme`}</span>
      </header>

      {readme === ``
        ? <div className={`py-10 text-center text-sm text-[var(--fg-mute)]`}>This package has no readme.</div>
        : rendered === null
          ? <div className={`py-10 text-center text-sm text-[var(--fg-mute)]`}>Loading the readme…</div>
          : <div className={`pkg-readme`} dangerouslySetInnerHTML={{__html: rendered}}/>}
    </article>
  );
}
