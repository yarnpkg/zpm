import {useMemo, useState}                                    from 'react';

import {ComparePanel}                                         from './ComparePanel';
import {DependenciesCard}                                     from './DependenciesCard';
import {DownloadsCard}                                        from './DownloadsCard';
import {InstallCard}                                          from './InstallCard';
import {KeywordsCard}                                         from './KeywordsCard';
import {MaintainersCard}                                      from './MaintainersCard';
import {ReadmePanel}                                          from './ReadmePanel';
import {StatGrid}                                             from './StatGrid';
import {TabBar}                                               from './TabBar';
import {VersionSelector}                                      from './VersionSelector';
import {VersionsCard}                                         from './VersionsCard';
import {VersionsTimeline}                                     from './VersionsTimeline';
import {findReadme, getFileUrl}                               from './api';
import {useIcons}                                             from './contexts';
import {useDownloads, useFileList, useFileText}               from './hooks';
import {OctIcon}                                              from './icons';
import type {ReadmeContext}                                   from './readme';
import {PackageLink, usePackageNavigate}                      from './router';
import type {CompareBase, PmTab, RegistryData, Tab}           from './types';
import {getLicense, getRepoUrl, getVersionInfos, packagePath} from './utils';

// The way to the terminal stands out from the links around it.
const RUN_PILL = `inline-flex items-center gap-1.5 py-1 px-2.5 rounded-full border border-[var(--accent-line)] text-[var(--accent)] no-underline transition-colors hover:border-[var(--accent)] hover:bg-[var(--accent-soft)]`;

const PILL = `inline-flex items-center gap-1.5 py-1 px-2.5 rounded-full border border-[var(--line-strong)] text-[var(--fg-dim)] no-underline transition-colors hover:text-[var(--fg)] hover:border-[var(--fg-mute)]`;

// What the registry stores when a package was published without a readme.
const MISSING_README = /^ERROR: No README data found!?\s*$/;

function getGitHubRepository(registry: RegistryData): ReadmeContext[`github`] {
  const url = getRepoUrl(registry.repository);
  const match = url?.match(/^https?:\/\/(?:www\.)?github\.com\/([^/]+)\/([^/#?]+)/);
  if (!match)
    return null;

  const directory = typeof registry.repository === `object` && registry.repository.directory
    ? registry.repository.directory.replace(/^\.?\/+|\/+$/g, ``) || null
    : null;

  return {owner: match[1], repo: match[2].replace(/\.git$/, ``), directory};
}

/** The readme of the version, from its files; the registry only keeps the one of the latest. */
function useReadme(registry: RegistryData, name: string, version: string) {
  const fileList = useFileList(name, version);
  const fileName = fileList?.files ? findReadme(fileList.files) : null;
  const file = useFileText(name, version, fileName, {skip: !fileName});

  const isLatest = registry[`dist-tags`]?.latest === version;
  const fallback = registry.readme && !MISSING_README.test(registry.readme) && (isLatest || fileList?.error) ? registry.readme : ``;

  if (!fileList)
    return {text: null, fileName: null};
  if (!fileName || file.error)
    return {text: fallback, fileName: null};

  return {text: file.text, fileName};
}

export function PackageOverview({registry, name, version, urlVersion, base, tab}: {
  registry: RegistryData;
  name: string;
  version: string;
  urlVersion: string | null;
  base: CompareBase | null;
  tab: Exclude<Tab, `files` | `playground`>;
}) {
  const {oct} = useIcons();
  const nav = usePackageNavigate();

  const [pmTab, setPmTab] = useState<PmTab>(`yarn`);

  const downloads = useDownloads(name);
  const fileList = useFileList(name, version);
  const readme = useReadme(registry, name, version);

  const manifest = registry.versions[version];
  const latest = registry[`dist-tags`]?.latest;
  const versionCount = getVersionInfos(registry).length;

  const linkVersion = urlVersion ?? undefined;
  const pathTo = (target: Tab) => packagePath(name, {version: linkVersion, tab: target});

  const onVersionChange = (next: string) => {
    nav(packagePath(name, {version: next, tab, base: tab === `compare` ? base : null}));
  };

  const repoUrl = getRepoUrl(registry.repository);
  const license = getLicense(manifest?.license ?? registry.license);
  const description = manifest?.description ?? registry.description;
  const hasTypes = Boolean(manifest?.types ?? manifest?.typings);

  const readmeContext = useMemo<ReadmeContext>(() => ({
    filesUrl: getFileUrl(name, version, ``),
    github: getGitHubRepository(registry),
  }), [name, version, registry]);

  const deps = manifest?.dependencies ?? {};
  const peerDeps = manifest?.peerDependencies ?? {};
  const optionalDeps = manifest?.optionalDependencies ?? {};

  return (
    <div className={`max-w-[1240px] mx-auto px-7 max-sm:px-4 pt-9 pb-20`} style={{animation: `pkg-fade-in 0.3s ease-out`}}>
      <nav className={`flex items-center gap-2 mono text-[11px] text-[var(--fg-mute)] tracking-[0.1em] uppercase mb-5`} aria-label={`Breadcrumb`}>
        <PackageLink to={`/package`} className={`no-underline text-inherit hover:text-[var(--fg-dim)]`}>packages</PackageLink>
        <span className={`opacity-40`}>/</span>
        <span className={`text-[var(--fg-dim)] normal-case tracking-normal`}>{name}</span>
      </nav>

      {manifest?.deprecated && (
        <div className={`flex items-start gap-3 py-3 px-4 mb-6 rounded-xl border border-[color-mix(in_oklch,var(--pkg-danger)_45%,transparent)] bg-[color-mix(in_oklch,var(--pkg-danger)_10%,transparent)] text-[13.5px] text-[var(--fg)]`} role={`note`}>
          <span className={`text-[var(--pkg-danger)] inline-flex mt-0.5`}><OctIcon icon={oct.alert} size={14}/></span>
          <div className={`min-w-0`}>
            <strong className={`font-medium`}>This version is deprecated.</strong>{` `}
            <span className={`text-[var(--fg-dim)] break-words`}>{manifest.deprecated}</span>
          </div>
        </div>
      )}

      <header className={`flex items-start gap-6 mb-2 flex-wrap`}>
        <div className={`flex-1 min-w-[min(100%,320px)]`}>
          <h1 className={`mono text-[clamp(30px,4.6vw,54px)] font-medium tracking-[-0.025em] text-[var(--fg)] leading-[1] m-0 mb-3 break-words`}>
            {name}
          </h1>

          {description && (
            <p className={`text-[17px] text-[var(--fg-dim)] leading-relaxed max-w-[680px] m-0 mb-5`}>
              {description}
            </p>
          )}

          <div className={`flex items-center gap-2.5 flex-wrap text-[12.5px] text-[var(--fg-mute)]`}>
            <span className={`inline-flex items-center gap-1.5 py-1 px-2.5 rounded-full bg-[var(--accent-soft)] border border-[var(--accent-line)] text-[var(--accent)]`} title={`License`}>
              <OctIcon icon={oct.law} size={11}/>
              {license}
            </span>

            {hasTypes && (
              <span className={`inline-flex items-center gap-1.5 py-1 px-2.5 rounded-full border border-[var(--line-strong)] text-[var(--fg-dim)]`} title={`This version ships its own TypeScript declarations`}>
                <span className={`mono text-[10px] font-semibold`}>TS</span>
                types included
              </span>
            )}

            {repoUrl && (
              <a href={repoUrl} target={`_blank`} rel={`noopener noreferrer`} className={PILL}>
                <OctIcon icon={oct.repo} size={11}/>
                {repoUrl.replace(/^https?:\/\/(www\.)?github\.com\//, ``).replace(/^https?:\/\//, ``)}
              </a>
            )}

            {registry.homepage && registry.homepage !== repoUrl && !registry.homepage.startsWith(`${repoUrl}#`) && (
              <a href={registry.homepage} target={`_blank`} rel={`noopener noreferrer`} className={PILL}>
                <OctIcon icon={oct[`link-external`]} size={11}/>
                homepage
              </a>
            )}

            <a href={`https://www.npmjs.com/package/${name}/v/${version}`} target={`_blank`} rel={`noopener noreferrer`} className={PILL}>
              <OctIcon icon={oct[`link-external`]} size={11}/>
              npm
            </a>

            <PackageLink to={pathTo(`playground`)} className={RUN_PILL} title={`Try ${name} in a terminal, in a sandbox running in your browser`}>
              <OctIcon icon={oct.play} size={11}/>
              Run
            </PackageLink>
          </div>
        </div>

        <VersionSelector
          registry={registry}
          version={version}
          versionsPath={pathTo(`versions`)}
          onVersionChange={onVersionChange}
        />
      </header>

      <TabBar
        active={tab}
        tabs={[
          {key: `readme`, label: `Readme`, to: pathTo(`readme`)},
          {key: `versions`, label: `Versions`, to: pathTo(`versions`), count: versionCount},
          {key: `files`, label: `Files`, to: pathTo(`files`), count: manifest?.dist?.fileCount ?? fileList?.files?.length},
          {key: `compare`, label: `Compare`, to: tab === `compare` ? packagePath(name, {version, base, tab: `compare`}) : pathTo(`compare`)},
        ]}
      />

      <div className={`grid grid-cols-1 lg:grid-cols-[minmax(0,1fr)_300px] gap-9 items-start`}>
        <main className={`min-w-0`}>
          {tab === `readme` && (
            <>
              <StatGrid versionData={manifest} publishedAt={registry.time?.[version]} files={fileList?.files ?? null}/>

              <InstallCard
                spec={version === latest ? name : `${name}@${version}`}
                pmTab={pmTab}
                onPmTabChange={setPmTab}
                playgroundPath={pathTo(`playground`)}
              />

              <ReadmePanel readme={readme.text} fileName={readme.fileName} context={readmeContext}/>
            </>
          )}

          {tab === `versions` && (
            <VersionsTimeline registry={registry} name={name} version={version}/>
          )}

          {tab === `compare` && (
            <ComparePanel registry={registry} name={name} version={version} base={base}/>
          )}
        </main>

        <aside className={`flex flex-col gap-[18px]`}>
          <DownloadsCard downloads={downloads}/>

          <VersionsCard registry={registry} versionsPath={pathTo(`versions`)} onVersionChange={onVersionChange}/>

          <DependenciesCard deps={deps} title={`Dependencies`}/>
          <DependenciesCard deps={peerDeps} title={`Peer dependencies`}/>
          <DependenciesCard deps={optionalDeps} title={`Optional dependencies`}/>

          <MaintainersCard maintainers={registry.maintainers ?? []}/>

          <KeywordsCard keywords={registry.keywords ?? []}/>
        </aside>
      </div>
    </div>
  );
}
