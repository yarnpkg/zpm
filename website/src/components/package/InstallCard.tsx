import {useState, useCallback} from 'react';

import {useIcons}              from './contexts';
import {OctIcon, BrandIcon}    from './icons';
import {PackageLink}           from './router';
import type {PmTab}            from './types';
import {PM_COMMANDS}           from './utils';

export function InstallCard({spec, pmTab, onPmTabChange, playgroundPath}: {
  /** What to install: the name, with the version when it isn't the latest. */
  spec: string;
  pmTab: PmTab;
  onPmTabChange: (t: PmTab) => void;
  /** Where the package can be tried without installing it. */
  playgroundPath: string;
}) {
  const {oct, brand} = useIcons();

  const [copied, setCopied] = useState(false);

  const cmd = PM_COMMANDS[pmTab];
  const fullCmd = `${cmd.verb} ${cmd.rest} ${spec}`;

  const handleCopy = useCallback(() => {
    navigator.clipboard?.writeText(fullCmd).catch(() => {});
    setCopied(true);
    setTimeout(() => setCopied(false), 1400);
  }, [fullCmd]);

  return (
    <div className={`border border-[var(--line-strong)] rounded-[14px] bg-[var(--card)] backdrop-blur-lg mb-7 overflow-hidden`}>
      <div className={`flex items-center justify-between gap-3 py-3 px-4 border-b border-[var(--line)] flex-wrap`}>
        <span className={`mono text-[10.5px] tracking-[0.12em] text-[var(--fg-mute)] uppercase`}>// install</span>

        <div className={`inline-flex gap-0.5 border border-[var(--line)] rounded-lg p-0.5`} role={`tablist`} aria-label={`Package manager`}>
          {([`yarn`, `npm`, `pnpm`, `bun`] as Array<PmTab>).map(pm => (
            <button
              key={pm}
              type={`button`}
              role={`tab`}
              aria-selected={pmTab === pm}
              onClick={() => onPmTabChange(pm)}
              className={`inline-flex items-center gap-1.5 mono text-[11.5px] py-1 px-2.5 rounded-md cursor-pointer border-0 transition-colors ${
                pmTab === pm
                  ? `text-[var(--accent)] bg-[var(--accent-soft)]`
                  : `text-[var(--fg-mute)] bg-transparent hover:text-[var(--fg-dim)]`
              }`}
            >
              <BrandIcon icon={brand[pm]} size={12}/>
              {pm}
            </button>
          ))}
        </div>
      </div>

      <div className={`flex items-center gap-3.5 py-3.5 px-4 mono text-sm bg-[var(--term-bg)] backdrop-blur-[12px]`}>
        <span className={`text-[var(--term-prompt)] select-none`}>$</span>
        <span className={`flex-1 min-w-0 text-[var(--term-fg)] break-all`}>
          <span className={`text-[var(--accent)]`}>{cmd.verb}</span>{` `}{cmd.rest} {spec}
        </span>
        <button
          type={`button`}
          onClick={handleCopy}
          className={`inline-flex items-center gap-1.5 py-[7px] px-[11px] border rounded-lg mono text-[11px] cursor-pointer bg-transparent transition-all shrink-0 ${
            copied
              ? `text-[var(--accent)] border-[var(--accent-line)]`
              : `text-[var(--fg-dim)] border-[var(--line)] hover:text-[var(--fg)] hover:border-[var(--line-strong)]`
          }`}
        >
          <OctIcon icon={oct.copy} size={11}/>
          <span>{copied ? `copied` : `copy`}</span>
        </button>
      </div>

      <div className={`flex items-center gap-3 py-2.5 px-4 border-t border-[var(--line)] text-[12.5px] text-[var(--fg-mute)] flex-wrap`}>
        <span className={`flex-1 min-w-[200px]`}>Or try it right here, in a sandbox running in your browser.</span>
        <PackageLink to={playgroundPath} className={`pkg-small-button`} data-primary={true}>
          <OctIcon icon={oct.terminal} size={12}/>
          Playground
        </PackageLink>
      </div>
    </div>
  );
}
