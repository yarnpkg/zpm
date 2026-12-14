import kernelUrl                                                                  from 'unkernel/unkernel.wasm?url';
import {BaseDisk, checkSupport, createKernel, fetchRoutes, MemoryFs, wispBackend} from 'unkernel/web';
import type {HostCommandContext, KernelInstance, MemoryFsChange, Pty}             from 'unkernel/web';

import type {PlaygroundFile}                                                      from '../../playground/types';

import {requestRoutes}                                                            from './requestRoutes';
import {formatPlaygroundYarn, formatYarnVersion}                                  from './yarn';
import type {PlaygroundYarn}                                                      from './yarn';
import {extractZipEntry}                                                          from './zip';

/** Where the project is mounted in the guest; `ProjectFs` paths are relative to it. */
export const PROJECT_PATH = `/home/user/project`;

const DISTRO_URL = `/playground/alpine.erofs`;
const TOOLS_PATH = `/mnt/playground`;


// Releases and the builds CI makes of each commit are published the same
// way, under their version.
const YARN_RELEASES_URL = `https://repo.yarnpkg.com/releases`;
const YARN_RELEASE_TARGET = `aarch64-unknown-linux-musl`;
const YARN_LATEST_RELEASE_URL = `https://repo.yarnpkg.com/channels/default/canary`;
const YARN_CACHE_NAME = `yarn-playground`;

// The guest has no route to the internet by default: browsers can't open raw
// TCP sockets. Plain HTTP requests to this (made up) host are answered by the
// page's own fetch(), which is enough to give Yarn access to the npm registry.
const REGISTRY_HOST = `registry.playground`;
const REGISTRY_UPSTREAM = `https://registry.npmjs.org`;

// The registry only lets pages read its successful answers to the requests
// for package metadata and tarballs. Its services (the audits, the dist-tags)
// and its errors (a package that doesn't exist) come without the headers
// that would allow it; those are read through a mirror of the registry that
// adds them for the Yarn websites.
function getRegistryMirrorUrl() {
  const env = import.meta.env as Record<string, string | undefined>;
  return env.PUBLIC_PLAYGROUND_REGISTRY_MIRROR_URL || `https://repo.yarnpkg.com/npm`;
}

// Audits go to a host of their own: unlike everything else Yarn asks the
// registry, they're sent with a body, which fetchRoutes doesn't take. This
// one is answered through requestRoutes, from the mirror as well.
const AUDIT_HOST = `audit.playground`;

// Same idea for the Node.js releases Yarn installs when a project depends on
// `@yarnpkg/node`: that host is answered from a mirror of the Node.js
// downloads that pages are allowed to fetch.
//
// The image runs on musl, which the official builds (mirrored under
// repo.yarnpkg.com/node/dist) don't support: they don't even start with
// Alpine's glibc compatibility layer. The Node.js project publishes musl ones
// as "unofficial builds", which the mirror is expected to follow the layout
// of (unofficial-builds.nodejs.org/download/release).
//
// Yarn installs those builds by itself on musl systems, from wherever
// `nodeUnofficialDistUrl` points. Releases up to 6.0.0-rc.23 don't know
// about them and ask for the glibc build instead, which nodeRoute answers
// with the musl one; that translation can go once no such release is run
// anymore. Releases up to 6.0.0-rc.24 also download the tar.gz archives of
// the builds rather than their tar.xz ones, which are half the size.
const NODE_DIST_HOST = `nodejs.playground`;
const NODE_PLATFORM = `linux-arm64`;
const NODE_MIRROR_PLATFORM = `${NODE_PLATFORM}-musl`;

function getNodeMirrorUrl() {
  const env = import.meta.env as Record<string, string | undefined>;
  return env.PUBLIC_PLAYGROUND_NODE_MIRROR_URL || `https://repo.yarnpkg.com/node/unofficial-builds`;
}

/**
 * The escape sequence through which the terminal learns which commands were
 * run in it, and how they ended: `OSC <code> ; <exit status> ; <command> BEL`.
 */
export const COMMAND_REPORT_OSC = 5522;

// `yarn` is the package manager itself rather than Yarn Switch, which would
// try to download whatever version a project asks for. Switch is still
// installed, as the sibling the package manager expects: it's what starts
// the daemon tasks run on.
const YARN_HOME = `/opt/yarn`;

// The commands the tutorials are made of aren't run directly: they go through
// wrappers reporting each one typed in the terminal to the page, which is how
// the tutorials follow along. Commands whose output goes elsewhere (to a
// pipe, a file) aren't reported.
const WRAPPERS_PATH = `/usr/local/bin`;

const WRAPPED_COMMANDS = {
  git: `/usr/bin/git`,
  yarn: `${YARN_HOME}/yarn-bin`,
};

//
// Ctrl+C interrupts the command, but not the wrapper: some commands handle
// it and succeed (Yarn detaching from a persistent task), and the tutorials
// have to learn about it.
function createCommandWrapper(name: string, target: string) {
  return `#!/bin/sh
trap : INT
${target} "$@"
status=$?

if [ -t 1 ]; then
  printf '\\033]${COMMAND_REPORT_OSC};%s;${name} %s\\007' "$status" "$*"
fi

exit $status
`;
}

const CURL_PIPE_FILE = `/tmp/.pg-curl-pipe`;

// The guest has no direct internet access, and Unkernel's built-in curl shim
// tries `apk add curl` whenever flags like `-L` are omitted. Routing curl
// through the host's `pg-fetch` command lets scripts like Yarn Switch's
// installer (`curl -sS https://repo.yarnpkg.com/install | bash`) run for real.
const CURL_WRAPPER = `#!/bin/sh
trap : INT

for arg in "$@"; do
  case $arg in
    http://*.playground|http://*.playground/*)
      exec /usr/local/bin/curl.orig "$@"
      ;;
  esac
done

url=
out=
fail=
silent=
showerr=
progress=
orig_args="$*"

while [ $# -gt 0 ]; do
  arg=$1
  shift

  case $arg in
    -[!-]?*)
      rest=\${arg#-?}
      arg=\${arg%"$rest"}
      case $arg in
        -[oHAemX]) set -- "$rest" "$@" ;;
        *) set -- "-$rest" "$@" ;;
      esac
      ;;
  esac

  case $arg in
    -f|--fail) fail=1 ;;
    -s|--silent) silent=1 ;;
    -S|--show-error) showerr=1 ;;
    -L|--location) ;;
    -\\#|--progress-bar) progress=1 ;;
    --no-progress-meter) ;;
    -o|--output)
      [ $# -gt 0 ] || { echo "curl: option $arg: requires parameter" >&2; exit 2; }
      out=$1
      shift
      ;;
    --url)
      [ $# -gt 0 ] || { echo "curl: option --url: requires parameter" >&2; exit 2; }
      url=$1
      shift
      ;;
    -H|--header|-A|--user-agent|-e|--referer|-m|--max-time|-X|--request)
      [ $# -gt 0 ] && shift
      ;;
    -*) ;;
    *) url=$arg ;;
  esac
done

if [ -z "$url" ]; then
  echo "curl: no URL specified" >&2
  exit 2
fi

if [ ! -t 1 ] && [ -z "$out" ] && [ -z "\${PG_IN_PIPE_BASH:-}" ]; then
  printf '%s curl %s\\n' "$(date +%s)" "$orig_args" > ${CURL_PIPE_FILE}
fi

set --
[ -n "$fail" ] && set -- "$@" --fail
[ -n "$silent" ] && set -- "$@" --silent
[ -n "$showerr" ] && set -- "$@" --show-error
[ -n "$progress" ] && set -- "$@" --progress-bar
set -- "$@" "$url"

if [ -n "$out" ] && [ "$out" != "-" ]; then
  pg-fetch "$@" > "$out"
  status=$?
  [ "$status" -eq 0 ] || rm -f "$out"
else
  pg-fetch "$@"
  status=$?
fi

if [ -t 1 ] && [ -z "\${PG_IN_PIPE_BASH:-}" ]; then
  printf '\\033]${COMMAND_REPORT_OSC};%s;curl %s\\007' "$status" "$orig_args"
fi

exit $status
`;

// Reports `curl ... | bash` pipelines once bash finishes running the piped
// script, while staying out of the way of every other bash invocation.
const BASH_WRAPPER = `#!/bin/sh
trap : INT

if [ -t 1 ] && [ ! -t 0 ] && [ $# -eq 0 ] && [ -z "\${PG_IN_PIPE_BASH:-}" ]; then
  start=$(date +%s)
  PG_IN_PIPE_BASH=1 /bin/bash "$@"
  status=$?

  if [ -f ${CURL_PIPE_FILE} ]; then
    read -r ts pipe_cmd < ${CURL_PIPE_FILE}
    rm -f ${CURL_PIPE_FILE}

    if [ -n "$ts" ] && [ "$ts" -ge $((start - 2)) ]; then
      printf '\\033]${COMMAND_REPORT_OSC};%s;%s | bash\\007' "$status" "$pipe_cmd"
    fi
  fi

  exit $status
fi

exec /bin/bash "$@"
`;

// The image comes with launchers that install tools from the internet on
// first use; they sit last on the PATH.
const SHIMS_PATH = `/usr/lib/kw/bin`;

// The sandbox has no Node.js of its own: a project gets one by depending on
// `@yarnpkg/node`, which Yarn exposes to scripts and to `yarn node`. Releases
// of Yarn that predate the fix ran `yarn constraints` on the `node` found on
// the PATH instead, which is what this launcher is for: it forwards to the
// project's. It can go once the playground runs a release that has the fix.
const NODE_SHIM = `#!/bin/sh
dir=$PWD

while :; do
  for candidate in "$dir"/.yarn/unplugged/@yarnpkg-node-*/node_modules/@yarnpkg/node-*/bin/node "$dir"/node_modules/@yarnpkg/node-*/bin/node; do
    [ -x "$candidate" ] && exec "$candidate" "$@"
  done

  [ "$dir" = / ] && break
  dir=$(dirname "$dir")
done

echo "node: not installed in this sandbox; a project gets it by depending on @yarnpkg/node" >&2
exit 127
`;

// What every shell starts with. Reading a file in the terminal goes through
// bat, for its content to be highlighted; it behaves like cat when its
// output isn't a terminal.
//
// bat asks the terminal whether it's a dark or a light one. On a light one,
// it's told to stick to the palette of the terminal, which is made for that
// background and follows the theme when it changes (see lightTheme).
const SHELL_PROFILE = `if command -v bat > /dev/null; then
  alias cat='bat --paging=never --style=plain --theme-light=ansi'
fi

if [ -n "\${BASH_VERSION:-}" ]; then
  # Clipanion's bash completion script calls _init_completion from
  # bash-completion, which isn't installed in this minimal Alpine image.
  if ! declare -F _init_completion >/dev/null 2>&1; then
    _init_completion() {
      cur="\${COMP_WORDS[COMP_CWORD]}"
      prev="\${COMP_WORDS[COMP_CWORD-1]}"
      words=("\${COMP_WORDS[@]}")
      cword=$COMP_CWORD
    }
  fi

  case $- in
    *i*)
      bind 'set show-all-if-ambiguous on' 2>/dev/null || true

      __pg_report_completions() {
        local status=$?
        if [ -n "\${_YARN_COMPLETIONS:-}" ] && [ -z "\${__PG_COMPLETIONS_REPORTED:-}" ]; then
          __PG_COMPLETIONS_REPORTED=1
          printf '\\033]${COMMAND_REPORT_OSC};%s;eval "$(yarn --clipanion-completion-script)"\\007' "$status"
        fi
      }
      PROMPT_COMMAND="\${PROMPT_COMMAND:+$PROMPT_COMMAND; }__pg_report_completions"
      ;;
  esac
fi
`;

const GIT_CONFIG = `[user]
\tname = Yarn Playground
\temail = playground@example.com
[init]
\tdefaultBranch = main
[core]
\tpager = cat
`;

// Every project starts as a repository set up by `yarn init`, with all of its
// files in the first commit.
//
// Since `yarn init` also installs the project, which is what many tutorials
// are about to teach, it's run on a manifest that only has the name of the
// project (received on the standard input) in a scratch folder. The files it
// generated are then brought over to the project, and so is its manifest:
// the page puts the fields of the tutorial's manifest on top of it (cf
// mergeManifests), so that the project gets everything `yarn init` sets up
// (`packageManager`, ...) whatever the Yarn at hand.
//
// The caches are dropped first: the page just rewrote the project folder from
// its side, which the guest can take up to a second to notice.
const PREPARE_PROJECT_AS_ROOT = [
  `pkill -f 'yarn-bin debug daemo[n]'`,
  `echo 3 > /proc/sys/vm/drop_caches`,
].join(`; `);

const INIT_PATH = `/tmp/playground-init`;
// What `yarn init` creates, which the project keeps when it has its own.
// Releases up to 6.0.0-rc.23 don't create `.node-version`.
const INIT_FILES = [`.gitignore`, `.gitattributes`, `.editorconfig`, `.node-version`, `README.md`, `yarn.lock`];

const PREPARE_PROJECT = `
set -e

rm -rf ${INIT_PATH}
mkdir -p ${INIT_PATH}
cd ${INIT_PATH}

cat > package.json

# The standard output is for the manifest it generates (see below)
${WRAPPED_COMMANDS.yarn} init >&2

cd ${PROJECT_PATH}
cp -R ${INIT_PATH}/.git .

for file in ${INIT_FILES.join(` `)}; do
  [ -e "$file" ] || [ ! -e "${INIT_PATH}/$file" ] || cp "${INIT_PATH}/$file" .
done

# Whether a lockfile ends with a newline depends on the Yarn that wrote it.
# The one of the project is made to follow the Yarn at hand, so that an
# install with nothing to change in it doesn't make it show up in git.
if [ -s yarn.lock ]; then
  if [ "$(tail -c 1 ${INIT_PATH}/yarn.lock | wc -l)" -eq 1 ]; then
    printf '%s\\n' "$(cat yarn.lock)" > ${INIT_PATH}/lockfile
  else
    printf '%s' "$(cat yarn.lock)" > ${INIT_PATH}/lockfile
  fi

  cat ${INIT_PATH}/lockfile > yarn.lock
fi

# Releases up to 6.0.0-rc.23 predate yarn init ignoring the Plug'n'Play files.
grep -qxF '.pnp.*' .gitignore || echo '.pnp.*' >> .gitignore

# What the page puts the fields of the tutorial's manifest on top of
cat ${INIT_PATH}/package.json
`;

// Runs once the page wrote the project's manifest.
const FINISH_PROJECT = `
set -e

cd ${PROJECT_PATH}

${WRAPPED_COMMANDS.git} add -A
${WRAPPED_COMMANDS.git} commit --quiet --amend --no-edit

# Yarn Switch would otherwise try to download the release the manifest now
# asks for when starting the daemon tasks run on, although it's right there.
${YARN_HOME}/yarn switch link ${WRAPPED_COMMANDS.yarn}
`;

/**
 * The manifest of a project: the one `yarn init` generated, with the fields
 * of the tutorial's manifest on top of it. Those of the tutorial win, and
 * the fields `yarn init` adds come first, as they would in a new project.
 */
export function mergeManifests(generated: Record<string, unknown>, tutorial: Record<string, unknown>) {
  return {...generated, ...tutorial};
}

const WRITE_FILE = `mkdir -p "$(dirname "$0")" && cat > "$0"`;
const WRITE_EMPTY_FILE = `mkdir -p "$(dirname "$0")" && : > "$0"`;

// Yarn downloads the packages of the other systems the project is installed
// on (Linux x64 by default) for the lockfile to record their checksums. The
// sandbox only downloads its own: the others are of no use there, and
// nodeRoute only serves the Node.js builds it runs.
const SHELL_ENV = {
  SHELL: `/bin/bash`,
  YARN_NODE_DIST_URL: `http://${NODE_DIST_HOST}`,
  YARN_NODE_UNOFFICIAL_DIST_URL: `http://${NODE_DIST_HOST}`,
  YARN_NPM_AUDIT_REGISTRY: `http://${AUDIT_HOST}`,
  YARN_NPM_REGISTRY_SERVER: `http://${REGISTRY_HOST}`,
  YARN_SYSTEM_FETCH: `lazy`,
  YARN_UNSAFE_HTTP_WHITELIST: `*.playground`,
};

export type ProjectFs = MemoryFs;
export type ProjectFsChange = MemoryFsChange;
export type PlaygroundShell = Pty;

export type BootStage =
  | {kind: `download`, ratio: number | null}
  | {kind: `setup`}
  | {kind: `ready`}
  | {kind: `error`, message: string};

export type PlaygroundRuntimeOptions = {
  /** Called when the guest runs `code <file>`; the path is relative to the project. */
  onOpenFile: (path: string) => void;
  onStage: (stage: BootStage) => void;
  /** Called with how to present the Yarn the sandbox runs, once that's settled. */
  onYarnLabel: (label: string) => void;
  yarn: PlaygroundYarn;
};

export type PlaygroundRuntime = {
  /** Whether a write to that file is still on its way to the guest. */
  isWriting(path: string): boolean;
  dispose(): void;
  /** The project folder, shared live between the page and the guest. */
  fs: ProjectFs;
  /** The paths (relative to the project) that git ignores; folders are listed without their content. */
  listIgnoredPaths(): Promise<Array<string>>;
  /** Replaces the content of the project folder, and makes it a repository unless `init` is false. */
  loadProject(files: Array<PlaygroundFile>, options?: {init?: boolean}): void;
  /** Resolves once the guest is booted and Yarn is installed in it. */
  ready: Promise<void>;
  spawnShell(size: {cols: number, rows: number}): Promise<PlaygroundShell>;
  /** Boots the guest; the project folder can be used before that. */
  start(): void;
  /**
   * Changes the content of a file of the project, creating it if needed.
   *
   * The write is made by the guest. The page could change the shared folder
   * directly, but the guest wouldn't see it right: its kernel keeps what it
   * read of a file in memory, and has no way to tell that it changed behind
   * its back; programs would then read a mix of the old and new content.
   * Going through the guest also raises the notifications that programs
   * watching the folder (such as the daemon running tasks) rely on.
   */
  writeFile(path: string, content: string): Promise<void>;
};

/**
 * Setting PUBLIC_PLAYGROUND_WISP_URL to the url of a Wisp proxy
 * (https://github.com/MercuryWorkshop/wisp-protocol) gives the guest access
 * to the whole internet rather than to the npm registry only; it's what it
 * takes for the likes of `apk add` or `git clone` to work.
 */
function getWispUrl() {
  const env = import.meta.env as Record<string, string | undefined>;
  return env.PUBLIC_PLAYGROUND_WISP_URL || null;
}

function formatError(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

async function openYarnCache() {
  // The Cache API is only exposed on secure origins.
  if (typeof caches === `undefined`)
    return null;

  try {
    return await caches.open(YARN_CACHE_NAME);
  } catch {
    return null;
  }
}

async function readBody(response: Response, onProgress: (ratio: number | null) => void) {
  const total = Number(response.headers.get(`content-length`)) || 0;

  if (!response.body || total === 0) {
    onProgress(null);
    return new Uint8Array(await response.arrayBuffer());
  }

  const reader = response.body.getReader();
  const body = new Uint8Array(total);

  let received = 0;

  while (true) {
    const {done, value} = await reader.read();
    if (done)
      break;

    if (received + value.length > total)
      throw new Error(`The download is larger than announced`);

    body.set(value, received);
    received += value.length;

    onProgress(received / total);
  }

  return body.subarray(0, received);
}

function getReleaseUrl(version: string) {
  return `${YARN_RELEASES_URL}/${version}/${YARN_RELEASE_TARGET}`;
}

async function findLatestRelease() {
  try {
    const response = await fetch(YARN_LATEST_RELEASE_URL, {signal: AbortSignal.timeout(8000)});
    if (!response.ok)
      return null;

    const version = (await response.text()).trim();
    return /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version) ? version : null;
  } catch {
    return null;
  }
}

async function findCachedRelease(cache: Cache | null) {
  const prefix = `${YARN_RELEASES_URL}/`;
  const suffix = `/${YARN_RELEASE_TARGET}`;

  try {
    for (const {url} of await cache?.keys() ?? []) {
      if (url.startsWith(prefix) && url.endsWith(suffix)) {
        return url.slice(prefix.length, -suffix.length);
      }
    }
  } catch {}

  return null;
}

const memoryArchiveCache = new Map<string, Uint8Array>();

async function fetchYarnArchive(url: string, cache: Cache | null, onProgress: (ratio: number | null) => void) {
  const cached = await cache?.match(url);
  if (cached) {
    const archive = new Uint8Array(await cached.arrayBuffer());
    memoryArchiveCache.set(url, archive);
    return archive;
  }

  const response = await fetch(url);
  if (!response.ok)
    throw new Error(`HTTP ${response.status}`);

  const archive = await readBody(response, onProgress);

  memoryArchiveCache.clear();
  memoryArchiveCache.set(url, archive);

  // An archive never changes (those the website serves are named after
  // their content), so it's kept until the playground moves to another
  // one. Failures (such as a full quota) only cost a download.
  try {
    for (const request of await cache?.keys() ?? [])
      await cache?.delete(request);

    await cache?.put(url, new Response(archive as BodyInit, {headers: {'content-type': `application/zip`}}));
  } catch {}

  return archive;
}

const FETCH_CHUNK_SIZE = 64 * 1024;
const PROGRESS_BAR_WIDTH = 72;

function formatProgressBar(ratio: number) {
  const clamped = Math.min(1, Math.max(0, ratio));
  const filled = Math.round(clamped * PROGRESS_BAR_WIDTH);
  const percent = (clamped * 100).toFixed(1).padStart(5, ` `);

  return `\r${`#`.repeat(filled)}${` `.repeat(PROGRESS_BAR_WIDTH - filled)} ${percent}%`;
}

function normalizeFetchUrl(rawUrl: string) {
  if (!/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(rawUrl))
    return `https://${rawUrl}`;

  // The page runs over HTTPS in production, where plain HTTP fetches are
  // blocked as mixed content; upgrade Yarn's own endpoints transparently.
  if (rawUrl.startsWith(`http://repo.yarnpkg.com/`))
    return `https://${rawUrl.slice(`http://`.length)}`;

  return rawUrl;
}

async function writeBytes(writer: WritableStreamDefaultWriter<Uint8Array | string>, bytes: Uint8Array) {
  for (let offset = 0; offset < bytes.length; offset += FETCH_CHUNK_SIZE) {
    await writer.write(bytes.subarray(offset, offset + FETCH_CHUNK_SIZE));
  }
}

/**
 * Host command backing `/usr/local/bin/curl` inside the guest: downloads
 * URLs through the browser's `fetch()` (reusing Yarn's cached release archive
 * when available) and writes the response body to stdout.
 */
async function pgFetchCommand(ctx: HostCommandContext) {
  let fail = false;
  let silent = false;
  let showError = false;
  let progressBar = false;
  let rawUrl: string | null = null;

  for (const arg of ctx.args) {
    if (arg === `--fail`) {
      fail = true;
    } else if (arg === `--silent`) {
      silent = true;
    } else if (arg === `--show-error`) {
      showError = true;
    } else if (arg === `--progress-bar`) {
      progressBar = true;
    } else {
      rawUrl = arg;
    }
  }

  const stderr = ctx.stderr.getWriter();
  const stdout = ctx.stdout.getWriter();

  const reportError = async (message: string) => {
    if (!silent || showError) {
      await stderr.write(`${message}\n`);
    }
  };

  try {
    if (!rawUrl) {
      await reportError(`curl: no URL specified`);
      return 2;
    }

    const url = normalizeFetchUrl(rawUrl);
    const showProgress = progressBar && ctx.isTTY.stderr;

    const cachedBytes = memoryArchiveCache.get(url)
      ?? await (async () => {
        const cache = await openYarnCache();
        const match = await cache?.match(url);
        return match ? new Uint8Array(await match.arrayBuffer()) : null;
      })();

    if (cachedBytes) {
      if (showProgress)
        await stderr.write(`${formatProgressBar(1)}\n`);

      await writeBytes(stdout, cachedBytes);
      return 0;
    }

    let response: Response;
    try {
      response = await fetch(url, {signal: ctx.signal});
    } catch (error) {
      if (ctx.signal.aborted)
        return 130;

      await reportError(`curl: (7) Failed to fetch ${url}: ${formatError(error)}`);
      return 7;
    }

    if (!response.ok && fail) {
      await reportError(`curl: (22) The requested URL returned error: ${response.status}`);
      return 22;
    }

    if (!response.body) {
      const bytes = new Uint8Array(await response.arrayBuffer());

      if (showProgress)
        await stderr.write(`${formatProgressBar(1)}\n`);

      await writeBytes(stdout, bytes);
      return 0;
    }

    const total = Number(response.headers.get(`content-length`)) || 0;
    const reader = response.body.getReader();

    let received = 0;

    while (true) {
      const {done, value} = await reader.read();
      if (done)
        break;

      await writeBytes(stdout, value);
      received += value.length;

      if (showProgress && total > 0) {
        await stderr.write(formatProgressBar(received / total));
      }
    }

    if (showProgress)
      await stderr.write(`${formatProgressBar(1)}\n`);

    return 0;
  } finally {
    stdout.releaseLock();
    stderr.releaseLock();
  }
}

type YarnCandidate = {
  label: string;
  url: string;
};

/**
 * Lists what the sandbox may run, by order of preference; the first one
 * that can be obtained wins.
 */
async function * listYarnCandidates(yarn: PlaygroundYarn, cache: Cache | null): AsyncGenerator<YarnCandidate> {
  if (yarn.kind === `archive`) {
    yield {label: formatPlaygroundYarn(yarn), url: yarn.url};
    return;
  }

  let note = ``;

  // CI publishes the build of a commit once it's done with it, and never
  // does if it failed: whether it's there is only known by asking for it.
  if (yarn.kind === `commit`) {
    yield {label: formatYarnVersion(yarn.version), url: getReleaseUrl(yarn.version)};

    const commit = yarn.version.match(/\.hash-([0-9a-f]{7})/)?.[1];
    note = commit ? ` (no build of ${commit})` : ``;
  }

  // The latest release is looked up from the page rather than only when the
  // website is built: the deploy a release triggers runs before the release
  // is published. What the website was built with and what the last visit
  // left in the cache cover for lookups that fail, such as when offline.
  const releases = [
    await findLatestRelease(),
    yarn.kind === `commit` ? yarn.release : yarn.version,
    await findCachedRelease(cache),
  ];

  for (const version of new Set(releases)) {
    if (version !== null) {
      yield {label: `${formatYarnVersion(version)}${note}`, url: getReleaseUrl(version)};
    }
  }
}

async function fetchYarnBinaries(yarn: PlaygroundYarn, onLabel: (label: string) => void, onProgress: (ratio: number | null) => void) {
  const cache = await openYarnCache();

  let archive: Uint8Array | null = null;
  let failure = `Couldn't find out which release of Yarn is the latest`;

  for await (const candidate of listYarnCandidates(yarn, cache)) {
    onLabel(candidate.label);

    try {
      archive = await fetchYarnArchive(candidate.url, cache, onProgress);
      break;
    } catch (error) {
      failure = `Couldn't download Yarn ${candidate.label} (${formatError(error)})`;
      console.debug(`[playground] ${failure}`);
    }
  }

  if (!archive)
    throw new Error(failure);

  return {
    packageManager: await extractZipEntry(archive, `yarn-bin`),
    switch: await extractZipEntry(archive, `yarn`),
  };
}

/**
 * The kernel can read an image straight from its url, a range at a time, but
 * that hinges on how the host serves ranges (compressing them, for one,
 * corrupts what the browser caches). The image is small: it's downloaded in
 * full instead, and served to the guest from memory.
 */
async function fetchDistro() {
  const response = await fetch(DISTRO_URL);
  if (!response.ok)
    throw new Error(`Couldn't download the sandbox image (HTTP ${response.status})`);

  const image = new Uint8Array(await response.arrayBuffer());

  return new BaseDisk({
    identity: DISTRO_URL,
    read: (offset, length) => image.subarray(offset, offset + length),
    size: image.length,
  });
}

async function registryRoute(request: Request) {
  const url = new URL(request.url);
  const headers = new Headers();

  const accept = request.headers.get(`accept`);
  if (accept)
    headers.set(`accept`, accept);

  const send = (base: string) => fetch(`${base}${url.pathname}${url.search}`, {
    headers,
    method: request.method,
  });

  // Everything but the metadata and the tarballs, such as the dist-tags
  // that `yarn npm tag` reads from `/-/package/<name>/dist-tags`.
  const isService = url.pathname.startsWith(`/-/`);

  let response: Response;
  try {
    response = await send(isService ? getRegistryMirrorUrl() : REGISTRY_UPSTREAM);
  } catch (error) {
    if (isService)
      throw error;

    // A failed request is all the page gets when the registry answers with
    // an error; the mirror tells which one it was.
    try {
      response = await send(getRegistryMirrorUrl());
    } catch {
      // The mirror only answers the Yarn websites. Anywhere else (a local
      // server, say), Yarn is told what most likely happened rather than
      // that the network is down.
      if (navigator.onLine)
        return Response.json({error: `Not found`}, {status: 404});

      throw error;
    }
  }

  const contentType = response.headers.get(`content-type`) ?? ``;
  if (!contentType.includes(`json`))
    return response;

  // Package metadata list absolute tarball urls; pointing them at the routed
  // host keeps the downloads on fetch() too (and, since they then match the
  // configured registry, out of the lockfile).
  const metadata = (await response.text()).replaceAll(`${REGISTRY_UPSTREAM}/`, `http://${REGISTRY_HOST}/`);

  return new Response(metadata, {
    headers: {'content-type': contentType},
    status: response.status,
  });
}

async function auditRoute(request: Request) {
  const {pathname} = new URL(request.url);
  const headers = new Headers();

  const contentType = request.headers.get(`content-type`);
  if (contentType)
    headers.set(`content-type`, contentType);

  const hasBody = request.method !== `GET` && request.method !== `HEAD`;

  return await fetch(`${getRegistryMirrorUrl()}${pathname}`, {
    body: hasBody ? await request.arrayBuffer() : undefined,
    headers,
    method: request.method,
  });
}

async function nodeRoute(request: Request) {
  const {pathname} = new URL(request.url);
  const mirrorUrl = getNodeMirrorUrl();

  // The list of releases Yarn picks from, narrowed down to those the
  // sandbox can run.
  if (pathname === `/index.json`) {
    const response = await fetch(`${mirrorUrl}/index.json`);
    if (!response.ok)
      return response;

    const releases = await response.json() as Array<{files: Array<string>, version: string}>;
    return Response.json(releases.filter(release => release.files.includes(NODE_MIRROR_PLATFORM)));
  }

  const archive = pathname.match(/^\/(v[^/]+)\/node-\1-(.+)\.(tar\.gz|tar\.xz)$/);
  if (!archive || (archive[2] !== NODE_PLATFORM && archive[2] !== NODE_MIRROR_PLATFORM))
    return new Response(`Not available in the playground`, {status: 404});

  return await fetch(`${mirrorUrl}/${archive[1]}/node-${archive[1]}-${NODE_MIRROR_PLATFORM}.${archive[3]}`);
}

function resolveGuestPath(cwd: string, target: string) {
  const segments: Array<string> = [];

  for (const segment of (target.startsWith(`/`) ? target : `${cwd}/${target}`).split(`/`)) {
    if (segment === `..`) {
      segments.pop();
    } else if (segment !== `` && segment !== `.`) {
      segments.push(segment);
    }
  }

  return `/${segments.join(`/`)}`;
}

export function createPlaygroundRuntime({onOpenFile, onStage, onYarnLabel, yarn}: PlaygroundRuntimeOptions): PlaygroundRuntime {
  const fs = new MemoryFs();

  let disposed = false;
  let started = false;
  let vm: KernelInstance | null = null;

  let settleReady: {resolve: () => void, reject: (error: unknown) => void};
  const ready = new Promise<void>((resolve, reject) => {
    settleReady = {resolve, reject};
  });

  // Consumers are told about failures through onStage.
  ready.catch(() => {});

  function openInEditor(cwd: string, target: string) {
    const guestPath = resolveGuestPath(cwd, target);
    if (!guestPath.startsWith(`${PROJECT_PATH}/`))
      throw new Error(`${target}: only files from ${PROJECT_PATH} can be opened in the editor`);

    const projectPath = guestPath.slice(PROJECT_PATH.length);

    const type = fs.stat(projectPath)?.type;
    if (type === `dir`)
      throw new Error(`${target}: is a directory`);

    if (!type)
      fs.writeFile(projectPath, ``);

    onOpenFile(projectPath.slice(1));
  }

  // Chained so that a project is never prepared while the previous run is
  // still going; shells wait for the last one.
  let projectReady = Promise.resolve();
  let shouldInitProject = true;

  function prepareProject() {
    const kernel = vm;
    if (!kernel)
      return;

    projectReady = projectReady.then(async () => {
      try {
        await kernel.exec(`sh`, [`-c`, PREPARE_PROJECT_AS_ROOT], {user: `root`});

        if (!shouldInitProject)
          return;

        // Read at the last moment: when projects are loaded in a row, only
        // the last one is still there. A project without a manifest (or with
        // a broken one, which a tutorial may be about) keeps it as it is.
        let tutorialManifest: Record<string, unknown> | null = null;
        try {
          tutorialManifest = JSON.parse(fs.readText(`/package.json`));
        } catch {}

        const name = typeof tutorialManifest?.name === `string`
          ? tutorialManifest.name
          : `playground`;

        const manifest = `${JSON.stringify({name}, null, 2)}\n`;

        const prepare = await kernel.exec(`sh`, [`-c`, PREPARE_PROJECT], {env: SHELL_ENV, input: manifest});
        if (prepare.exitCode !== 0)
          return;

        if (tutorialManifest !== null) {
          const generatedManifest = JSON.parse(prepare.stdout);
          const projectManifest = mergeManifests(generatedManifest, tutorialManifest);

          await writeFromGuest(kernel, `package.json`, `${JSON.stringify(projectManifest, null, 2)}\n`);
        }

        await kernel.exec(`sh`, [`-c`, FINISH_PROJECT], {env: SHELL_ENV});
      } catch {
        // The project is usable as it is; it just won't be a repository.
      }
    });
  }

  // The content each file is being given; keystrokes that pile up while a
  // write is running are folded into the next one.
  const pendingWrites = new Map<string, {content: string, done: Promise<void>}>();

  function writeFromPage(path: string, content: string) {
    const mode = fs.stat(`/${path}`)?.mode;
    fs.writeFile(`/${path}`, content, mode === undefined ? undefined : {mode});
  }

  async function writeFromGuest(kernel: KernelInstance, path: string, content: string) {
    // Writing in place keeps the mode of the file (an edited script stays
    // executable).
    const result = content === ``
      ? await kernel.exec(`sh`, [`-c`, WRITE_EMPTY_FILE, `${PROJECT_PATH}/${path}`])
      : await kernel.exec(`sh`, [`-c`, WRITE_FILE, `${PROJECT_PATH}/${path}`], {input: content});

    if (result.exitCode !== 0) {
      throw new Error(`Couldn't write ${path}`);
    }
  }

  function writeFile(path: string, content: string) {
    const kernel = vm;

    // Until the guest is up it hasn't read anything, so there's nothing it
    // could get wrong.
    if (!kernel || disposed) {
      writeFromPage(path, content);
      return Promise.resolve();
    }

    const pending = pendingWrites.get(path);
    if (pending) {
      pending.content = content;
      return pending.done;
    }

    const entry = {content, done: Promise.resolve()};

    entry.done = (async () => {
      try {
        // A project that's being prepared is about to be committed.
        await projectReady;

        let written: string;
        do {
          written = entry.content;
          await writeFromGuest(kernel, path, written);
        } while (entry.content !== written && !disposed);
      } catch {
        // Better a write the guest may misread than a lost one.
        writeFromPage(path, entry.content);
      } finally {
        pendingWrites.delete(path);
      }
    })();

    pendingWrites.set(path, entry);
    return entry.done;
  }

  async function boot() {
    const bootStart = performance.now();

    // Where the time goes is worth knowing when the sandbox feels slow.
    const trace = (step: string) => {
      console.debug(`[playground] ${step} after ${Math.round(performance.now() - bootStart)}ms`);
    };

    const support = await checkSupport();
    if (!support.ok)
      throw new Error(`This browser can't run the playground: ${support.problems.join(`; `)}`);

    onStage({kind: `download`, ratio: null});

    // The kernel boots in a fraction of the time the download takes, so both
    // are started at once.
    const yarnBinariesPromise = fetchYarnBinaries(yarn, onYarnLabel, ratio => {
      onStage({kind: `download`, ratio});
    });

    // Avoids an unhandled rejection if the boot fails first.
    yarnBinariesPromise.catch(() => {});

    const distro = await fetchDistro();
    const wispUrl = getWispUrl();

    const kernel = await createKernel({
      commands: {
        code: ctx => {
          if (ctx.args.length === 0)
            throw new Error(`usage: code <file>...`);

          for (const target of ctx.args) {
            openInEditor(ctx.cwd, target);
          }
        },
        'pg-fetch': pgFetchCommand,
      },
      distro,
      kernel: kernelUrl,
      log: message => console.debug(message),
      mounts: {[PROJECT_PATH]: fs},
      net: requestRoutes(fetchRoutes(wispUrl ? wispBackend(wispUrl) : undefined, {
        [NODE_DIST_HOST]: nodeRoute,
        [REGISTRY_HOST]: registryRoute,
      }), {
        [AUDIT_HOST]: auditRoute,
      }),
    });

    if (disposed) {
      kernel.stop();
      return;
    }

    vm = kernel;
    trace(`kernel booted`);

    // The files the sandbox needs on top of its image. They're only mounted
    // for as long as it takes to copy them onto the guest's own disk, so that
    // nothing is kept twice in memory.
    const tools = new MemoryFs();
    tools.writeFile(`/node`, NODE_SHIM, {mode: 0o755});
    tools.writeFile(`/gitconfig`, GIT_CONFIG);
    tools.writeFile(`/profile.sh`, SHELL_PROFILE);

    for (const [name, target] of Object.entries(WRAPPED_COMMANDS))
      tools.writeFile(`/wrappers/${name}`, createCommandWrapper(name, target), {mode: 0o755});

    tools.writeFile(`/wrappers/curl`, CURL_WRAPPER, {mode: 0o755});
    tools.writeFile(`/wrappers/bash`, BASH_WRAPPER, {mode: 0o755});

    const toolsMount = await kernel.mount(TOOLS_PATH, tools, {readOnly: true});

    // Without a usable image the kernel falls back to a bare rescue shell;
    // better to fail than to pretend that's the sandbox.
    const setup = await kernel.exec(`sh`, [`-c`, [
      `grep -q '^user:' /etc/passwd`,
      `mkdir -p ${YARN_HOME} ${WRAPPERS_PATH} ${SHIMS_PATH}`,
      `[ ! -f ${WRAPPERS_PATH}/curl ] || mv ${WRAPPERS_PATH}/curl ${WRAPPERS_PATH}/curl.orig`,
      `cp -p ${TOOLS_PATH}/wrappers/* ${WRAPPERS_PATH}/`,
      `rm -f ${SHIMS_PATH}/node ${SHIMS_PATH}/npm ${SHIMS_PATH}/npx`,
      `cp -p ${TOOLS_PATH}/node ${SHIMS_PATH}/`,
      `cp ${TOOLS_PATH}/gitconfig /etc/gitconfig`,
      `cp ${TOOLS_PATH}/profile.sh /etc/profile.d/playground.sh`,
    ].join(` && `)], {user: `root`});

    if (setup.exitCode !== 0)
      throw new Error(`Failed to set up the sandbox${setup.stderr.trim() ? `: ${setup.stderr.trim()}` : ``}`);

    await toolsMount.unmount().catch(() => {});
    trace(`tools installed`);

    const yarnBinaries = await yarnBinariesPromise;
    if (disposed)
      return;

    trace(`Yarn downloaded`);

    onStage({kind: `setup`});

    const yarnFiles = new MemoryFs();
    yarnFiles.writeFile(`/yarn-bin`, yarnBinaries.packageManager, {mode: 0o755});
    yarnFiles.writeFile(`/yarn`, yarnBinaries.switch, {mode: 0o755});

    const yarnMount = await kernel.mount(TOOLS_PATH, yarnFiles, {readOnly: true});

    const install = await kernel.exec(`cp`, [`-p`, `${TOOLS_PATH}/yarn`, `${TOOLS_PATH}/yarn-bin`, `${YARN_HOME}/`], {user: `root`});
    if (install.exitCode !== 0)
      throw new Error(`Failed to install Yarn in the sandbox: ${install.stderr.trim()}`);

    await yarnMount.unmount().catch(() => {});
    trace(`Yarn installed`);

    prepareProject();
    await projectReady;
    trace(`project prepared`);

    if (!disposed) {
      onStage({kind: `ready`});
    }
  }

  return {
    fs,
    ready,

    start() {
      if (started)
        return;

      started = true;

      boot().then(settleReady.resolve, error => {
        if (!disposed)
          onStage({kind: `error`, message: formatError(error)});

        settleReady.reject(error);
      });
    },

    isWriting(path) {
      return pendingWrites.has(path);
    },

    writeFile,

    loadProject(files, {init = true} = {}) {
      shouldInitProject = init;

      for (const name of fs.list(`/`))
        fs.rm(`/${name}`, {force: true, recursive: true});

      for (const file of files)
        fs.writeFile(`/${file.path}`, file.content);

      // Before the guest is up there's nothing to do: the project the page
      // settled on is prepared as part of the boot.
      if (!disposed) {
        prepareProject();
      }
    },

    async listIgnoredPaths() {
      if (!vm || disposed)
        return [];

      try {
        const result = await vm.exec(WRAPPED_COMMANDS.git, [`ls-files`, `--others`, `--ignored`, `--exclude-standard`, `--directory`, `-z`], {cwd: PROJECT_PATH});
        if (result.exitCode !== 0)
          return [];

        return result.stdout.split(`\0`).filter(Boolean).map(path => path.replace(/\/$/, ``));
      } catch {
        return [];
      }
    },

    async spawnShell({cols, rows}) {
      await ready;
      await projectReady;

      return await vm!.spawn(`/bin/bash`, [`-l`], {
        cols,
        cwd: PROJECT_PATH,
        env: SHELL_ENV,
        rows,
      });
    },

    dispose() {
      disposed = true;

      vm?.stop();
    },
  };
}
