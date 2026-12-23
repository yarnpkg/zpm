import {Filename, PortablePath, ppath, xfs} from '@yarnpkg/fslib';

import * as tests                           from './tests';
import * as yarn                            from './yarn';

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

export const readManifest = (path: PortablePath) => {
  return xfs.readFilePromise(ppath.join(path, `Cargo.toml`), `utf8`);
};
