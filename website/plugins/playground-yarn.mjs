import {execFileSync}                    from 'node:child_process';
import {createHash}                      from 'node:crypto';
import {copyFile, mkdir, readFile, stat} from 'node:fs/promises';
import {createReadStream, readFileSync}  from 'node:fs';
import path                              from 'node:path';

// Which Yarn the sandbox of the playground runs depends on where the website
// is built:
//
// - Deploy previews run the commit they preview, which CI builds for the
//   sandbox's platform and repo.yarnpkg.com serves like a release. That
//   build only exists once CI is done with the commit, and never does if it
//   failed: the page falls back to the latest release, and says so.
//
// - Everything else (production, local development) runs the latest
//   release. The page looks it up when it loads; the one known when the
//   website is built is what it shows in the meantime and falls back to.
//
// - PLAYGROUND_YARN_ARCHIVE points the page at an archive of one's own
//   instead, such as the one scripts/playground-yarn.mjs builds out of the
//   checkout; the website then serves it itself.
//
// - PLAYGROUND_YARN_BUILD makes the website build run that script, and use
//   its result. It's a way for deploy previews not to depend on CI, at the
//   cost of a few more minutes per build.
const ARCHIVE_VARIABLE = `PLAYGROUND_YARN_ARCHIVE`;
const BUILD_VARIABLE = `PLAYGROUND_YARN_BUILD`;

const LATEST_RELEASE_URL = `https://repo.yarnpkg.com/channels/default/canary`;
const LATEST_RELEASE_LIFETIME = 5 * 60 * 1000;

const ARCHIVE_ROUTE = /^\/playground\/yarn-[0-9a-f]+\.zip$/;

// Netlify's contexts for what isn't the production website.
const PREVIEW_CONTEXTS = new Set([`deploy-preview`, `branch-deploy`]);

function isDeployPreview() {
  return process.env.NETLIFY === `true` && PREVIEW_CONTEXTS.has(process.env.CONTEXT ?? ``);
}

// This file is also bundled into the page that asks which Yarn to run, so
// where it is says nothing about where the repository is; git knows.
function git(...args) {
  return execFileSync(`git`, args, {encoding: `utf8`, stdio: [`ignore`, `pipe`, `ignore`]}).trim();
}

/**
 * The version of the build of a commit (by default, the one that's checked
 * out), as CI computes it (.github/actions/build): it's both what the
 * binaries report and what the build is published under.
 */
export function getCommitVersion(commit = `HEAD`) {
  const manifest = readFileSync(path.join(git(`rev-parse`, `--show-toplevel`), `packages/zpm-switch/Cargo.toml`), `utf8`);

  const base = manifest.match(/^version = "(\d+\.\d+\.\d+)/m)?.[1];
  if (!base)
    throw new Error(`Couldn't find the version of Yarn in packages/zpm-switch/Cargo.toml`);

  const hash = git(`rev-parse`, `--verify`, `${commit}^{commit}`);
  const date = git(`show`, `-s`, `--format=%cd`, `--date=format:%Y%m%d`, hash);

  return `${base}-git.${date}.hash-${hash}`;
}

/** The version of Yarn an archive says it holds, in the comment scripts/playground-yarn.mjs gives it. */
function readArchiveVersion(archive) {
  for (let offset = archive.length - 22; offset >= Math.max(0, archive.length - 22 - 0xffff); offset--) {
    if (archive.readUInt32LE(offset) === 0x06054b50) {
      const comment = archive.subarray(offset + 22, offset + 22 + archive.readUInt16LE(offset + 20)).toString();
      return comment.match(/^yarn@(\S+)$/)?.[1] ?? null;
    }
  }

  return null;
}

const archives = new Map();

async function getArchive() {
  const value = process.env[ARCHIVE_VARIABLE];
  if (!value)
    return null;

  const archivePath = path.resolve(value);

  let stats;
  try {
    stats = await stat(archivePath);
  } catch {
    throw new Error(`${ARCHIVE_VARIABLE} points to ${archivePath}, which doesn't exist`);
  }

  // The archive may be rebuilt while the development server runs.
  const key = `${archivePath}:${stats.size}:${stats.mtimeMs}`;

  let archive = archives.get(key);
  if (!archive) {
    const content = await readFile(archivePath);

    // The page keeps what it downloads for the next visits, by url: naming
    // the archive after its content is what makes it notice a new build.
    const hash = createHash(`sha256`).update(content).digest(`hex`).slice(0, 16);

    archive = {
      path: archivePath,
      size: stats.size,
      url: `/playground/yarn-${hash}.zip`,
      version: readArchiveVersion(content),
    };

    archives.clear();
    archives.set(key, archive);
  }

  return archive;
}

let latestRelease = null;

async function findLatestRelease() {
  if (latestRelease && Date.now() - latestRelease.time < LATEST_RELEASE_LIFETIME)
    return latestRelease.version;

  let version = null;
  try {
    const response = await fetch(LATEST_RELEASE_URL, {signal: AbortSignal.timeout(10000)});
    const body = response.ok ? (await response.text()).trim() : ``;

    if (/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(body)) {
      version = body;
    }
  } catch {}

  // Not knowing isn't a reason to fail the build: the page asks again.
  if (version)
    latestRelease = {time: Date.now(), version};

  return version;
}

/**
 * What the playground page is told about the Yarn to run.
 *
 * @returns {Promise<import('../src/components/playground/yarn').PlaygroundYarn>}
 */
export async function describePlaygroundYarn() {
  const archive = await getArchive();
  if (archive)
    return {kind: `archive`, url: archive.url, version: archive.version};

  const release = await findLatestRelease();

  if (isDeployPreview()) {
    try {
      return {kind: `commit`, release, version: getCommitVersion(process.env.COMMIT_REF || `HEAD`)};
    } catch (error) {
      console.warn(`[playground-yarn] Couldn't tell which commit is being previewed, the playground will run the latest release: ${error.message}`);
    }
  }

  return {kind: `release`, version: release};
}

export default function playgroundYarn() {
  return {
    name: `playground-yarn`,
    hooks: {
      'astro:config:setup': async ({command, logger}) => {
        if (command !== `build` || process.env[ARCHIVE_VARIABLE] || !process.env[BUILD_VARIABLE])
          return;

        try {
          const {buildYarnArchive} = await import(`../scripts/playground-yarn.mjs`);
          const {archivePath} = buildYarnArchive({log: message => logger.info(message)});

          process.env[ARCHIVE_VARIABLE] = archivePath;
        } catch (error) {
          // A website whose playground runs something else (and says so) is
          // worth more than no website.
          logger.warn(`Couldn't build Yarn for the playground: ${error.message}`);
        }
      },

      'astro:server:setup': ({server}) => {
        server.middlewares.use((req, res, next) => {
          if (!ARCHIVE_ROUTE.test(req.url?.split(`?`)[0] ?? ``))
            return next();

          return getArchive().then(archive => {
            if (!archive)
              return next();

            res.setHeader(`Content-Type`, `application/zip`);
            res.setHeader(`Content-Length`, archive.size);

            return createReadStream(archive.path).pipe(res);
          }, next);
        });
      },

      'astro:build:done': async ({dir}) => {
        const archive = await getArchive();
        if (!archive)
          return;

        const target = new URL(archive.url.slice(1), dir);

        await mkdir(new URL(`./`, target), {recursive: true});
        await copyFile(archive.path, target);
      },
    },
  };
}
