import type {CompareBase, FileEntry, License, PmTab, ParsedUrl, RegistryData, Tab, TreeNode} from './types';

// ── URLs ──
//
//   /package/<name>[/<version>[..<base>]][/<view>]
//   /package/<name>[/<version>[..<base>]]/file/<path>
//
// The base is what the version is compared with: another version of the
// package, or `<other-name>@<version>`.

const VIEW_SEGMENTS = new Set<string>([`versions`, `compare`, `files`, `file`, `playground`]);

// Views that went away; their links still lead to the package.
const RETIRED_VIEW_SEGMENTS = new Set<string>([`audit`]);

function decodeSegment(segment: string) {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

/** Splits `name@version`, minding the `@` scoped names start with. */
export function splitLocator(locator: string): {name: string, version: string} | null {
  const at = locator.lastIndexOf(`@`);
  if (at <= 0)
    return null;

  return {name: locator.slice(0, at), version: locator.slice(at + 1)};
}

export function parseCompareBase(spec: string): CompareBase | null {
  if (!spec)
    return null;

  if (spec.includes(`@`)) {
    const locator = splitLocator(spec);
    return locator && locator.version ? locator : null;
  }

  return {name: null, version: spec};
}

/**
 * Reads the path of a package page. It's given as the browser has it,
 * reserved characters still encoded, so that a scoped base (`@scope%2Fname`)
 * stays in its segment.
 */
export function parsePackagePath(pathname: string): ParsedUrl {
  const parts = pathname.replace(/^\/package\/?/, ``).split(`/`).filter(Boolean).map(decodeSegment);
  if (!parts.length)
    return {name: ``};

  let idx = 0;

  let name: string;
  if (parts[0].startsWith(`@`) && parts.length >= 2) {
    name = `${parts[0]}/${parts[1]}`;
    idx = 2;
  } else {
    name = parts[0];
    idx = 1;
  }

  let version: string | undefined;
  let base: CompareBase | undefined;
  let tab: Tab | undefined;
  let filePath: string | undefined;

  if (idx < parts.length && !VIEW_SEGMENTS.has(parts[idx]) && !RETIRED_VIEW_SEGMENTS.has(parts[idx])) {
    const segment = parts[idx];
    const dotdot = segment.indexOf(`..`);
    if (dotdot !== -1) {
      version = segment.slice(0, dotdot) || undefined;
      base = parseCompareBase(segment.slice(dotdot + 2)) ?? undefined;
    } else {
      version = segment;
    }
    idx++;
  }

  if (idx < parts.length && VIEW_SEGMENTS.has(parts[idx])) {
    const segment = parts[idx];
    idx++;
    if (segment === `file`) {
      tab = `files`;
      filePath = parts.slice(idx).join(`/`) || undefined;
    } else {
      tab = segment as Tab;
    }
  }

  return {name, version, base, tab, filePath};
}

export function formatCompareBase(base: CompareBase) {
  return base.name === null ? base.version : `${base.name}@${base.version}`;
}

export function packagePath(name: string, {version, tab, filePath, base}: {
  version?: string;
  tab?: Tab;
  filePath?: string | null;
  base?: CompareBase | null;
} = {}): string {
  let p = `/package/${name}`;

  if (version) {
    p += `/${encodeURIComponent(version)}`;
    if (base) {
      p += `..${encodeURIComponent(formatCompareBase(base)).replace(/%40/g, `@`)}`;
    }
  }

  if (tab && tab !== `readme`) {
    if (tab === `files` && filePath) {
      p += `/file/${filePath.split(`/`).map(encodeURIComponent).join(`/`)}`;
    } else {
      p += `/${tab}`;
    }
  }

  return p;
}

// ── Formatting Helpers ──

export function formatNumber(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(n >= 10_000 ? 0 : 1)}k`;
  return n.toLocaleString();
}

export function formatNumberFull(n: number): string {
  return n.toLocaleString();
}

export function formatBytes(bytes: number): string {
  if (bytes >= 1_000_000) return `${(bytes / 1_000_000).toFixed(1)} MB`;
  if (bytes >= 1_000) return `${(bytes / 1_000).toFixed(1)} kB`;
  return `${bytes} B`;
}

export function formatDate(dateStr: string): string {
  const d = new Date(dateStr);
  return d.toLocaleDateString(`en-US`, {month: `short`, day: `numeric`, year: `numeric`});
}

export function formatDateShort(dateStr: string): string {
  const d = new Date(dateStr);
  const month = d.toLocaleDateString(`en-US`, {month: `short`});
  const day = d.getDate();
  const year = String(d.getFullYear()).slice(2);
  return `${month} ${day} '${year}`;
}

export function timeAgo(dateStr: string): string {
  const diff = Date.now() - new Date(dateStr).getTime();

  const days = Math.floor(diff / 86400000);
  if (days < 1) return `today`;
  if (days === 1) return `1d`;
  if (days < 30) return `${days}d`;

  const months = Math.floor(days / 30);
  if (months < 12) return `${months}mo`;

  const years = Math.floor(months / 12);
  return `${years}y`;
}

/** How long a duration is, in the largest unit that fits ("3 days", "8 months"). */
export function formatDuration(ms: number): string {
  const days = Math.floor(Math.abs(ms) / 86400000);
  if (days < 1) return `less than a day`;
  if (days < 30) return days === 1 ? `1 day` : `${days} days`;

  const months = Math.floor(days / 30.44);
  if (months < 12) return months === 1 ? `1 month` : `${months} months`;

  const years = Math.floor(days / 365.25);
  return years === 1 ? `1 year` : `${years} years`;
}

export function relativeTime(dateStr: string): string {
  const ms = Date.now() - new Date(dateStr).getTime();
  if (ms < 86400000) return `today`;
  return `${formatDuration(ms)} ago`;
}

/** A difference between two sizes or counts, with its sign. */
export function formatDelta(delta: number, format: (n: number) => string = n => n.toLocaleString(`en-US`)): string {
  if (delta === 0) return `±0`;
  return `${delta > 0 ? `+` : `−`}${format(Math.abs(delta))}`;
}

export function getLicense(license: License | undefined): string {
  if (!license) return `Unknown`;
  if (typeof license === `string`) return license;
  return license.type || `Unknown`;
}

export function getRepoUrl(repo: RegistryData[`repository`]): string | null {
  if (!repo)
    return null;

  let url = typeof repo === `string` ? repo : repo.url;
  if (!url)
    return null;

  url = url
    .replace(/^git\+/, ``)
    .replace(/\.git$/, ``)
    .replace(/^git:\/\//, `https://`)
    .replace(/^ssh:\/\/git@/, `https://`);

  return url;
}

const IMAGE_EXTENSIONS = new Set([`png`, `jpg`, `jpeg`, `gif`, `webp`, `avif`, `svg`, `ico`, `bmp`]);

/** Whether a file is better looked at than read. */
export function isImage(path: string) {
  return IMAGE_EXTENSIONS.has(path.slice(path.lastIndexOf(`.`) + 1).toLowerCase());
}

// ── File Tree Builder ──

export function buildFileTree(files: Array<FileEntry>, packageName: string): TreeNode {
  const root: TreeNode = {name: packageName, path: ``, children: []};

  for (const file of files) {
    const parts = file.name.split(`/`).filter(Boolean);
    let current = root;

    for (let i = 0; i < parts.length; i++) {
      const isFile = i === parts.length - 1;

      if (!current.children)
        current.children = [];

      let child = current.children.find(c => c.name === parts[i]);
      if (!child) {
        child = {
          name: parts[i],
          path: parts.slice(0, i + 1).join(`/`),
          ...(isFile ? {size: file.size} : {children: []}),
        };
        current.children.push(child);
      }

      current = child;
    }
  }

  sortTree(root);

  return root;
}

function sortTree(node: TreeNode): void {
  if (!node.children) return;
  node.children.sort((a, b) => {
    const aDir = !!a.children;
    const bDir = !!b.children;
    if (aDir !== bDir) return aDir ? -1 : 1;
    return a.name.localeCompare(b.name, `en`, {numeric: true});
  });
  node.children.forEach(sortTree);
}

// ── Sparkline ──

export function sparklinePath(data: Array<number>, w: number, h: number): string {
  if (data.length < 2)
    return ``;

  const max = Math.max(...data);
  const min = Math.min(...data);
  const range = max - min || 1;
  const step = w / (data.length - 1);

  return data.map((v, i) => {
    const x = i * step;
    const y = h - ((v - min) / range) * (h * 0.85) - h * 0.05;
    return `${i === 0 ? `M` : `L`}${x.toFixed(1)},${y.toFixed(1)}`;
  }).join(` `);
}

// ── Versions ──

type ParsedSemver = {major: number, minor: number, patch: number, pre: Array<string | number>};

function parseSemver(v: string): ParsedSemver | null {
  const match = v.match(/^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/);
  if (!match)
    return null;

  const pre = match[4]
    ? match[4].split(`.`).map(id => /^\d+$/.test(id) ? Number(id) : id)
    : [];

  return {major: +match[1], minor: +match[2], patch: +match[3], pre};
}

/** Orders versions by precedence, lowest first. */
export function compareSemver(a: string, b: string): number {
  const pa = parseSemver(a);
  const pb = parseSemver(b);

  if (!pa || !pb)
    return pa ? 1 : pb ? -1 : a.localeCompare(b);

  if (pa.major !== pb.major) return pa.major - pb.major;
  if (pa.minor !== pb.minor) return pa.minor - pb.minor;
  if (pa.patch !== pb.patch) return pa.patch - pb.patch;

  // A release comes after its pre-releases.
  if (!pa.pre.length || !pb.pre.length)
    return pb.pre.length - pa.pre.length;

  for (let i = 0; i < Math.max(pa.pre.length, pb.pre.length); i++) {
    const x = pa.pre[i];
    const y = pb.pre[i];

    if (x === undefined) return -1;
    if (y === undefined) return 1;
    if (x === y) continue;

    if (typeof x === `number` && typeof y === `number`) return x - y;
    if (typeof x === `number`) return -1;
    if (typeof y === `number`) return 1;

    return x < y ? -1 : 1;
  }

  return 0;
}

export function compareSemverDesc(a: string, b: string): number {
  return compareSemver(b, a);
}

export function isPrerelease(v: string): boolean {
  return parseSemver(v)?.pre.length ? true : v.includes(`-`);
}

export type ReleaseKind = `major` | `minor` | `patch` | `prerelease` | `initial`;

export interface VersionInfo {
  version: string;
  /** When it was published, if the registry says. */
  date: string | null;
  tags: Array<string>;
  deprecated: string | null;
  kind: ReleaseKind;
  /** The version it follows: the release before it, or for a pre-release whatever came before it. */
  previous: string | null;
  prerelease: boolean;
}

function releaseKind(version: string, previous: string | null): ReleaseKind {
  if (!previous)
    return `initial`;

  const cur = parseSemver(version);
  const prv = parseSemver(previous);
  if (!cur || !prv)
    return `patch`;

  if (cur.major !== prv.major) return `major`;
  if (cur.minor !== prv.minor) return `minor`;
  return `patch`;
}

const versionInfoCache = new WeakMap<RegistryData, Array<VersionInfo>>();

/** The versions of a package, the most recently published first. */
export function getVersionInfos(registry: RegistryData): Array<VersionInfo> {
  const cached = versionInfoCache.get(registry);
  if (cached)
    return cached;

  const tagsByVersion = new Map<string, Array<string>>();
  for (const [tag, version] of Object.entries(registry[`dist-tags`] ?? {}))
    tagsByVersion.set(version, [...tagsByVersion.get(version) ?? [], tag]);

  const ascending = Object.keys(registry.versions).sort(compareSemver);

  let lastRelease: string | null = null;
  let lastVersion: string | null = null;

  const infos = ascending.map((version): VersionInfo => {
    const prerelease = isPrerelease(version);
    const previous = prerelease ? lastVersion : lastRelease;

    lastVersion = version;
    if (!prerelease)
      lastRelease = version;

    return {
      version,
      date: registry.time?.[version] ?? null,
      tags: tagsByVersion.get(version) ?? [],
      deprecated: registry.versions[version]?.deprecated ?? null,
      kind: prerelease ? `prerelease` : releaseKind(version, previous),
      previous,
      prerelease,
    };
  });

  infos.sort((a, b) => {
    if (a.date && b.date && a.date !== b.date)
      return a.date < b.date ? 1 : -1;

    return compareSemverDesc(a.version, b.version);
  });

  versionInfoCache.set(registry, infos);
  return infos;
}

/** Whether a version is worth listing when pre-releases are hidden. */
export function isListedByDefault(info: VersionInfo) {
  return !info.prerelease || info.tags.length > 0;
}

export function getVersionInfo(registry: RegistryData, version: string) {
  return getVersionInfos(registry).find(info => info.version === version) ?? null;
}

// ── PM install commands ──

export const PM_COMMANDS: Record<PmTab, {verb: string, rest: string}> = {
  yarn: {verb: `yarn`, rest: `add`},
  npm: {verb: `npm`, rest: `install`},
  pnpm: {verb: `pnpm`, rest: `add`},
  bun: {verb: `bun`, rest: `add`},
};

// ── Language detection ──

const EXT_LANG: Record<string, string> = {
  js: `javascript`, mjs: `javascript`, cjs: `javascript`,
  ts: `typescript`, mts: `typescript`, cts: `typescript`,
  jsx: `javascript`, tsx: `typescript`,
  json: `json`, json5: `json`,
  md: `markdown`, mdx: `markdown`,
  css: `css`, scss: `scss`, less: `less`,
  html: `html`, htm: `html`,
  yaml: `yaml`, yml: `yaml`,
  xml: `xml`, svg: `xml`,
  sh: `shell`, bash: `shell`, zsh: `shell`,
  py: `python`, rb: `ruby`, rs: `rust`, go: `go`,
  java: `java`, kt: `kotlin`, swift: `swift`,
  c: `c`, cpp: `cpp`, h: `c`, hpp: `cpp`,
  graphql: `graphql`, gql: `graphql`,
  sql: `sql`, toml: `ini`, ini: `ini`,
  txt: `plaintext`, log: `plaintext`,
};

export function langFromPath(filepath: string): string {
  const ext = filepath.split(`.`).pop()?.toLowerCase() ?? ``;
  return EXT_LANG[ext] ?? `plaintext`;
}

// ── Prettier formatting ──

type PrettierCfg = {parser: string, load: () => Promise<Array<any>>};

const jsPlugins = () => Promise.all([import(`prettier/plugins/babel`), import(`prettier/plugins/estree`)]);
const tsPlugins = () => Promise.all([import(`prettier/plugins/typescript`), import(`prettier/plugins/estree`)]);
const cssPlugins = () => import(`prettier/plugins/postcss`).then(m => [m]);
const htmlPlugins = () => import(`prettier/plugins/html`).then(m => [m]);
const mdPlugins = () => import(`prettier/plugins/markdown`).then(m => [m]);
const yamlPlugins = () => import(`prettier/plugins/yaml`).then(m => [m]);

const PRETTIER: Record<string, PrettierCfg> = {
  js: {parser: `babel`, load: jsPlugins},
  jsx: {parser: `babel`, load: jsPlugins},
  mjs: {parser: `babel`, load: jsPlugins},
  cjs: {parser: `babel`, load: jsPlugins},
  ts: {parser: `typescript`, load: tsPlugins},
  tsx: {parser: `typescript`, load: tsPlugins},
  mts: {parser: `typescript`, load: tsPlugins},
  cts: {parser: `typescript`, load: tsPlugins},
  json: {parser: `json`, load: jsPlugins},
  css: {parser: `css`, load: cssPlugins},
  scss: {parser: `scss`, load: cssPlugins},
  less: {parser: `less`, load: cssPlugins},
  html: {parser: `html`, load: htmlPlugins},
  htm: {parser: `html`, load: htmlPlugins},
  md: {parser: `markdown`, load: mdPlugins},
  markdown: {parser: `markdown`, load: mdPlugins},
  yaml: {parser: `yaml`, load: yamlPlugins},
  yml: {parser: `yaml`, load: yamlPlugins},
};

export async function formatWithPrettier(code: string, filepath: string): Promise<string> {
  const ext = filepath.split(`.`).pop()?.toLowerCase() ?? ``;

  const cfg = PRETTIER[ext];
  if (!cfg)
    return code;

  try {
    const [prettier, plugins] = await Promise.all([
      import(`prettier/standalone`),
      cfg.load(),
    ]);
    return await prettier.format(code, {parser: cfg.parser, plugins});
  } catch (err) {
    console.error(`[prettier] failed to format ${filepath}:`, err);
    return code;
  }
}

export function canPrettify(filepath: string): boolean {
  const ext = filepath.split(`.`).pop()?.toLowerCase() ?? ``;
  return ext in PRETTIER;
}
