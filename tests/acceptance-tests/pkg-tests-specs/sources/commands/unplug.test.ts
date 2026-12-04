import {xfs, ppath, Filename} from '@yarnpkg/fslib';
import {tests, yarn}          from 'pkg-tests-core';

import {setPackageWhitelist}  from '../../../pkg-tests-core/sources/utils/tests';

const {readManifest} = yarn;

const unplugged = {
  unplugged: true,
};

// On Linux, unplugged packages are written from a pack of their files kept
// in the global folder (which the tests keep inside the project)
const listPacks = async (path: string) => {
  const packFolder = ppath.join(path as any, `.yarn/global/packs` as any);
  if (!xfs.existsSync(packFolder))
    return [];

  return (await xfs.readdirPromise(packFolder)).filter(name => name.endsWith(`.pack`));
};

describe(`Commands`, () => {
  describe(`unplug`, () => {
    tests.testIf(
      () => process.platform === `linux`,
      `it should write unplugged packages from a pack, built once`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
          [`one-fixed-dep`]: `1.0.0`,
        },
        dependenciesMeta: {
          [`no-deps`]: unplugged,
          [`one-fixed-dep`]: unplugged,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const packs = await listPacks(path);
        expect(packs).toHaveLength(2);

        const packTimes = await Promise.all(packs.map(async pack => {
          return (await xfs.statPromise(ppath.join(path, `.yarn/global/packs` as any, pack as any))).mtimeMs;
        }));

        await xfs.removePromise(ppath.join(path, `.yarn/unplugged` as any));
        await run(`install`, `--force`);

        await expect(source(`require('one-fixed-dep')`)).resolves.toEqual({
          name: `one-fixed-dep`,
          version: `1.0.0`,
          dependencies: {
            [`no-deps`]: {
              name: `no-deps`,
              version: `1.0.0`,
            },
          },
        });

        // The packs were reused rather than built again
        await expect(listPacks(path)).resolves.toEqual(packs);
        await expect(Promise.all(packs.map(async pack => {
          return (await xfs.statPromise(ppath.join(path, `.yarn/global/packs` as any, pack as any))).mtimeMs;
        }))).resolves.toEqual(packTimes);
      }),
    );

    tests.testIf(
      () => process.platform === `linux`,
      `it should unplug packages whose pack is damaged`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
        dependenciesMeta: {
          [`no-deps`]: unplugged,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const packs = await listPacks(path);
        expect(packs).toHaveLength(1);

        const packPath = ppath.join(path, `.yarn/global/packs` as any, packs[0] as any);
        const packSize = (await xfs.statPromise(packPath)).size;

        // A pack whose index is fine but whose data was cut short
        await xfs.truncatePromise(packPath, packSize - 8);
        await xfs.removePromise(ppath.join(path, `.yarn/unplugged` as any));
        await run(`install`, `--force`);

        await expect(source(`require('no-deps')`)).resolves.toEqual({
          name: `no-deps`,
          version: `1.0.0`,
        });

        // The damaged pack was discarded, and is built again next time
        await expect(listPacks(path)).resolves.toEqual([]);

        await xfs.removePromise(ppath.join(path, `.yarn/unplugged` as any));
        await run(`install`, `--force`);

        await expect(listPacks(path)).resolves.toEqual(packs);
        expect((await xfs.statPromise(packPath)).size).toEqual(packSize);
      }),
    );

    test(
      `it should unplug all dependencies satisfying a range`,
      makeTemporaryEnv({
        dependencies: {
          [`first`]: `npm:no-deps@1.0.0`,
          [`second`]: `npm:no-deps@1.0.1`,
          [`third`]: `npm:no-deps@1.1.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        await run(`unplug`, `no-deps@~1.0`);

        await expect(readManifest(path, {key: `dependenciesMeta`})).resolves.toEqual({
          [`no-deps@1.0.0`]: unplugged,
          [`no-deps@1.0.1`]: unplugged,
        });
      }),
    );

    test(
      `it should be able to unplug packages with peer dependencies`,
      makeTemporaryEnv({
        dependencies: {
          [`peer-deps`]: `npm:peer-deps@1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        await run(`unplug`, `peer-deps`);

        await expect(readManifest(path, {key: `dependenciesMeta`})).resolves.toEqual({
          [`peer-deps@1.0.0`]: unplugged,
        });
      }),
    );

    test(
      `it should unplug all dependencies matching a glob pattern`,
      makeTemporaryEnv({
        dependencies: {
          [`@types/is-number`]: `1.0.0`,
          [`@types/no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        await run(`unplug`, `@types/*`);

        await expect(readManifest(path, {key: `dependenciesMeta`})).resolves.toEqual({
          [`@types/is-number@1.0.0`]: unplugged,
          [`@types/no-deps@1.0.0`]: unplugged,
        });
      }),
    );

    test(
      `it should respect the \`-R,--recursive\` flag`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `2.0.0`,
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        await run(`unplug`, `no-deps`);

        await expect(readManifest(path, {key: `dependenciesMeta`})).resolves.toEqual({
          [`no-deps@2.0.0`]: unplugged,
        });

        await run(`unplug`, `no-deps`, `--recursive`);

        await expect(readManifest(path, {key: `dependenciesMeta`})).resolves.toEqual({
          [`no-deps@2.0.0`]: unplugged,
          [`no-deps@1.0.0`]: unplugged,
        });
      }),
    );

    test(
      `it should respect the \`-A,--all\` flag`,
      makeTemporaryEnv({
        private: true,
        workspaces: [
          `packages/*`,
        ],
      }, async ({path, run, source}) => {
        await xfs.mkdirpPromise(ppath.join(path, `packages/foo`));
        await xfs.mkdirpPromise(ppath.join(path, `packages/bar`));

        await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json`), {
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        });

        await xfs.writeJsonPromise(ppath.join(path, `packages/bar/package.json`), {
          dependencies: {
            [`no-deps`]: `2.0.0`,
          },
        });

        await run(`install`);

        await run(`unplug`, `no-deps`, {
          cwd: ppath.join(path, `packages/foo`),
        });

        await expect(readManifest(path, {key: `dependenciesMeta`})).resolves.toEqual({
          [`no-deps@1.0.0`]: unplugged,
        });

        await run(`unplug`, `no-deps`, `--all`, {
          cwd: ppath.join(path, `packages/foo`),
        });

        await expect(readManifest(path, {key: `dependenciesMeta`})).resolves.toEqual({
          [`no-deps@1.0.0`]: unplugged,
          [`no-deps@2.0.0`]: unplugged,
        });
      }),
    );

    // Our implementation used to have a bug: we weren't traversing into
    // workspaces when the --all flag was set (because we would traverse it
    // anyway as part of the traversal roots), but we were still marking them
    // as "seen" in the context of the infinite recursion guard. As a result,
    // we were never iterating over workspaces that were already detected as
    // the dependency of a previous workspace in the traversal roots.
    test(
      `it should respect the \`-A,--all\` flag even under some particular workspace patterns`,
      makeTemporaryEnv({
        private: true,
        workspaces: [
          `packages/*`,
        ],
      }, async ({path, run, source}) => {
        await xfs.mkdirPromise(ppath.join(path, `packages/a`), {recursive: true});
        await xfs.mkdirPromise(ppath.join(path, `packages/b`), {recursive: true});

        await xfs.writeJsonPromise(ppath.join(path, `packages/a/package.json`), {
          name: `a`,
          dependencies: {
            [`b`]: `workspace:^`,
          },
        });

        await xfs.writeJsonPromise(ppath.join(path, `packages/b/package.json`), {
          name: `b`,
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        });

        await run(`install`);
        await run(`unplug`, `no-deps`, `--all`);

        await expect(readManifest(path, {key: `dependenciesMeta`})).resolves.toEqual({
          [`no-deps@1.0.0`]: unplugged,
        });
      }),
    );

    test(
      `it should respect the \`-A,--all\` and \`-R,--recursive\` flags put together`,
      makeTemporaryEnv({
        private: true,
        workspaces: [
          `packages/*`,
        ],
      }, async ({path, run, source}) => {
        await xfs.mkdirpPromise(ppath.join(path, `packages/foo`));
        await xfs.mkdirpPromise(ppath.join(path, `packages/bar`));

        await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json`), {
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        });

        await xfs.writeJsonPromise(ppath.join(path, `packages/bar/package.json`), {
          dependencies: {
            [`one-fixed-dep`]: `2.0.0`,
          },
        });

        await run(`install`);

        await run(`unplug`, `no-deps`, {
          cwd: ppath.join(path, `packages/foo`),
        });

        await expect(readManifest(path, {key: `dependenciesMeta`})).resolves.toEqual({
          [`no-deps@1.0.0`]: unplugged,
        });

        await run(`unplug`, `no-deps`, `--recursive`, `--all`, {
          cwd: ppath.join(path, `packages/foo`),
        });

        await expect(readManifest(path, {key: `dependenciesMeta`})).resolves.toEqual({
          [`no-deps@1.0.0`]: unplugged,
          [`no-deps@2.0.0`]: unplugged,
        });
      }),
    );

    test(
      `it should respect the \`--json\` flag`,
      makeTemporaryEnv({
        dependencies: {
          [`@types/is-number`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`unplug`, `@types/*`, `--json`);
        const json = JSON.parse(stdout.trim());

        expect(json).toStrictEqual({
          locator: `@types/is-number@npm:1.0.0`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it should not produce duplicate entries for packages with peer dependencies`,
      makeTemporaryEnv({
        dependencies: {
          [`provides-peer-deps-1-0-0`]: `1.0.0`,
          [`peer-deps`]: `1.0.0`,
          [`no-deps`]: `2.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`unplug`, `peer-deps`, `--recursive`, `--json`);
        const lines = stdout.trim().split(`\n`).map(l => JSON.parse(l));

        expect(lines).toHaveLength(1);
        expect(lines[0]).toStrictEqual({
          locator: `peer-deps@npm:1.0.0`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it should not use an outdated install state`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^1.0.0`,
        },
      }, async ({path, run, source}) => {
        // Lock the resolution to a version that isn't the latest to
        // check that the descriptor isn't unlocked during the unplug
        await setPackageWhitelist(new Map([
          [`no-deps`, new Set([`1.0.0`])],
        ]), async () => {
          await run(`install`);
        });

        // If a stale install state was used this will either fail or unlock the descriptor
        await run(`unplug`, `no-deps`);

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          version: `1.0.0`,
        });
      }),
    );
  });
});
