import kernelUrl                                                                  from 'unkernel/unkernel.wasm?url';
import {BaseDisk, checkSupport, createKernel, fetchRoutes, MemoryFs, wispBackend} from 'unkernel/web';
import type {KernelInstance, MemoryFsChange, Pty}                                 from 'unkernel/web';

import type {PlaygroundFile}                                                      from '../../playground/types';

import {extractZipEntry}                                                          from './zip';

/** Where the project is mounted in the guest; `ProjectFs` paths are relative to it. */
export const PROJECT_PATH = `/home/user/project`;

const DISTRO_URL = `/playground/alpine.erofs`;
const TOOLS_PATH = `/mnt/playground`;

const YARN_RELEASE_TARGET = `aarch64-unknown-linux-musl`;
const YARN_CACHE_NAME = `yarn-playground`;

// The guest has no route to the internet by default: browsers can't open raw
// TCP sockets. Plain HTTP requests to this (made up) host are answered by the
// page's own fetch(), which is enough to give Yarn access to the npm registry.
const REGISTRY_HOST = `registry.playground`;
const REGISTRY_UPSTREAM = `https://registry.npmjs.org`;

const YARN_PATH = `/usr/local/bin/yarn`;

// Yarn runs package scripts through bash, which the base image doesn't ship.
// The shim sits last on the PATH, so a real bash wins if one gets installed.
const BASH_SHIM_PATH = `/usr/lib/kw/bin/bash`;
const BASH_SHIM = `#!/bin/sh\nexec /bin/sh "$@"\n`;

const SHELL_ENV = {
  YARN_NPM_REGISTRY_SERVER: `http://${REGISTRY_HOST}`,
  YARN_UNSAFE_HTTP_WHITELIST: REGISTRY_HOST,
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
  version: string;
};

export type PlaygroundRuntime = {
  dispose(): void;
  /** The project folder, shared live between the page and the guest. */
  fs: ProjectFs;
  loadProject(files: Array<PlaygroundFile>): void;
  /** Resolves once the guest is booted and Yarn is installed in it. */
  ready: Promise<void>;
  spawnShell(size: {cols: number, rows: number}): Promise<PlaygroundShell>;
  /** Boots the guest; the project folder can be used before that. */
  start(): void;
};

/**
 * Setting PUBLIC_PLAYGROUND_WISP_URL to the url of a Wisp proxy
 * (https://github.com/MercuryWorkshop/wisp-protocol) gives the guest access
 * to the whole internet rather than to the npm registry only; it's what it
 * takes for `apk add` (and so for installing Node.js) to work.
 */
function getWispUrl() {
  const env = import.meta.env as Record<string, string | undefined>;
  return env.PUBLIC_PLAYGROUND_WISP_URL || null;
}

function dirname(path: string) {
  return path.slice(0, path.lastIndexOf(`/`));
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

async function fetchYarnBinary(version: string, onProgress: (ratio: number | null) => void) {
  const url = `https://repo.yarnpkg.com/releases/${version}/${YARN_RELEASE_TARGET}`;
  const cache = await openYarnCache();

  let archive: Uint8Array | null = null;

  const cached = await cache?.match(url);
  if (cached)
    archive = new Uint8Array(await cached.arrayBuffer());

  if (!archive) {
    const response = await fetch(url);
    if (!response.ok)
      throw new Error(`Couldn't download Yarn ${version} (HTTP ${response.status})`);

    archive = await readBody(response, onProgress);

    // A release never changes, so it's kept until the playground moves to
    // another version. Failures (such as a full quota) only cost a download.
    try {
      for (const request of await cache?.keys() ?? [])
        await cache?.delete(request);

      await cache?.put(url, new Response(archive as BodyInit, {headers: {'content-type': `application/zip`}}));
    } catch {}
  }

  return await extractZipEntry(archive, `yarn-bin`);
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

  for (const name of [`accept`, `content-type`]) {
    const value = request.headers.get(name);

    if (value) {
      headers.set(name, value);
    }
  }

  const hasBody = request.method !== `GET` && request.method !== `HEAD`;

  const response = await fetch(`${REGISTRY_UPSTREAM}${url.pathname}${url.search}`, {
    body: hasBody ? await request.arrayBuffer() : undefined,
    headers,
    method: request.method,
  });

  const contentType = response.headers.get(`content-type`) ?? ``;
  if (!contentType.includes(`json`))
    return response;

  // Package metadata list absolute tarball urls; pointing them at the routed
  // host keeps the downloads on fetch() too (and, since they then match the
  // configured registry, out of the lockfile).
  const body = (await response.text()).replaceAll(`${REGISTRY_UPSTREAM}/`, `http://${REGISTRY_HOST}/`);

  return new Response(body, {
    headers: {'content-type': contentType},
    status: response.status,
  });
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

export function createPlaygroundRuntime({onOpenFile, onStage, version}: PlaygroundRuntimeOptions): PlaygroundRuntime {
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

  async function boot() {
    const support = await checkSupport();
    if (!support.ok)
      throw new Error(`This browser can't run the playground: ${support.problems.join(`; `)}`);

    onStage({kind: `download`, ratio: null});

    // The kernel boots in a fraction of the time the download takes, so both
    // are started at once.
    const yarnBinaryPromise = fetchYarnBinary(version, ratio => {
      onStage({kind: `download`, ratio});
    });

    // Avoids an unhandled rejection if the boot fails first.
    yarnBinaryPromise.catch(() => {});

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
      },
      distro,
      kernel: kernelUrl,
      log: message => console.debug(message),
      mounts: {[PROJECT_PATH]: fs},
      net: fetchRoutes(wispUrl ? wispBackend(wispUrl) : undefined, {[REGISTRY_HOST]: registryRoute}),
    });

    if (disposed) {
      kernel.stop();
      return;
    }

    vm = kernel;

    const yarnBinary = await yarnBinaryPromise;
    if (disposed)
      return;

    // The tools are only mounted for as long as it takes to copy them onto
    // the guest's own disk, so the binary isn't kept twice in memory.
    const tools = new MemoryFs();
    tools.writeFile(`/yarn`, yarnBinary, {mode: 0o755});
    tools.writeFile(`/bash`, BASH_SHIM, {mode: 0o755});

    const toolsMount = await kernel.mount(TOOLS_PATH, tools, {readOnly: true});

    onStage({kind: `setup`});

    // Without a usable image the kernel falls back to a bare rescue shell;
    // better to fail than to pretend that's the sandbox.
    const setup = await kernel.exec(`sh`, [`-c`, [
      `grep -q '^user:' /etc/passwd`,
      `mkdir -p ${dirname(YARN_PATH)} ${dirname(BASH_SHIM_PATH)}`,
      `cp ${TOOLS_PATH}/yarn ${YARN_PATH}`,
      `cp ${TOOLS_PATH}/bash ${BASH_SHIM_PATH}`,
      `chmod 755 ${YARN_PATH} ${BASH_SHIM_PATH}`,
    ].join(` && `)], {user: `root`});

    if (setup.exitCode !== 0)
      throw new Error(`Failed to set up the sandbox${setup.stderr.trim() ? `: ${setup.stderr.trim()}` : ``}`);

    await toolsMount.unmount().catch(() => {});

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

    loadProject(files) {
      for (const name of fs.list(`/`))
        fs.rm(`/${name}`, {force: true, recursive: true});

      for (const file of files) {
        fs.writeFile(`/${file.path}`, file.content);
      }
    },

    async spawnShell({cols, rows}) {
      await ready;

      return await vm!.spawn(`/bin/sh`, [`-l`], {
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
