import {lazy, Suspense, useEffect, useMemo} from 'react';

import {PackageOverview}                    from './PackageOverview';
import {PackageSearch}                      from './PackageSearch';
import {usePackument}                       from './hooks';
import {PackageLink, usePackagePathname}    from './router';
import type {RegistryData, Tab}             from './types';
import {packagePath, parsePackagePath}      from './utils';

const PackageWorkspace = lazy(() => import(`./PackageWorkspace`));

function Message({title, children, busy = false}: {title: string, children?: React.ReactNode, busy?: boolean}) {
  return (
    <div className={`max-w-[640px] mx-auto px-7 pt-32 pb-20 flex flex-col items-center gap-4 text-center`} role={busy ? `status` : undefined}>
      {busy
        ? <div className={`w-8 h-8 border-2 border-[var(--line-strong)] border-t-[var(--accent)] rounded-full`} style={{animation: `pkg-spin 0.6s linear infinite`}}/>
        : <div className={`w-12 h-12 border border-[var(--line-strong)] rounded-full inline-flex items-center justify-center text-[var(--fg-mute)]`}>!</div>}
      <div className={busy ? `text-sm text-[var(--fg-mute)]` : `text-lg text-[var(--fg)]`}>{title}</div>
      {children && <div className={`text-sm text-[var(--fg-mute)] leading-relaxed`}>{children}</div>}
    </div>
  );
}

/** The version a URL names: an exact version, or a tag (`latest`, `next`, ...). */
function resolveVersion(registry: RegistryData, requested: string | undefined) {
  if (!requested)
    return registry[`dist-tags`]?.latest ?? Object.keys(registry.versions).pop() ?? null;

  if (Object.hasOwn(registry.versions, requested))
    return requested;

  const tagged = registry[`dist-tags`]?.[requested];
  return tagged && Object.hasOwn(registry.versions, tagged) ? tagged : null;
}

const TAB_TITLES: Record<Tab, string> = {
  readme: ``,
  versions: `versions`,
  compare: `compare`,
  files: `files`,
  playground: `playground`,
};

export function PackagePageInner() {
  const pathname = usePackagePathname();
  const parsed = useMemo(() => parsePackagePath(pathname), [pathname]);

  const {name} = parsed;
  const packument = usePackument(name || null);

  const registry = packument?.registry ?? null;
  const version = registry ? resolveVersion(registry, parsed.version) : null;
  const tab: Tab = parsed.tab ?? (parsed.base ? `compare` : `readme`);

  useEffect(() => {
    if (!name)
      return;

    const subject = version && parsed.version ? `${name}@${version}` : name;
    document.title = `${[subject, TAB_TITLES[tab]].filter(Boolean).join(` · `)} — Yarn`;
  }, [name, version, parsed.version, tab]);

  if (!name)
    return <PackageSearch/>;

  if (!packument)
    return <Message busy title={`Loading ${name}…`}/>;

  if (!registry) {
    return (
      <Message title={packument.notFound ? `Package not found` : `The registry didn't answer`}>
        {packument.notFound ? `There's no package named “${name}” on the npm registry.` : packument.error}
        <div className={`mt-4`}>
          <PackageLink to={`/package`} className={`text-[var(--accent)]`}>Search for packages</PackageLink>
        </div>
      </Message>
    );
  }

  if (!version) {
    return (
      <Message title={`${name} has no version ${parsed.version}`}>
        <PackageLink to={packagePath(name)} className={`text-[var(--accent)]`}>Go to the latest version</PackageLink>
        {` or `}
        <PackageLink to={packagePath(name, {tab: `versions`})} className={`text-[var(--accent)]`}>see them all</PackageLink>.
      </Message>
    );
  }

  if (tab === `files` || tab === `playground`) {
    return (
      <Suspense fallback={<Message busy title={`Loading the files of ${name}…`}/>}>
        <PackageWorkspace
          key={name}
          registry={registry}
          name={name}
          version={version}
          urlVersion={parsed.version ?? null}
          base={parsed.base ?? null}
          file={parsed.filePath ?? null}
          mode={tab}
        />
      </Suspense>
    );
  }

  return (
    <PackageOverview
      registry={registry}
      name={name}
      version={version}
      urlVersion={parsed.version ?? null}
      base={parsed.base ?? null}
      tab={tab}
    />
  );
}
