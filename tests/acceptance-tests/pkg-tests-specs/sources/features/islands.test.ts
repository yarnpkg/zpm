import {PortablePath, xfs, npath}         from '@yarnpkg/fslib';
import {fs as fsUtils, misc, tests, yarn} from 'pkg-tests-core';

const {setPackageWhitelist} = tests;

async function readLockfile(path: PortablePath) {
  const raw = await xfs.readFilePromise(`${path}/yarn.lock` as PortablePath, `utf8`);
  return JSON.parse(raw);
}

function getIslandNames(lockfile: any): Array<string> {
  return Object.keys(lockfile.islands ?? {});
}

function getIslandDescriptorKeys(lockfile: any, islandName: string): Array<string> {
  return Object.keys(lockfile.islands?.[islandName] ?? {});
}

async function readLockfileSource(path: PortablePath) {
  return await xfs.readFilePromise(`${path}/yarn.lock` as PortablePath, `utf8`);
}

// Finds the entry a package has in a section of the lockfile, whether
// it's the one of the project (`entries`) or the one of an island
function findLockfileEntry(section: any, ident: string): any {
  const key = Object.keys(section ?? {}).find(key => {
    return key.split(`, `).some(descriptor => descriptor.startsWith(`${ident}@`));
  });

  return typeof key !== `undefined` ? section[key] : undefined;
}

// The locators a section of the lockfile resolves to
function getLockedLocators(section: any): Array<string> {
  return [...new Set(Object.values<any>(section ?? {}).map(entry => entry.resolution.resolution))].sort();
}

describe(`Features`, () => {
  describe(`Islands`, () => {
    test(
      `it should succeed with a single island containing one workspace`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          expect(getIslandNames(lockfile)).toEqual([`main`]);
        },
      ),
    );

    test(
      `it should succeed with multiple islands`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              island1: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
              island2: {
                workspaces: [`workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          expect(getIslandNames(lockfile)).toEqual([`island1`, `island2`]);
        },
      ),
    );

    test(
      `it should still resolve non-island workspaces via greedy resolution`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `2.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          // Only workspace-a is in an island; workspace-b is greedy-resolved
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // The non-island workspace's dependency should be resolved normally
          await expect(source(`require('no-deps')`, {cwd: `${path}/packages/workspace-b` as PortablePath})).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });
        },
      ),
    );

    test(
      `it should error when a workspace belongs to multiple islands`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              island1: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
              island2: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await expect(run(`install`)).rejects.toThrow(/multiple islands/i);
        },
      ),
    );

    test(
      `it should error when an island has no matching workspaces`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              empty: {
                workspaces: [`nonexistent-*`],
                linker: `node-modules`,
              },
            },
          });

          await expect(run(`install`)).rejects.toThrow(/no matching workspaces/i);
        },
      ),
    );

    test(
      `it should support glob patterns for workspace matching`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/foo`]: {
            name: `foo`,
            version: `1.0.0`,
          },
          [`packages/bar`]: {
            name: `bar`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              all: {
                workspaces: [`*`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          expect(getIslandNames(lockfile)).toEqual([`all`]);
        },
      ),
    );

    test(
      `it should produce a stable lockfile across repeated installs`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfileAfterFirst = await xfs.readFilePromise(`${path}/yarn.lock` as PortablePath, `utf8`);

          await run(`install`);

          const lockfileAfterSecond = await xfs.readFilePromise(`${path}/yarn.lock` as PortablePath, `utf8`);

          expect(lockfileAfterSecond).toEqual(lockfileAfterFirst);
        },
      ),
    );

    test(
      `it should record each island separately in the lockfile`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`is-number`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              alpha: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
              beta: {
                workspaces: [`workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          expect(getIslandNames(lockfile)).toEqual([`alpha`, `beta`]);

          // Each island should contain only its own workspace's dependencies
          const alphaKeys = getIslandDescriptorKeys(lockfile, `alpha`);
          expect(alphaKeys.some((k: string) => k.includes(`no-deps`))).toBe(true);
          expect(alphaKeys.some((k: string) => k.includes(`is-number`))).toBe(false);

          const betaKeys = getIslandDescriptorKeys(lockfile, `beta`);
          expect(betaKeys.some((k: string) => k.includes(`is-number`))).toBe(true);
          expect(betaKeys.some((k: string) => k.includes(`no-deps`))).toBe(false);
        },
      ),
    );

    test(
      `it should keep island lockfile stable when adding a non-island workspace`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfileBefore = await readLockfile(path);
          const islandsBefore = lockfileBefore.islands;

          // Add a non-island workspace with a dependency
          const newWsPath = `${path}/packages/workspace-b` as PortablePath;
          await xfs.mkdirPromise(newWsPath, {recursive: true});
          await xfs.writeJsonPromise(`${newWsPath}/package.json` as PortablePath, {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          });

          await run(`install`);

          const lockfileAfter = await readLockfile(path);

          // The island section should be unchanged
          expect(lockfileAfter.islands).toEqual(islandsBefore);

          // The new non-island dependency should be in the main entries
          const entryKeys = Object.keys(lockfileAfter.entries);
          expect(entryKeys.some((k: string) => k.includes(`no-deps`))).toBe(true);
        },
      ),
    );

    test(
      `it should handle an island with multiple workspaces sharing the same island`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `^1.0.0`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `^1.0.0`,
            },
          },
          [`packages/workspace-c`]: {
            name: `workspace-c`,
            version: `1.0.0`,
            dependencies: {
              [`is-number`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              shared: {
                workspaces: [`workspace-a`, `workspace-b`, `workspace-c`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // All three workspaces should have node_modules
          expect(await xfs.existsPromise(`${path}/packages/workspace-a/node_modules` as PortablePath)).toBe(true);
          expect(await xfs.existsPromise(`${path}/packages/workspace-b/node_modules` as PortablePath)).toBe(true);
          expect(await xfs.existsPromise(`${path}/packages/workspace-c/node_modules` as PortablePath)).toBe(true);

          // workspace-a and workspace-b share no-deps and should get the same version
          const versionA = await source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a` as PortablePath});
          const versionB = await source(`require('no-deps')`, {cwd: `${path}/packages/workspace-b` as PortablePath});
          expect(versionA).toMatchObject({name: `no-deps`});
          expect(versionA.version).toEqual(versionB.version);

          // workspace-c resolves its own dependency
          await expect(
            source(`require('is-number')`, {cwd: `${path}/packages/workspace-c` as PortablePath}),
          ).resolves.toMatchObject({
            name: `is-number`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should not interfere between island and non-island resolution`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/island-ws`]: {
            name: `island-ws`,
            version: `1.0.0`,
          },
          [`packages/greedy-ws-a`]: {
            name: `greedy-ws-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/greedy-ws-b`]: {
            name: `greedy-ws-b`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `2.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              isolated: {
                workspaces: [`island-ws`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // Both greedy workspaces should resolve their deps correctly
          await expect(source(`require('no-deps')`, {cwd: `${path}/packages/greedy-ws-a` as PortablePath})).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });

          await expect(source(`require('no-deps')`, {cwd: `${path}/packages/greedy-ws-b` as PortablePath})).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });

          // The island should be recorded in the lockfile separately
          const lockfile = await readLockfile(path);
          expect(getIslandNames(lockfile)).toEqual([`isolated`]);
        },
      ),
    );

    test(
      `it should support partial glob patterns matching multiple workspaces into an island`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/app-one`]: {
            name: `app-one`,
            version: `1.0.0`,
          },
          [`packages/app-two`]: {
            name: `app-two`,
            version: `1.0.0`,
          },
          [`packages/lib-one`]: {
            name: `lib-one`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              apps: {
                workspaces: [`app-*`],
                linker: `node-modules`,
              },
              libs: {
                workspaces: [`lib-*`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          expect(getIslandNames(lockfile)).toEqual([`apps`, `libs`]);
        },
      ),
    );

    test(
      `it should produce the same lockfile regardless of install order when using multiple islands`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
          },
          [`packages/workspace-c`]: {
            name: `workspace-c`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              island1: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
              island2: {
                workspaces: [`workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);
          const lockfile1 = await xfs.readFilePromise(`${path}/yarn.lock` as PortablePath, `utf8`);

          // Remove lockfile and reinstall
          await xfs.unlinkPromise(`${path}/yarn.lock` as PortablePath);
          await run(`install`);
          const lockfile2 = await xfs.readFilePromise(`${path}/yarn.lock` as PortablePath, `utf8`);

          expect(lockfile2).toEqual(lockfile1);

          // Non-island workspace should still resolve
          await expect(source(`require('no-deps')`, {cwd: `${path}/packages/workspace-c` as PortablePath})).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should handle a workspace moving between islands`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          // First install: workspace-a in island1, workspace-b in island2
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              island1: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
              island2: {
                workspaces: [`workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfileBefore = await readLockfile(path);
          expect(getIslandNames(lockfileBefore)).toEqual([`island1`, `island2`]);

          // Move workspace-a to island2 (put both in island2, remove island1)
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              island2: {
                workspaces: [`workspace-a`, `workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfileAfter = await readLockfile(path);
          expect(getIslandNames(lockfileAfter)).toEqual([`island2`]);
        },
      ),
    );

    test(
      `it should remove the islands section from the lockfile when all islands are removed`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfileBefore = await readLockfile(path);
          expect(getIslandNames(lockfileBefore)).toEqual([`main`]);

          // Remove all islands from configuration
          await yarn.writeConfiguration(path, {
            unstableIslands: {},
          });

          await run(`install`);

          const lockfileAfter = await readLockfile(path);
          expect(lockfileAfter.islands).toBeUndefined();
        },
      ),
    );

    test(
      `it should error when a glob pattern matches a workspace already in another island`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/app-one`]: {
            name: `app-one`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          // Both globs match app-one
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              island1: {
                workspaces: [`app-*`],
                linker: `node-modules`,
              },
              island2: {
                workspaces: [`*-one`],
                linker: `node-modules`,
              },
            },
          });

          await expect(run(`install`)).rejects.toThrow(/multiple islands/i);
        },
      ),
    );

    test(
      `it should record island workspace dependencies in the island lockfile section`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          expect(getIslandNames(lockfile)).toEqual([`main`]);

          // The island should have recorded the dependency
          const islandKeys = getIslandDescriptorKeys(lockfile, `main`);
          expect(islandKeys.some((k: string) => k.includes(`no-deps`))).toBe(true);
        },
      ),
    );

    test(
      `it should keep island dependencies separate from greedy dependencies in the lockfile`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/island-ws`]: {
            name: `island-ws`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/greedy-ws`]: {
            name: `greedy-ws`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `2.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`island-ws`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);

          // The island section should resolve no-deps@1.0.0
          const islandEntries = lockfile.islands.main;
          const islandResolutions = Object.values(islandEntries)
            .map((entry: any) => entry.resolution.resolution)
            .filter((r: string) => r.includes(`no-deps`));
          expect(islandResolutions.some((r: string) => r.includes(`1.0.0`))).toBe(true);
          expect(islandResolutions.some((r: string) => r.includes(`2.0.0`))).toBe(false);

          // The greedy entries should resolve no-deps@2.0.0
          const greedyResolutions = Object.values(lockfile.entries)
            .map((entry: any) => entry.resolution.resolution)
            .filter((r: string) => r?.includes(`no-deps`));
          expect(greedyResolutions.some((r: string) => r.includes(`2.0.0`))).toBe(true);
        },
      ),
    );

    test(
      `it should record devDependencies in the island lockfile section`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            devDependencies: {
              [`is-number`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          expect(getIslandNames(lockfile)).toEqual([`main`]);

          const islandKeys = getIslandDescriptorKeys(lockfile, `main`);
          expect(islandKeys.some((k: string) => k.includes(`is-number`))).toBe(true);
        },
      ),
    );

    test(
      `it should handle two island workspaces in the same island with different dependencies`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`is-number`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`, `workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          expect(getIslandNames(lockfile)).toEqual([`main`]);

          // Both dependencies should be in the island
          const islandKeys = getIslandDescriptorKeys(lockfile, `main`);
          expect(islandKeys.some((k: string) => k.includes(`no-deps`))).toBe(true);
          expect(islandKeys.some((k: string) => k.includes(`is-number`))).toBe(true);
        },
      ),
    );

    test(
      `it should keep dependencies in separate islands isolated from each other`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `2.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              island1: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
              island2: {
                workspaces: [`workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // Each island workspace should have its own node_modules
          expect(await xfs.existsPromise(`${path}/packages/workspace-a/node_modules` as PortablePath)).toBe(true);
          expect(await xfs.existsPromise(`${path}/packages/workspace-b/node_modules` as PortablePath)).toBe(true);

          // Each island should resolve its own version of no-deps
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });

          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-b` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });

          // Lockfile should show each island resolving the correct version
          const lockfile = await readLockfile(path);

          const island1Resolutions = Object.values(lockfile.islands.island1)
            .map((entry: any) => entry.resolution.resolution)
            .filter((r: string) => r.includes(`no-deps`));
          expect(island1Resolutions.some((r: string) => r.includes(`1.0.0`))).toBe(true);

          const island2Resolutions = Object.values(lockfile.islands.island2)
            .map((entry: any) => entry.resolution.resolution)
            .filter((r: string) => r.includes(`no-deps`));
          expect(island2Resolutions.some((r: string) => r.includes(`2.0.0`))).toBe(true);
        },
      ),
    );

    test(
      `it should produce a stable lockfile for islands with dependencies across repeated installs`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`is-number`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              island1: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
              island2: {
                workspaces: [`workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);
          const lockfile1 = await xfs.readFilePromise(`${path}/yarn.lock` as PortablePath, `utf8`);

          await run(`install`);
          const lockfile2 = await xfs.readFilePromise(`${path}/yarn.lock` as PortablePath, `utf8`);

          expect(lockfile2).toEqual(lockfile1);
        },
      ),
    );

    test(
      `it should not include island workspace dependencies in the greedy resolution`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/island-ws`]: {
            name: `island-ws`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/greedy-ws`]: {
            name: `greedy-ws`,
            version: `1.0.0`,
            dependencies: {
              [`is-number`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`island-ws`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);

          // no-deps should be in the island section (island-ws depends on it)
          const islandKeys = getIslandDescriptorKeys(lockfile, `main`);
          expect(islandKeys.some((k: string) => k.includes(`no-deps`))).toBe(true);

          // The greedy entries should contain is-number (greedy-ws depends on it)
          // but should NOT contain no-deps as a greedy descriptor key
          const greedyDescriptorKeys = Object.keys(lockfile.entries);
          expect(greedyDescriptorKeys.some((k: string) => k.includes(`is-number`))).toBe(true);

          // no-deps should not appear as a greedy descriptor (only in the island)
          const greedyNoDepDescriptors = greedyDescriptorKeys.filter((k: string) =>
            k.includes(`no-deps`),
          );
          expect(greedyNoDepDescriptors).toHaveLength(0);
        },
      ),
    );

    test(
      `it should handle adding a dependency to an existing island workspace`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfileBefore = await readLockfile(path);
          expect(getIslandNames(lockfileBefore)).toEqual([`main`]);

          // Add a dependency to the island workspace
          await xfs.writeJsonPromise(`${path}/packages/workspace-a/package.json` as PortablePath, {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          });

          await run(`install`);

          const lockfileAfter = await readLockfile(path);
          expect(getIslandNames(lockfileAfter)).toEqual([`main`]);

          // The newly added dependency should now appear in the island
          const islandKeys = getIslandDescriptorKeys(lockfileAfter, `main`);
          expect(islandKeys.some((k: string) => k.includes(`no-deps`))).toBe(true);
        },
      ),
    );

    test(
      `it should handle removing a dependency from an existing island workspace`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfileBefore = await readLockfile(path);
          const islandKeysBefore = getIslandDescriptorKeys(lockfileBefore, `main`);
          expect(islandKeysBefore.some((k: string) => k.includes(`no-deps`))).toBe(true);

          // Remove the dependency
          await xfs.writeJsonPromise(`${path}/packages/workspace-a/package.json` as PortablePath, {
            name: `workspace-a`,
            version: `1.0.0`,
          });

          await run(`install`);

          const lockfileAfter = await readLockfile(path);
          expect(getIslandNames(lockfileAfter)).toEqual([`main`]);

          // no-deps should no longer be in the island
          const islandKeysAfter = getIslandDescriptorKeys(lockfileAfter, `main`);
          expect(islandKeysAfter.some((k: string) => k.includes(`no-deps`))).toBe(false);
        },
      ),
    );

    test(
      `it should handle a workspace being added to an existing island via glob`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/app-one`]: {
            name: `app-one`,
            version: `1.0.0`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              apps: {
                workspaces: [`app-*`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfileBefore = await readLockfile(path);
          expect(getIslandNames(lockfileBefore)).toEqual([`apps`]);

          // Add a new workspace that matches the glob
          const newWsPath = `${path}/packages/app-two` as PortablePath;
          await xfs.mkdirPromise(newWsPath, {recursive: true});
          await xfs.writeJsonPromise(`${newWsPath}/package.json` as PortablePath, {
            name: `app-two`,
            version: `1.0.0`,
          });

          await run(`install`);

          const lockfileAfter = await readLockfile(path);
          expect(getIslandNames(lockfileAfter)).toEqual([`apps`]);
        },
      ),
    );

    // ---------------------------------------------------------------
    // Dependency resolution tests
    //
    // These tests exercise the island resolver's ability to resolve
    // real dependency graphs. They may fail until the resolver's
    // choose_version() and get_dependencies() TODOs are implemented.
    // ---------------------------------------------------------------

    test(
      `it should resolve transitive dependencies within an island`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              // one-fixed-dep@1.0.0 depends on no-deps@1.0.0
              [`one-fixed-dep`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          const islandKeys = getIslandDescriptorKeys(lockfile, `main`);

          // Both the direct dep and the transitive dep should be recorded
          expect(islandKeys.some((k: string) => k.includes(`one-fixed-dep`))).toBe(true);
          expect(islandKeys.some((k: string) => k.includes(`no-deps`))).toBe(true);
        },
      ),
    );

    test(
      `it should resolve a range dependency to the highest matching version within an island`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              // ^1.0.0 should match 1.0.0, 1.0.1, 1.1.0 but not 2.0.0
              [`no-deps`]: `^1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          const islandKeys = getIslandDescriptorKeys(lockfile, `main`);
          expect(islandKeys.some((k: string) => k.includes(`no-deps`))).toBe(true);

          // The resolved version should be in the entries and should be 1.1.0
          // (highest version matching ^1.0.0)
          const islandEntries = lockfile.islands.main;
          const noDepKey = Object.keys(islandEntries).find((k: string) => k.includes(`no-deps`));
          expect(noDepKey).toBeDefined();

          const resolution = islandEntries[noDepKey!].resolution;
          expect(resolution.resolution).toMatch(/no-deps@npm:1\.1\.0/);
        },
      ),
    );

    test(
      `it should resolve overlapping ranges to the same version within an island`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `^1.0.0`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `>=1.0.0 <2.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`, `workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          const islandKeys = getIslandDescriptorKeys(lockfile, `main`);

          // Both ranges overlap (both include 1.x), so no-deps should resolve
          // to a single version satisfying both
          const noDepKeys = islandKeys.filter((k: string) => k.includes(`no-deps`));
          expect(noDepKeys.length).toBeGreaterThan(0);

          // There should be exactly one no-deps resolution (not two separate ones)
          const islandEntries = lockfile.islands.main;
          const noDepResolutions = Object.values(islandEntries)
            .map((entry: any) => entry.resolution.resolution)
            .filter((r: string) => r.includes(`no-deps`));

          const uniqueResolutions = [...new Set(noDepResolutions)];
          expect(uniqueResolutions).toHaveLength(1);
        },
      ),
    );

    test(
      `it should error when an island has conflicting dependency ranges that cannot be satisfied`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              // 1.0.0 and 2.0.0 are incompatible ranges
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `2.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`, `workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          // Two workspaces in the same island require incompatible versions.
          // The resolver should report a conflict.
          await expect(run(`install`)).rejects.toThrow();
        },
      ),
    );

    test(
      `it should resolve a deep transitive dependency chain within an island`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              // one-range-dep@1.0.0 -> no-deps@^1.0.0
              [`one-range-dep`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          const islandKeys = getIslandDescriptorKeys(lockfile, `main`);

          // Both one-range-dep and its transitive dep no-deps should be resolved
          expect(islandKeys.some((k: string) => k.includes(`one-range-dep`))).toBe(true);
          expect(islandKeys.some((k: string) => k.includes(`no-deps`))).toBe(true);
        },
      ),
    );

    test(
      `it should resolve transitive dependencies with overlapping ranges across direct and transitive deps`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              // Direct dep on no-deps@1.0.0
              [`no-deps`]: `1.0.0`,
              // one-range-dep@1.0.0 depends on no-deps@^1.0.0
              // ^1.0.0 includes 1.0.0, so these should be compatible
              [`one-range-dep`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);
          const islandEntries = lockfile.islands.main;

          // no-deps should resolve to exactly 1.0.0 (pinned by the direct dep),
          // which also satisfies one-range-dep's ^1.0.0 requirement
          const noDepResolutions = Object.values(islandEntries)
            .map((entry: any) => entry.resolution.resolution)
            .filter((r: string) => r.includes(`no-deps`));

          const uniqueResolutions = [...new Set(noDepResolutions)];
          expect(uniqueResolutions).toHaveLength(1);
          expect(uniqueResolutions[0]).toMatch(/no-deps@npm:1\.0\.0/);
        },
      ),
    );

    test(
      `it should error when direct and transitive dependency ranges conflict within an island`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              // Direct dep on no-deps@2.0.0
              [`no-deps`]: `2.0.0`,
              // one-fixed-dep@1.0.0 depends on no-deps@1.0.0
              // 2.0.0 and 1.0.0 are incompatible
              [`one-fixed-dep`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          // The direct dep requires 2.0.0 but the transitive dep requires 1.0.0
          await expect(run(`install`)).rejects.toThrow();
        },
      ),
    );

    test(
      `it should error when an island has both semver and non-semver references for the same package`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              // Semver reference
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              // Non-semver reference to the same package
              [`no-deps`]: `link:../local-no-deps`,
            },
          },
        },
        async ({path, run}) => {
          // Create a local package for the link reference
          const localPkgPath = `${path}/packages/local-no-deps` as PortablePath;
          await xfs.mkdirPromise(localPkgPath, {recursive: true});
          await xfs.writeJsonPromise(`${localPkgPath}/package.json` as PortablePath, {
            name: `no-deps`,
            version: `1.0.0`,
          });

          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`, `workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          // One workspace wants no-deps from the registry (semver) and
          // the other wants it via link: (non-semver). The island resolver
          // uses single-version resolution, so it cannot satisfy both.
          await expect(run(`install`)).rejects.toThrow(/No solution found/i);
        },
      ),
    );

    // ---------------------------------------------------------------
    // Linking tests
    //
    // These tests verify that islands with linker: node-modules
    // produce correct node_modules trees per workspace.
    // ---------------------------------------------------------------

    test(
      `it should create node_modules for island workspaces with linker=node-modules`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // workspace-a should have a node_modules directory
          const nmPath = `${path}/packages/workspace-a/node_modules` as PortablePath;
          expect(await xfs.existsPromise(nmPath)).toBe(true);
          expect(await xfs.existsPromise(`${nmPath}/.package-map.json` as PortablePath)).toBe(true);

          // no-deps should be resolvable via node_modules
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should inject island package maps into script environments`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
        },
        {
          nodeLinker: `pnp`,
          nodeExperimentalPackageMap: true,
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const islandPackageMapPath = `${path}/packages/workspace-a/node_modules/.package-map.json` as PortablePath;
          const {stdout: islandNodeOptions} = await run(`exec`, `bash`, `-c`, `printf %s "$NODE_OPTIONS"`, {
            cwd: `${path}/packages/workspace-a` as PortablePath,
          });

          expect(islandNodeOptions).toContain(`--experimental-package-map=`);
          expect(islandNodeOptions).toContain(npath.fromPortablePath(islandPackageMapPath));

          const {stdout: rootNodeOptions} = await run(`exec`, `bash`, `-c`, `printf %s "$NODE_OPTIONS"`, {
            cwd: path,
          });

          expect(rootNodeOptions).not.toContain(`--experimental-package-map=`);
        },
      ),
    );

    test(
      `it should allow mixed PnP and node-modules island resolution`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/island-ws`]: {
            name: `island-ws`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/pnp-ws`]: {
            name: `pnp-ws`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `2.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`island-ws`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // island workspace resolves via node_modules
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/island-ws` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });

          // PnP workspace resolves via PnP
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/pnp-ws` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });
        },
      ),
    );

    test(
      `it should create separate node_modules for multiple workspaces in the same island`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`is-number`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`, `workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // Both workspaces should have node_modules
          expect(await xfs.existsPromise(`${path}/packages/workspace-a/node_modules` as PortablePath)).toBe(true);
          expect(await xfs.existsPromise(`${path}/packages/workspace-b/node_modules` as PortablePath)).toBe(true);

          // Each workspace resolves its own dependencies
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });

          await expect(
            source(`require('is-number')`, {cwd: `${path}/packages/workspace-b` as PortablePath}),
          ).resolves.toMatchObject({
            name: `is-number`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should hoist transitive dependencies into island workspace node_modules`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              // one-fixed-dep@1.0.0 depends on no-deps@1.0.0
              [`one-fixed-dep`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // Both direct and transitive deps should be resolvable
          await expect(
            source(`require('one-fixed-dep')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({
            name: `one-fixed-dep`,
            version: `1.0.0`,
          });

          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should create .bin symlinks for island workspace dependencies`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`has-bin-entries`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // .bin folder should exist in the workspace's node_modules
          const binDir = npath.toPortablePath(`${path}/packages/workspace-a/node_modules/.bin`);
          await expect(xfs.lstatPromise(binDir)).resolves.toBeDefined();

          // Bin symlinks should be created for the dependency
          const binSymlink = await fsUtils.readBinTarget(
            npath.toPortablePath(`${path}/packages/workspace-a/node_modules/.bin/has-bin-entries`),
          );
          expect(binSymlink).toContain(`has-bin-entries`);

          // Additional bin entries from the same package should also exist
          await expect(
            xfs.lstatPromise(npath.toPortablePath(`${path}/packages/workspace-a/node_modules/.bin/has-bin-entries-with-exit-code`)),
          ).resolves.toBeDefined();
        },
      ),
    );

    test(
      `it should handle an island workspace depending on another workspace in the same island`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`workspace-b`]: `workspace:*`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            main: `./index.js`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          // Create an index.js so require('workspace-b') has something to load
          await xfs.writeFilePromise(
            `${path}/packages/workspace-b/index.js` as PortablePath,
            `module.exports = require('./package.json');\n`,
          );

          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`, `workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // workspace-a should have workspace-b in its node_modules
          // (as a symlink pointing to the workspace directory)
          const wsSymlinkPath = `${path}/packages/workspace-a/node_modules/workspace-b` as PortablePath;
          expect(await xfs.existsPromise(wsSymlinkPath)).toBe(true);

          // workspace-b should resolve its own dependency
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-b` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });

          // workspace-a should be able to require workspace-b via node_modules
          await expect(
            source(`require('workspace-b')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({
            name: `workspace-b`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should work when project uses node-modules linker and island also uses node-modules`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/island-ws`]: {
            name: `island-ws`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/regular-ws`]: {
            name: `regular-ws`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `2.0.0`,
            },
          },
        },
        {
          nodeLinker: `node-modules`,
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`island-ws`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // Island workspace resolves its own version
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/island-ws` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });

          // Regular workspace also resolves (via project-level nm)
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/regular-ws` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });
        },
      ),
    );

    test(
      `it shouldn't reinstall nor rebuild the packages of a node-modules island when the project uses the node-modules linker`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/island-ws`]: {
            name: `island-ws`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps-scripted`]: `1.0.0`,
            },
          },
          [`packages/regular-ws`]: {
            name: `regular-ws`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `2.0.0`,
            },
          },
        },
        {
          nodeLinker: `node-modules`,
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`island-ws`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const islandPath = `${path}/packages/island-ws` as PortablePath;
          const packagePath = `${islandPath}/node_modules/no-deps-scripted` as PortablePath;

          // The island installs its packages, not the project
          expect(await xfs.existsPromise(`${path}/node_modules/no-deps-scripted` as PortablePath)).toBe(false);

          // The postinstall script writes a random number in this file,
          // so it changes if the package is built again
          const rndPath = `${packagePath}/rnd.js` as PortablePath;
          const rnd = await xfs.readFilePromise(rndPath, `utf8`);

          // Extracting the package again would remove this file
          const markerPath = `${packagePath}/marker` as PortablePath;
          await xfs.writeFilePromise(markerPath, ``);

          // Makes the next install go through the link step again
          await xfs.removePromise(`${path}/.yarn/ignore/install` as PortablePath);

          const {stdout} = await run(`install`);

          expect(stdout).not.toMatch(/no-deps-scripted@npm:1\.0\.0 must be built/);

          expect(await xfs.existsPromise(markerPath)).toBe(true);
          await expect(xfs.readFilePromise(rndPath, `utf8`)).resolves.toEqual(rnd);

          await expect(
            source(`require('no-deps-scripted/log')`, {cwd: islandPath}),
          ).resolves.toEqual([`preinstall`, `install`, `postinstall`]);

          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/regular-ws` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });
        },
      ),
    );

    test(
      `it should install the workspaces nested in a workspace of a node-modules island when the project uses the node-modules linker`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`, `packages/island-ws/nested-ws`],
        },
        {
          [`packages/island-ws`]: {
            name: `island-ws`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/island-ws/nested-ws`]: {
            name: `nested-ws`,
            version: `1.0.0`,
            dependencies: {
              // one-fixed-dep@1.0.0 depends on no-deps@1.0.0
              [`one-fixed-dep`]: `1.0.0`,
            },
          },
        },
        {
          nodeLinker: `node-modules`,
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`island-ws`],
                linker: `node-modules`,
              },
            },
          });

          const islandPath = `${path}/packages/island-ws` as PortablePath;
          const nestedPath = `${islandPath}/nested-ws` as PortablePath;

          const check = async () => {
            await expect(
              source(`require('no-deps')`, {cwd: islandPath}),
            ).resolves.toMatchObject({
              name: `no-deps`,
              version: `1.0.0`,
            });

            await expect(
              source(`require('one-fixed-dep')`, {cwd: nestedPath}),
            ).resolves.toMatchObject({
              name: `one-fixed-dep`,
              version: `1.0.0`,
              dependencies: {
                [`no-deps`]: {
                  name: `no-deps`,
                  version: `1.0.0`,
                },
              },
            });

            // The `node_modules` folder of the island workspace belongs to
            // its island; the nested workspace can't install anything there
            const islandEntries = await xfs.readdirPromise(`${islandPath}/node_modules` as PortablePath);
            expect(islandEntries.sort()).toEqual([`.package-map.json`, `no-deps`]);

            expect(await xfs.existsPromise(`${nestedPath}/node_modules/one-fixed-dep` as PortablePath)).toBe(true);
          };

          await run(`install`);
          await check();

          // Makes the next install go through the link step again
          await xfs.removePromise(`${path}/.yarn/ignore/install` as PortablePath);

          await run(`install`);
          await check();
        },
      ),
    );

    tests.testIf(
      `venvLinker`,
      `it should consider the project up-to-date when it uses the node-modules linker and has a venv island`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/island-ws`]: {
            name: `island-ws`,
            version: `1.0.0`,
          },
          [`packages/regular-ws`]: {
            name: `regular-ws`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
        },
        {
          nodeLinker: `node-modules`,
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`island-ws`],
                linker: `venv`,
              },
            },
          });

          await run(`install`);

          // The project linker leaves the workspaces of the islands to
          // them, and the venv linker doesn't create any `node_modules`
          // folder in its workspaces
          expect(await xfs.existsPromise(`${path}/packages/island-ws/node_modules` as PortablePath)).toBe(false);

          const {stdout} = await run(`install`);
          expect(stdout).toMatch(/All dependencies are up-to-date/);
        },
      ),
    );

    test(
      `it should hoist shared transitive deps from multiple direct deps in island node_modules`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              // one-fixed-dep@1.0.0 depends on no-deps@1.0.0
              [`one-fixed-dep`]: `1.0.0`,
              // one-range-dep@1.0.0 depends on no-deps@^1.0.0
              // Both transitively depend on no-deps — it should be hoisted
              [`one-range-dep`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // Both direct deps should resolve
          await expect(
            source(`require('one-fixed-dep')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({
            name: `one-fixed-dep`,
            version: `1.0.0`,
          });

          await expect(
            source(`require('one-range-dep')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({
            name: `one-range-dep`,
            version: `1.0.0`,
          });

          // no-deps should be hoisted to the top-level node_modules (not nested)
          const hoistedPath = `${path}/packages/workspace-a/node_modules/no-deps` as PortablePath;
          expect(await xfs.existsPromise(hoistedPath)).toBe(true);

          // Verify it's not nested under one-fixed-dep/node_modules
          const nestedPath = `${path}/packages/workspace-a/node_modules/one-fixed-dep/node_modules/no-deps` as PortablePath;
          expect(await xfs.existsPromise(nestedPath)).toBe(false);
        },
      ),
    );

    test(
      `it should install devDependencies in island workspace node_modules`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
            devDependencies: {
              [`is-number`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // Regular dependency should be available
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });

          // devDependency should also be available in node_modules
          await expect(
            source(`require('is-number')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({
            name: `is-number`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should keep what an island resolves apart from what the other workspaces resolve`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
          dependencies: {
            [`one-fixed-dep`]: `1.0.0`,
          },
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`one-fixed-dep`]: `1.0.0`,
            },
            resolutions: {
              [`one-fixed-dep/no-deps`]: `-`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfileSource = await readLockfileSource(path);
          const lockfile = JSON.parse(lockfileSource);

          // The package has its dependency everywhere but in the island
          expect(findLockfileEntry(lockfile.entries, `one-fixed-dep`).resolution).toEqual({
            resolution: `one-fixed-dep@npm:1.0.0`,
            version: `1.0.0`,
            dependencies: {[`no-deps`]: `1.0.0`},
          });

          expect(findLockfileEntry(lockfile.islands.main, `one-fixed-dep`).resolution).toEqual({
            resolution: `one-fixed-dep@npm:1.0.0`,
            version: `1.0.0`,
          });

          // Reading the lockfile back must not let one replace the other
          await run(`install`, `--immutable`);
          await expect(readLockfileSource(path)).resolves.toEqual(lockfileSource);

          await run(`install`);
          await expect(readLockfileSource(path)).resolves.toEqual(lockfileSource);

          // And what's installed is what the lockfile says
          await expect(source(`require('one-fixed-dep')`)).resolves.toMatchObject({
            dependencies: {[`no-deps`]: {version: `1.0.0`}},
          });

          await expect(source(`require('one-fixed-dep')`, {cwd: `${path}/packages/workspace-a` as PortablePath})).rejects.toMatchObject({
            externalException: {
              code: `MODULE_NOT_FOUND`,
              message: expect.stringContaining(`Cannot find module 'no-deps'`),
            },
          });
        },
      ),
    );

    test(
      `it should install what the project locked rather than what an island later resolved`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
          dependencies: {
            [`one-range-dep`]: `1.0.0`,
          },
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await setPackageWhitelist(new Map([[`no-deps`, new Set([`1.0.0`])]]), async () => {
            await run(`install`);
          });

          // The island starts depending on the package once a newer release
          // of its dependency is out; the project keeps the one it locked
          await xfs.writeJsonPromise(`${path}/packages/workspace-a/package.json` as PortablePath, {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`one-range-dep`]: `1.0.0`,
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);

          expect(findLockfileEntry(lockfile.entries, `no-deps`).resolution.version).toEqual(`1.0.0`);
          expect(findLockfileEntry(lockfile.islands.main, `no-deps`).resolution.version).toEqual(`1.1.0`);

          await expect(source(`require('one-range-dep')`)).resolves.toMatchObject({
            dependencies: {[`no-deps`]: {version: `1.0.0`}},
          });

          await expect(source(`require('one-range-dep')`, {cwd: `${path}/packages/workspace-a` as PortablePath})).resolves.toMatchObject({
            dependencies: {[`no-deps`]: {version: `1.1.0`}},
          });
        },
      ),
    );

    for (const nodeLinker of [`pnp`, `pnpm`, `node-modules`]) {
      test(
        `it shouldn't apply the resolutions of an island to the other workspaces (${nodeLinker})`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
            dependencies: {
              [`one-fixed-dep`]: `1.0.0`,
            },
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              dependencies: {
                [`one-fixed-dep`]: `1.0.0`,
              },
              resolutions: {
                [`one-fixed-dep/no-deps`]: `2.0.0`,
              },
            },
          },
          {
            nodeLinker,
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              nodeLinker,
              unstableIslands: {
                main: {
                  workspaces: [`workspace-a`],
                  linker: `node-modules`,
                },
              },
            });

            await run(`install`);

            await expect(source(`require('one-fixed-dep')`)).resolves.toMatchObject({
              dependencies: {[`no-deps`]: {version: `1.0.0`}},
            });

            await expect(source(`require('one-fixed-dep')`, {cwd: `${path}/packages/workspace-a` as PortablePath})).resolves.toMatchObject({
              dependencies: {[`no-deps`]: {version: `2.0.0`}},
            });
          },
        ),
      );
    }

    for (const [remover, other] of [[`a`, `b`], [`b`, `a`]]) {
      test(
        `it should keep what two islands resolve apart from each other (the dependency is removed in island ${remover})`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
          },
          {
            [`packages/workspace-${remover}`]: {
              name: `workspace-${remover}`,
              version: `1.0.0`,
              dependencies: {
                [`one-fixed-dep`]: `1.0.0`,
              },
              resolutions: {
                [`one-fixed-dep/no-deps`]: `-`,
              },
            },
            [`packages/workspace-${other}`]: {
              name: `workspace-${other}`,
              version: `1.0.0`,
              dependencies: {
                [`one-fixed-dep`]: `1.0.0`,
              },
            },
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              unstableIslands: {
                a: {workspaces: [`workspace-a`], linker: `node-modules`},
                b: {workspaces: [`workspace-b`], linker: `node-modules`},
              },
            });

            await run(`install`);

            await expect(source(`require('one-fixed-dep')`, {cwd: `${path}/packages/workspace-${other}` as PortablePath})).resolves.toMatchObject({
              dependencies: {[`no-deps`]: {version: `1.0.0`}},
            });

            await expect(source(`require('one-fixed-dep')`, {cwd: `${path}/packages/workspace-${remover}` as PortablePath})).rejects.toMatchObject({
              externalException: {
                code: `MODULE_NOT_FOUND`,
                message: expect.stringContaining(`Cannot find module 'no-deps'`),
              },
            });
          },
        ),
      );
    }

    test(
      `it should describe a package as it is in the island of whoever asks`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
          dependencies: {
            [`one-fixed-dep`]: `1.0.0`,
          },
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`one-fixed-dep`]: `1.0.0`,
            },
            resolutions: {
              [`one-fixed-dep/no-deps`]: `2.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const islandCwd = `${path}/packages/workspace-a` as PortablePath;

          const getDependencies = async (cwd: PortablePath) => {
            const {stdout} = await run(`info`, `one-fixed-dep`, `--json`, {cwd});
            return misc.parseJsonStream(stdout).map((entry: any) => entry.children.Dependencies);
          };

          await expect(getDependencies(path)).resolves.toEqual([[
            {descriptor: `no-deps@npm:1.0.0`, locator: `no-deps@npm:1.0.0`},
          ]]);

          await expect(getDependencies(islandCwd)).resolves.toEqual([[
            {descriptor: `no-deps@npm:2.0.0`, locator: `no-deps@npm:2.0.0`},
          ]]);

          // The package depends on both versions, each in its own tree
          const {stdout: whyStdout} = await run(`why`, `no-deps`, `--json`);

          expect(misc.parseJsonStream(whyStdout)).toEqual([{
            value: `one-fixed-dep@npm:1.0.0`,
            children: {
              [`no-deps@npm:1.0.0`]: {descriptor: `no-deps@npm:1.0.0`, locator: `no-deps@npm:1.0.0`},
              [`no-deps@npm:2.0.0`]: {descriptor: `no-deps@npm:2.0.0`, locator: `no-deps@npm:2.0.0`},
            },
          }]);

          const {stdout: recursiveWhyStdout} = await run(`why`, `-R`, `no-deps`, `--json`);

          const getPath = (entry: any): Array<string> => {
            const [firstChild] = Object.values<any>(entry.children ?? {});
            const value = entry.value?.locator ?? entry.value;

            return typeof firstChild !== `undefined`
              ? [value, ...getPath(firstChild)]
              : [value];
          };

          expect(misc.parseJsonStream(recursiveWhyStdout).map(getPath)).toEqual([
            [`root-workspace@workspace:.`, `one-fixed-dep@npm:1.0.0`, `no-deps@npm:1.0.0`],
            [`workspace-a@workspace:packages/workspace-a`, `one-fixed-dep@npm:1.0.0`, `no-deps@npm:2.0.0`],
          ]);
        },
      ),
    );

    // The Node.js linkers install the dependencies of a workspace next to
    // it, from the tree of its island: that's what the workspace runs with,
    // whoever depends on it and whatever they call it
    for (const dependencyName of [`workspace-a`, `aliased`]) {
      test(
        `it should describe a workspace of an island as it is in the island when the project depends on it (as ${dependencyName})`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
            dependencies: {
              [dependencyName]: `workspace:workspace-a`,
            },
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              dependencies: {
                [`one-fixed-dep`]: `1.0.0`,
              },
              resolutions: {
                [`one-fixed-dep/no-deps`]: `2.0.0`,
              },
            },
          },
          async ({path, run}) => {
            await yarn.writeConfiguration(path, {
              unstableIslands: {
                main: {
                  workspaces: [`workspace-a`],
                  linker: `node-modules`,
                },
              },
            });

            await xfs.writeFilePromise(`${path}/yarn.config.cjs` as PortablePath, [
              `exports.constraints = ({Yarn}) => {`,
              `  for (const dependency of Yarn.dependencies())`,
              `    console.log(\`dependency: \${dependency.workspace.ident} > \${dependency.ident} = \${dependency.resolution?.ident}\`);`,
              `  for (const pkg of Yarn.packages())`,
              `    console.log(\`package: \${pkg.ident}@\${pkg.version}\`);`,
              `};`,
            ].join(`\n`));

            await run(`install`);

            // Every command is run from the root workspace, which reaches
            // the packages of the island through its dependency
            const {stdout: infoStdout} = await run(`info`, `-R`, `--json`);
            const info = misc.parseJsonStream(infoStdout);

            expect(info.map((entry: any) => entry.value)).toEqual([
              `no-deps@npm:2.0.0`,
              `one-fixed-dep@npm:1.0.0`,
              `root-workspace@workspace:root-workspace`,
              `workspace-a@workspace:workspace-a`,
            ]);

            expect(info[1].children.Dependencies).toEqual([
              {descriptor: `no-deps@npm:2.0.0`, locator: `no-deps@npm:2.0.0`},
            ]);

            const {stdout: whyStdout} = await run(`why`, `no-deps`, `--json`);

            expect(misc.parseJsonStream(whyStdout)).toEqual([{
              value: `one-fixed-dep@npm:1.0.0`,
              children: {
                [`no-deps@npm:2.0.0`]: {descriptor: `no-deps@npm:2.0.0`, locator: `no-deps@npm:2.0.0`},
              },
            }]);

            const {stdout: recursiveWhyStdout} = await run(`why`, `-R`, `no-deps`, `--json`);

            const getPath = (entry: any): Array<string> => {
              const [firstChild] = Object.values<any>(entry.children ?? {});
              const value = entry.value?.locator ?? entry.value;

              return typeof firstChild !== `undefined`
                ? [value, ...getPath(firstChild)]
                : [value];
            };

            expect(misc.parseJsonStream(recursiveWhyStdout).map(getPath)).toEqual([
              [`root-workspace@workspace:.`, `workspace-a@workspace:packages/workspace-a`],
              [`workspace-a@workspace:packages/workspace-a`, `one-fixed-dep@npm:1.0.0`, `no-deps@npm:2.0.0`],
            ]);

            const {stdout: constraintsStdout} = await run(`constraints`);
            const constraintsLines = constraintsStdout.trim().split(`\n`).sort();

            expect(constraintsLines).toEqual([
              `dependency: root-workspace > ${dependencyName} = workspace-a`,
              `dependency: workspace-a > one-fixed-dep = one-fixed-dep`,
              `package: no-deps@2.0.0`,
              `package: one-fixed-dep@1.0.0`,
              `package: root-workspace@0.0.0`,
              `package: workspace-a@0.0.0`,
            ]);

            const {stdout: sbomStdout} = await run(`info`, `--sbom`);
            const sbom = JSON.parse(sbomStdout);

            expect(sbom.components.map((component: any) => `${component.name}@${component.version}`)).toEqual([
              `no-deps@2.0.0`,
              `one-fixed-dep@1.0.0`,
              `workspace-a@1.0.0`,
            ]);

            const unplugged = [{locator: `no-deps@npm:2.0.0`, version: `2.0.0`}];

            const {stdout: unplugStdout} = await run(`unplug`, `-R`, `no-deps`, `--json`);
            expect(misc.parseJsonStream(unplugStdout)).toEqual(unplugged);

            const {stdout: unplugAllStdout} = await run(`unplug`, `-A`, `-R`, `no-deps`, `--json`);
            expect(misc.parseJsonStream(unplugAllStdout)).toEqual(unplugged);
          },
        ),
      );
    }

    for (const nodeLinker of [`pnp`, `node-modules`]) {
      test(
        `it should leave the dependencies of a workspace of an island to the island (${nodeLinker})`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
            dependencies: {
              [`workspace-a`]: `workspace:*`,
            },
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              dependencies: {
                [`one-fixed-dep`]: `1.0.0`,
              },
              resolutions: {
                [`one-fixed-dep/no-deps`]: `2.0.0`,
              },
            },
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              nodeLinker,
              unstableIslands: {
                main: {
                  workspaces: [`workspace-a`],
                  linker: `node-modules`,
                },
              },
            });

            await run(`install`);

            // The island installs the dependencies of its workspace next to
            // it; the project would resolve them without the `resolutions`
            // of the island, for nothing
            const lockfile = await readLockfile(path);

            expect(getLockedLocators(lockfile.entries)).toEqual([]);
            expect(getLockedLocators(lockfile.islands.main)).toEqual([
              `no-deps@npm:2.0.0`,
              `one-fixed-dep@npm:1.0.0`,
            ]);

            if (nodeLinker === `pnp`)
              await expect(xfs.readFilePromise(`${path}/.pnp.cjs` as PortablePath, `utf8`)).resolves.not.toContain(`one-fixed-dep`);
            else
              await expect(xfs.readdirPromise(`${path}/node_modules` as PortablePath)).resolves.not.toContain(`one-fixed-dep`);

            await expect(source(`require(require.resolve('no-deps/package.json', {paths: [require.resolve('one-fixed-dep', {paths: [require.resolve('workspace-a/package.json')]})]})).version`)).resolves.toEqual(`2.0.0`);
          },
        ),
      );
    }

    test(
      `it should leave the dependencies of a workspace outside of the islands to the project`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`workspace-b`]: `workspace:*`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`one-range-dep`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const lockfile = await readLockfile(path);

          expect(getLockedLocators(lockfile.entries)).toEqual([
            `no-deps@npm:1.1.0`,
            `one-range-dep@npm:1.0.0`,
          ]);

          expect(getLockedLocators(lockfile.islands.main)).toEqual([]);

          await expect(source(`require.resolve('one-range-dep/package.json', {paths: [require.resolve('workspace-b/package.json')]})`, {cwd: `${path}/packages/workspace-a` as PortablePath})).resolves.toContain(`one-range-dep`);

          // The island doesn't depend on what the workspace depends on, so
          // changing it doesn't solve the island again
          const islandHash = lockfile.__islandHashes.main;

          await xfs.writeJsonPromise(`${path}/packages/workspace-b/package.json` as PortablePath, {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `2.0.0`,
            },
          });

          await run(`install`);

          const updatedLockfile = await readLockfile(path);

          expect(getLockedLocators(updatedLockfile.entries)).toEqual([`no-deps@npm:2.0.0`]);
          expect(updatedLockfile.__islandHashes.main).toEqual(islandHash);
        },
      ),
    );

    test(
      `it should solve an island whatever the workspaces outside of it that it depends on depend on`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `2.0.0`,
              [`workspace-b`]: `workspace:*`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `^1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          // The island has a single version of each package, but it doesn't
          // install the dependencies of the workspace: they don't conflict
          await run(`install`);

          const cwd = `${path}/packages/workspace-a` as PortablePath;

          await expect(source(`require('no-deps/package.json').version`, {cwd})).resolves.toEqual(`2.0.0`);
          await expect(source(`require(require.resolve('no-deps/package.json', {paths: [require.resolve('workspace-b/package.json')]})).version`, {cwd})).resolves.toEqual(`1.1.0`);
        },
      ),
    );

    for (const [location, dependencyVersion, islandVersion] of [[`in`, `1.1.0`, `1.0.0`], [`outside of`, `1.0.0`, `1.1.0`]]) {
      test(
        `it should audit what a workspace of an island is installed with (the vulnerable version is only ${location} the island)`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
            dependencies: {
              [`workspace-a`]: `workspace:*`,
            },
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              dependencies: {
                [`vulnerable-dep`]: dependencyVersion,
              },
              resolutions: {
                [`vulnerable-dep/vulnerable`]: islandVersion,
              },
            },
          },
          async ({path, run}) => {
            await yarn.writeConfiguration(path, {
              unstableIslands: {
                main: {
                  workspaces: [`workspace-a`],
                  linker: `node-modules`,
                },
              },
            });

            await run(`install`);

            // The project leaves the dependencies of the workspace to the
            // island, so the only version of the package is the island's
            const lockfile = await readLockfile(path);

            expect(getLockedLocators(lockfile.entries)).toEqual([]);
            expect(getLockedLocators(lockfile.islands.main).filter(locator => locator.startsWith(`vulnerable@`))).toEqual([`vulnerable@npm:${islandVersion}`]);

            // Both run from the root workspace, which only reaches the
            // package through the workspace of the island
            for (const flags of [[`--recursive`], [`--all`, `--recursive`]]) {
              const audit = run(`npm`, `audit`, ...flags, `--json`);

              if (islandVersion === `1.0.0`) {
                await expect(audit).rejects.toThrow(/"Tree Versions":\["1\.0\.0"\]/);
              } else {
                await expect(audit).resolves.toMatchObject({stdout: ``});
              }
            }
          },
        ),
      );
    }

    test(
      `it should report the peer dependencies an island doesn't satisfy for a workspace the project depends on`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
          dependencies: {
            [`workspace-a`]: `workspace:*`,
          },
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`peer-deps-fixed`]: `1.0.0`,
              [`no-deps`]: `1.0.0`,
            },
            resolutions: {
              [`no-deps`]: `2.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          // The project leaves the dependencies of the workspace to the
          // island, whose resolution doesn't satisfy the peer dependency
          const {stdout: installStdout} = await run(`install`);
          expect(installStdout).toContain(`no-deps is listed by your project with version 2.0.0`);

          const {stdout} = await run(`explain`, `peer-requirements`);
          expect(stdout).toMatch(/^p[a-f0-9]{6} → ✘ workspace-a@workspace:workspace-a provides no-deps \(2\.0\.0\) to peer-deps-fixed@npm:1\.0\.0\n$/);
        },
      ),
    );

    test(
      `it should describe the instance a package has in the island of whoever asks`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
          dependencies: {
            [`forward-peer-deps`]: `1.0.0`,
            [`no-deps`]: `1.0.0`,
          },
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`forward-peer-deps`]: `1.0.0`,
              [`no-deps`]: `2.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // The package has an instance in each tree, which depends on an
          // instance of `peer-deps` that gets the `no-deps` of that tree
          const getProvidedPeer = async (cwd: PortablePath) => {
            const {stdout: parentStdout} = await run(`info`, `forward-peer-deps`, `--virtuals`, `--json`, {cwd});
            const [parent] = misc.parseJsonStream(parentStdout);

            const [{locator: dependencyLocator}] = parent.children.Dependencies;

            const {stdout: dependencyStdout} = await run(`info`, `-A`, `-R`, `peer-deps`, `--virtuals`, `--json`, {cwd});
            const dependency = misc.parseJsonStream(dependencyStdout).find((entry: any) => entry.value === dependencyLocator);

            return dependency.children[`Peer dependencies`].find((peer: any) => peer.ident === `no-deps`).locator;
          };

          await expect(getProvidedPeer(path)).resolves.toEqual(`no-deps@npm:1.0.0`);
          await expect(getProvidedPeer(`${path}/packages/workspace-a` as PortablePath)).resolves.toEqual(`no-deps@npm:2.0.0`);
        },
      ),
    );

    test(
      `it should tell in which island a package depends on another one`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
          dependencies: {
            [`no-deps`]: `1.1.0`,
            [`one-fixed-dep`]: `1.0.0`,
          },
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `2.0.0`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`one-fixed-dep`]: `1.0.0`,
            },
            resolutions: {
              [`one-fixed-dep/no-deps`]: `2.0.0`,
            },
          },
          [`packages/workspace-c`]: {
            name: `workspace-c`,
            version: `1.0.0`,
            dependencies: {
              [`one-fixed-dep`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              a: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
              b: {
                workspaces: [`workspace-b`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const getDependents = async (ident: string) => {
            const {stdout} = await run(`info`, `-A`, `-R`, ident, `--dependents`, `--json`);
            return Object.fromEntries(misc.parseJsonStream(stdout).map((entry: any) => [entry.value, entry.children.Dependents]));
          };

          // The same package depends on another version of `no-deps` in the
          // island that has a resolution for it
          await expect(getDependents(`no-deps`)).resolves.toEqual({
            [`no-deps@npm:1.0.0`]: [
              {locator: `one-fixed-dep@npm:1.0.0`},
            ],
            [`no-deps@npm:1.1.0`]: [
              {locator: `root-workspace@workspace:root-workspace`},
            ],
            [`no-deps@npm:2.0.0`]: [
              {locator: `one-fixed-dep@npm:1.0.0`, island: `b`},
              {locator: `workspace-a@workspace:workspace-a`, island: `a`},
            ],
          });

          await expect(getDependents(`one-fixed-dep`)).resolves.toEqual({
            [`one-fixed-dep@npm:1.0.0`]: [
              {locator: `root-workspace@workspace:root-workspace`},
              {locator: `workspace-b@workspace:workspace-b`, island: `b`},
              {locator: `workspace-c@workspace:workspace-c`},
            ],
          });

          // Nothing is said for the tree of the workspaces outside of the
          // islands
          const {stdout} = await run(`info`, `-A`, `-R`, `no-deps`, `--dependents`);

          expect(stdout).toContain(`one-fixed-dep@npm:1.0.0 (island b)\n`);
          expect(stdout).toContain(`workspace-a@workspace:workspace-a (island a)\n`);
          expect(stdout).toContain(`root-workspace@workspace:root-workspace\n`);
          expect(stdout.match(/\(island/g)).toHaveLength(2);
        },
      ),
    );

    test(
      `it should build a package once for the project and once for the island that also installs it`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
          dependencies: {
            [`no-deps-scripted`]: `1.0.0`,
          },
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps-scripted`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          const islandCwd = `${path}/packages/workspace-a` as PortablePath;

          // Each copy records the scripts it ran, along with a random
          // number that changes if it gets built again
          const getBuilds = async (): Promise<Array<any>> => [
            await source(`[require('no-deps-scripted/log'), require('no-deps-scripted/rnd')]`),
            await source(`[require('no-deps-scripted/log'), require('no-deps-scripted/rnd')]`, {cwd: islandCwd}),
          ];

          await run(`install`);

          const builds = await getBuilds();

          expect(builds.map(([log]) => log)).toEqual([
            [`preinstall`, `install`, `postinstall`],
            [`preinstall`, `install`, `postinstall`],
          ]);

          // A change that doesn't concern the package doesn't build it again
          await xfs.writeJsonPromise(`${path}/packages/workspace-a/package.json` as PortablePath, {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps-scripted`]: `1.0.0`,
              [`no-deps`]: `1.0.0`,
            },
          });

          await run(`install`);

          await expect(getBuilds()).resolves.toEqual(builds);
        },
      ),
    );

    for (const islandCount of [1, 2]) {
      const islandsLabel = islandCount === 1
        ? `a single island`
        : `islands that don't resolve their packages the same way`;

      const getIslands = () => {
        const islands: Record<string, any> = {
          a: {workspaces: [`workspace-a`], linker: `node-modules`},
        };

        if (islandCount > 1)
          islands.b = {workspaces: [`workspace-b`], linker: `node-modules`};

        return islands;
      };

      test(
        `it should install again a project with a link: dependency (${islandsLabel})`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              dependencies: {
                [`one-fixed-dep`]: `1.0.0`,
                [`local`]: `link:../local`,
              },
            },
            [`packages/workspace-b`]: {
              name: `workspace-b`,
              version: `1.0.0`,
              dependencies: {
                [`one-fixed-dep`]: `1.0.0`,
              },
              resolutions: {
                [`one-fixed-dep/no-deps`]: `-`,
              },
            },
          },
          async ({path, run}) => {
            await xfs.mkdirPromise(`${path}/packages/local` as PortablePath);
            await xfs.writeFilePromise(`${path}/packages/local/index.js` as PortablePath, `module.exports = 42;\n`);

            await yarn.writeConfiguration(path, {
              unstableIslands: getIslands(),
            });

            await run(`install`);

            const lockfileSource = await readLockfileSource(path);

            // The lockfile doesn't store what link: dependencies resolve
            // to; the second install has to find it out again
            await run(`install`);
            await expect(readLockfileSource(path)).resolves.toEqual(lockfileSource);

            await run(`install`, `--immutable`);

            await expect(
              xfs.realpathPromise(`${path}/packages/workspace-a/node_modules/local` as PortablePath),
            ).resolves.toEqual(await xfs.realpathPromise(`${path}/packages/local` as PortablePath));
          },
        ),
      );

      test(
        `it should install a fresh clone when a link: dependency stands in for a peer dependency (${islandsLabel})`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
          },
          {
            // fallback-peer-deps lists no-deps both as a dependency and
            // as a peer dependency: it uses its own when nobody provides
            // it one
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              dependencies: {
                [`fallback-peer-deps`]: `1.0.0`,
              },
              resolutions: {
                [`fallback-peer-deps/no-deps`]: `link:../fallback`,
              },
            },
            [`packages/workspace-b`]: {
              name: `workspace-b`,
              version: `1.0.0`,
              dependencies: {
                [`fallback-peer-deps`]: `1.0.0`,
              },
              resolutions: {
                [`fallback-peer-deps/no-deps`]: `-`,
              },
            },
          },
          async ({path, run}) => {
            await xfs.mkdirPromise(`${path}/packages/fallback` as PortablePath);

            await yarn.writeConfiguration(path, {
              unstableIslands: getIslands(),
            });

            await run(`install`);

            const lockfileSource = await readLockfileSource(path);

            // What a fresh clone looks like: the lockfile, nothing installed
            await xfs.removePromise(`${path}/.yarn` as PortablePath);
            await xfs.removePromise(`${path}/node_modules` as PortablePath);
            await xfs.removePromise(`${path}/packages/workspace-a/node_modules` as PortablePath);
            await xfs.removePromise(`${path}/packages/workspace-b/node_modules` as PortablePath);

            await run(`install`);
            await expect(readLockfileSource(path)).resolves.toEqual(lockfileSource);

            await expect(
              xfs.existsPromise(`${path}/packages/workspace-a/node_modules/fallback-peer-deps` as PortablePath),
            ).resolves.toBe(true);
          },
        ),
      );

      test(
        `it should resolve the locked islands again when the package extensions change (${islandsLabel})`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              dependencies: {
                [`one-fixed-dep`]: `1.0.0`,
              },
            },
            [`packages/workspace-b`]: {
              name: `workspace-b`,
              version: `1.0.0`,
              dependencies: {
                [`one-fixed-dep`]: `1.0.0`,
              },
              resolutions: {
                [`one-fixed-dep/no-deps`]: `-`,
              },
            },
          },
          async ({path, run}) => {
            await yarn.writeConfiguration(path, {
              unstableIslands: getIslands(),
            });

            await run(`install`);

            expect(findLockfileEntry((await readLockfile(path)).islands.a, `one-fixed-dep`).resolution.dependencies).toEqual({
              [`no-deps`]: `npm:1.0.0`,
            });

            await yarn.writeConfiguration(path, {
              unstableIslands: getIslands(),
              packageExtensions: {
                [`one-fixed-dep@*`]: {
                  dependencies: {
                    [`no-deps-bins`]: `1.0.0`,
                  },
                },
              },
            });

            await run(`install`);

            const lockfile = await readLockfile(path);

            expect(findLockfileEntry(lockfile.islands.a, `one-fixed-dep`).resolution.dependencies).toEqual({
              [`no-deps`]: `npm:1.0.0`,
              [`no-deps-bins`]: `npm:1.0.0`,
            });

            expect(findLockfileEntry(lockfile.islands.a, `no-deps-bins`)).toBeDefined();

            await expect(
              xfs.existsPromise(`${path}/packages/workspace-a/node_modules/no-deps-bins` as PortablePath),
            ).resolves.toBe(true);
          },
        ),
      );
    }

    test(
      `it should resolve the locked islands again when a catalog changes`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `catalog:`,
            },
          },
        },
        async ({path, run, source}) => {
          const unstableIslands = {
            main: {
              workspaces: [`workspace-a`],
              linker: `node-modules`,
            },
          };

          await yarn.writeConfiguration(path, {
            unstableIslands,
            catalog: {
              [`no-deps`]: `1.0.0`,
            },
          });

          await run(`install`);

          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });

          await yarn.writeConfiguration(path, {
            unstableIslands,
            catalog: {
              [`no-deps`]: `2.0.0`,
            },
          });

          await run(`install`);

          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });
        },
      ),
    );

    test(
      `it should keep the optional peer dependencies of each island`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`optional-peer-deps`]: `1.0.0`,
            },
            resolutions: {
              [`optional-peer-deps/no-deps`]: `-`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`optional-peer-deps`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              a: {workspaces: [`workspace-a`], linker: `node-modules`},
              b: {workspaces: [`workspace-b`], linker: `node-modules`},
            },
          });

          await run(`install`);

          const lockfileSource = await readLockfileSource(path);
          const lockfile = JSON.parse(lockfileSource);

          // The island that removed the peer dependency mustn't keep
          // listing it as optional, nor take it away from the other one
          expect(findLockfileEntry(lockfile.islands.a, `optional-peer-deps`).resolution).toEqual({
            resolution: `optional-peer-deps@npm:1.0.0`,
            version: `1.0.0`,
          });

          expect(findLockfileEntry(lockfile.islands.b, `optional-peer-deps`).resolution).toEqual({
            resolution: `optional-peer-deps@npm:1.0.0`,
            version: `1.0.0`,
            peerDependencies: {
              [`@types/no-deps`]: `*`,
              [`no-deps`]: `*`,
            },
            optionalPeerDependencies: [
              `@types/no-deps`,
              `no-deps`,
            ],
          });

          await run(`install`, `--immutable`);
          await expect(readLockfileSource(path)).resolves.toEqual(lockfileSource);
        },
      ),
    );

    test(
      `it should build the packages of an island after their dependencies`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`one-fixed-dep-checked`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          // The build of one-fixed-dep-checked fails unless no-deps-checked
          // has been built by the time it runs
          const {stdout} = await run(`install`);

          const dependencyBuild = stdout.indexOf(`no-deps-checked@npm:1.0.0 must be built`);
          const dependentBuild = stdout.indexOf(`one-fixed-dep-checked@npm:1.0.0 must be built`);

          expect(dependencyBuild).not.toEqual(-1);
          expect(dependentBuild).toBeGreaterThan(dependencyBuild);

          await expect(
            source(`require('no-deps-checked/built')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toEqual(42);
        },
      ),
    );

    test(
      `it should build the packages of an island that depend on each other`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`build-loop-entry`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          await expect(
            source(`require('build-loop-entry/built') + require('build-loop-exit/built')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toEqual(84);
        },
      ),
    );

    test(
      `it should install aliased packages from the package they stand for`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`aliased`]: `npm:no-deps@^1.0.0`,
              // The registry also has a package under that name
              [`no-deps-bins`]: `npm:no-deps@^1.0.0`,
              [`aliased-tag`]: `npm:no-deps@latest`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const cwd = `${path}/packages/workspace-a` as PortablePath;

          await expect(source(`require('aliased')`, {cwd})).resolves.toMatchObject({name: `no-deps`, version: `1.1.0`});
          await expect(source(`require('no-deps-bins')`, {cwd})).resolves.toMatchObject({name: `no-deps`, version: `1.1.0`});
          await expect(source(`require('aliased-tag')`, {cwd})).resolves.toMatchObject({name: `no-deps`, version: `2.0.0`});

          const lockfileSource = await readLockfileSource(path);

          expect(getLockedLocators(JSON.parse(lockfileSource).islands.main)).toEqual([
            `aliased-tag@npm:no-deps@2.0.0`,
            `aliased@npm:no-deps@1.1.0`,
            `no-deps-bins@npm:no-deps@1.1.0`,
          ]);

          await run(`install`, `--immutable`);
          await expect(readLockfileSource(path)).resolves.toEqual(lockfileSource);
        },
      ),
    );

    test(
      `it should install an alias next to a direct dependency on the same package`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`aliased`]: `npm:no-deps@^1.0.0`,
              [`no-deps`]: `^2.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          const cwd = `${path}/packages/workspace-a` as PortablePath;

          await expect(source(`require('aliased')`, {cwd})).resolves.toMatchObject({name: `no-deps`, version: `1.1.0`});
          await expect(source(`require('no-deps')`, {cwd})).resolves.toMatchObject({name: `no-deps`, version: `2.0.0`});
        },
      ),
    );

    test(
      `it should pick a version of an aliased package that suits all its dependents`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`aliased`]: `npm:no-deps@^1.0.0`,
            },
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            dependencies: {
              [`aliased`]: `npm:no-deps@~1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-*`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          expect(getLockedLocators((await readLockfile(path)).islands.main)).toEqual([
            `aliased@npm:no-deps@1.0.1`,
          ]);

          // The version that got locked is kept as long as it's in range
          await xfs.writeJsonPromise(`${path}/packages/workspace-b/package.json` as PortablePath, {
            name: `workspace-b`,
            version: `1.0.0`,
          });

          await run(`install`);

          expect(getLockedLocators((await readLockfile(path)).islands.main)).toEqual([
            `aliased@npm:no-deps@1.0.1`,
          ]);
        },
      ),
    );

    test(
      `it should not take an aliased package for the one it's named after`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps-bins`]: `npm:no-deps@1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          // The version locked for the alias is in the new range, but it's
          // the one of another package
          await xfs.writeJsonPromise(`${path}/packages/workspace-a/package.json` as PortablePath, {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps-bins`]: `1.0.0`,
            },
          });

          await run(`install`);

          await expect(
            source(`require('no-deps-bins/package.json')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
          ).resolves.toMatchObject({name: `no-deps-bins`, version: `1.0.0`});
        },
      ),
    );

    test(
      `it should install the aliases its packages depend on`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`one-dep-alias-bins`]: `1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await run(`install`);

          expect(getLockedLocators((await readLockfile(path)).islands.main)).toContain(`@fixture/old@npm:has-bin-entries@1.0.0`);

          await run(`install`, `--immutable`);
        },
      ),
    );

    test(
      `it should not link an alias to the workspace that has the name of its package`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`aliased`]: `npm:no-deps@^1.0.0`,
            },
          },
          [`packages/no-deps`]: {
            name: `no-deps`,
            version: `1.0.0`,
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          // The second install reuses the island from the lockfile
          for (const args of [[], [`--immutable`]]) {
            await run(`install`, ...args);

            await expect(
              source(`require('aliased')`, {cwd: `${path}/packages/workspace-a` as PortablePath}),
            ).resolves.toMatchObject({name: `no-deps`, version: `1.1.0`});
          }
        },
      ),
    );

    test(
      `it should resolve aliased PyPI packages from the package they stand for`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`aliased`]: `pypi:pypi-no-deps@<1.1`,
              [`aliased-extras`]: `pypi:pypi-extra-provider@>=1.0#extras=tools`,
              [`aliased-variants`]: `pypi:pypi-universal2@>=1.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${await tests.startPackageServer()}/simple/`,
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `venv`,
              },
            },
          });

          await run(`install`);

          const lockfileSource = await readLockfileSource(path);
          const locators = getLockedLocators(JSON.parse(lockfileSource).islands.main);

          expect(locators).toEqual(expect.arrayContaining([
            `aliased-extras@pypi:pypi-extra-provider@1.0.0`,
            `aliased-variants@pypi:pypi-universal2@1.0.0`,
            `aliased@pypi:pypi-no-deps@1.0.0`,
            `pypi-entry-points@pypi:1.0.0`,
          ]));

          await run(`install`, `--immutable`);
          await expect(readLockfileSource(path)).resolves.toEqual(lockfileSource);
        },
      ),
    );

    test(
      `it should tell which aliases don't match any version`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`aliased`]: `npm:no-deps@^99.0.0`,
            },
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {
                workspaces: [`workspace-a`],
                linker: `node-modules`,
              },
            },
          });

          await expect(run(`install`)).rejects.toMatchObject({
            stdout: expect.stringContaining(`no version matches aliased@npm:no-deps@^99.0.0`),
          });
        },
      ),
    );
  });
});
