import {xfs, ppath, npath, Filename, PortablePath} from '@yarnpkg/fslib';
import {tests, yarn}                               from 'pkg-tests-core';

import {setPackageWhitelist}                       from '../../../pkg-tests-core/sources/utils/tests';

const {readManifest} = yarn;

const unplugged = {
  unplugged: true,
};

// The files of a package, with their content and whether they're executable
const readPackageFiles = async (folder: PortablePath) => {
  const files = new Map<string, {executable: boolean, content: string}>();

  const walk = async (subfolder: PortablePath) => {
    for (const entry of await xfs.readdirPromise(ppath.join(folder, subfolder), {withFileTypes: true})) {
      const subpath = ppath.join(subfolder, entry.name);

      if (entry.isDirectory()) {
        await walk(subpath);
      } else if (entry.name !== `.ready`) {
        const {mode} = await xfs.statPromise(ppath.join(folder, subpath));
        const content = await xfs.readFilePromise(ppath.join(folder, subpath), `utf8`);

        files.set(subpath, {executable: (mode & 0o111) !== 0, content});
      }
    }
  };

  await walk(PortablePath.dot);

  return files;
};

const expectUnpluggedFiles = async (path: PortablePath, name: string, version: string) => {
  const [unpluggedFolder] = (await xfs.readdirPromise(ppath.join(path, `.yarn/unplugged`)))
    .filter(entry => entry.startsWith(`${name}-npm-${version}-`));

  expect(unpluggedFolder).toBeDefined();

  const fixtureFolder = npath.toPortablePath(await tests.getPackageDirectoryPath(name, version));

  await expect(readPackageFiles(ppath.join(path, `.yarn/unplugged/${unpluggedFolder}/node_modules/${name}` as PortablePath))).resolves.toEqual(await readPackageFiles(fixtureFolder));
};

describe(`Commands`, () => {
  describe(`unplug`, () => {
    test(
      `it should write the files of the unplugged packages`,
      makeTemporaryEnv({
        dependencies: {
          [`has-bin-entries`]: `1.0.0`,
          [`large-files`]: `1.0.0`,
        },
        dependenciesMeta: {
          [`has-bin-entries`]: unplugged,
          [`large-files`]: unplugged,
        },
      }, async ({path, run}) => {
        await run(`install`);

        await expectUnpluggedFiles(path, `has-bin-entries`, `1.0.0`);
        await expectUnpluggedFiles(path, `large-files`, `1.0.0`);
      }),
    );

    test(
      `it should write the files of the unplugged packages from compressed archives`,
      makeTemporaryEnv({
        dependencies: {
          [`has-bin-entries`]: `1.0.0`,
          [`large-files`]: `1.0.0`,
        },
        dependenciesMeta: {
          [`has-bin-entries`]: unplugged,
          [`large-files`]: unplugged,
        },
      }, {
        compressionLevel: 9,
      }, async ({path, run}) => {
        await run(`install`);

        await expectUnpluggedFiles(path, `has-bin-entries`, `1.0.0`);
        await expectUnpluggedFiles(path, `large-files`, `1.0.0`);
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
