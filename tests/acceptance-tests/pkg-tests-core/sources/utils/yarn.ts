import {DEFAULT_RC_FILENAME, Manifest}      from '@yarnpkg/core';
import {PortablePath, ppath, Filename, xfs} from '@yarnpkg/fslib';

import * as fsUtils                         from './fs';

export async function readConfiguration(dir: PortablePath, {filename = DEFAULT_RC_FILENAME}: {filename?: Filename} = {}) {
  return await fsUtils.readSyml(ppath.join(dir, filename));
}

export async function writeConfiguration(dir: PortablePath, value: {[key: string]: any}, {filename = DEFAULT_RC_FILENAME}: {filename?: Filename} = {}) {
  return await fsUtils.writeJson(ppath.join(dir, filename), value);
}

/**
 * Sets the ecosystem of the workspaces of the project with the given names
 * (the `ecosystem` field of their package.json), as the islands installing
 * another ecosystem than npm require.
 */
export async function setWorkspaceEcosystem(dir: PortablePath, names: Array<string>, ecosystem: string) {
  const visit = async (folder: PortablePath, depth: number) => {
    const manifestPath = ppath.join(folder, Filename.manifest);

    if (await xfs.existsPromise(manifestPath)) {
      const manifest = await xfs.readJsonPromise(manifestPath);
      if (names.includes(manifest.name)) {
        await fsUtils.writeJson(manifestPath, {...manifest, ecosystem});
      }
    }

    if (depth === 0)
      return;

    for (const entry of await xfs.readdirPromise(folder, {withFileTypes: true})) {
      if (entry.isDirectory() && !entry.name.startsWith(`.`) && entry.name !== `node_modules`) {
        await visit(ppath.join(folder, entry.name as Filename), depth - 1);
      }
    }
  };

  await visit(dir, 3);
}

export async function readManifest(dir: PortablePath, {key, filename = Filename.manifest}: {key?: keyof Manifest, filename?: Filename} = {}) {
  const data = await xfs.readJsonPromise(ppath.join(dir, filename));
  return key != null ? data?.[key] : data;
}

export async function writeManifest(dir: PortablePath, value: {[key: string]: any}, {filename = Filename.manifest}: {filename?: Filename} = {}) {
  return await fsUtils.writeJson(ppath.join(dir, filename), value);
}

export async function writePackage(dir: PortablePath, manifest: {[key: string]: any}) {
  await xfs.mkdirPromise(dir, {recursive: true});
  await writeManifest(dir, manifest);
}

export function getPluginPath(dir: PortablePath, name: string) {
  return ppath.join(dir, `.yarn/plugins/${name}.cjs`);
}
