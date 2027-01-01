import {Filename, PortablePath, npath, ppath, xfs} from '@yarnpkg/fslib';
import {execFileSync}                              from 'child_process';
import {pathToFileURL}                             from 'url';

import * as tests                                  from './tests';
import * as yarn                                   from './yarn';

export async function writeFiles(path: PortablePath, files: Record<string, string>) {
  for (const [name, content] of Object.entries(files)) {
    const filePath = ppath.join(path, name as PortablePath);

    await xfs.mkdirPromise(ppath.dirname(filePath), {recursive: true});
    await xfs.writeFilePromise(filePath, content);

    // Cargo refuses the crates without any source
    if (ppath.basename(filePath) === `Cargo.toml` && content.includes(`[package]`)) {
      const sourcePath = ppath.join(ppath.dirname(filePath), `src/lib.rs`);

      await xfs.mkdirPromise(ppath.dirname(sourcePath), {recursive: true});
      await xfs.appendFilePromise(sourcePath, ``);
    }
  }
}

export function makeCrate(name: string, rest: string = ``) {
  return `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n${rest}`;
}

export async function setupCargoIsland(path: PortablePath, workspaces: Array<string> = [`*`]) {
  const registryUrl = await tests.startPackageServer();

  await yarn.writeConfiguration(path, {
    cargoRegistryServer: `${registryUrl}/cargo/`,
    unstableIslands: {
      rust: {workspaces, linker: `cargo`},
    },
  });
}

export async function readIsland(path: PortablePath) {
  const lockfile = JSON.parse(await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`));

  return lockfile.islands.rust;
}

/**
 * The packages an island resolved to, except for the crates of the project.
 */
export async function readCrates(path: PortablePath) {
  const island: Record<string, {resolution: {resolution: string}}> = await readIsland(path);

  return Object.values(island)
    .map(entry => entry.resolution.resolution)
    .filter(locator => locator.includes(`@cargo:`))
    .sort();
}

/**
 * Sets up a project made of a single crate with the given dependencies.
 */
export async function writeApp(path: PortablePath, dependencies: string, rest: string = ``) {
  await writeFiles(path, {
    [`crates/app/Cargo.toml`]: makeCrate(`app`, `${rest}[dependencies]\n${dependencies}\n`),
  });
}

export const readLock = (path: PortablePath) => {
  return xfs.readFilePromise(ppath.join(path, `Cargo.lock`), `utf8`);
};

/**
 * The packages of a Cargo.lock, without their checksums.
 */
export async function readLockedVersions(path: PortablePath) {
  return [...(await readLock(path)).matchAll(/^name = "(.*)"\nversion = "(.*)"$/gm)].map(match => `${match[1]}@${match[2]}`);
}

export const VENDOR_PATH = `.yarn/ignore/cargo/rust/vendor`;
export const VENDOR_CONFIG_PATH = `.yarn/ignore/cargo/rust/config.toml`;

export function hasCargo() {
  try {
    execFileSync(`cargo`, [`--version`], {stdio: `ignore`});
    return true;
  } catch {
    return false;
  }
}

export const readManifest = (path: PortablePath) => {
  return xfs.readFilePromise(ppath.join(path, `Cargo.toml`), `utf8`);
};

const gitEnv = {
  ...process.env,
  [`GIT_CONFIG_GLOBAL`]: `/dev/null`,
  [`GIT_AUTHOR_NAME`]: `Yarn`,
  [`GIT_AUTHOR_EMAIL`]: `yarn@example.org`,
  [`GIT_COMMITTER_NAME`]: `Yarn`,
  [`GIT_COMMITTER_EMAIL`]: `yarn@example.org`,
};

export function git(path: PortablePath, ...args: Array<string>) {
  return execFileSync(`git`, args, {cwd: npath.fromPortablePath(path), env: gitEnv, encoding: `utf8`}).trim();
}

/**
 * Commits the files to a git repository, which gets created if needed.
 * Returns the new commit.
 */
export async function commitFiles(path: PortablePath, files: Record<string, string>) {
  if (!xfs.existsSync(ppath.join(path, `.git`))) {
    await xfs.mkdirPromise(path, {recursive: true});
    git(path, `init`, `--quiet`, `--initial-branch=main`);
  }

  await writeFiles(path, files);

  git(path, `add`, `.`);
  git(path, `commit`, `--quiet`, `--message`, `Update`);

  return git(path, `rev-parse`, `HEAD`);
}

export function getRepositoryUrl(path: PortablePath) {
  return pathToFileURL(npath.fromPortablePath(path)).toString();
}
