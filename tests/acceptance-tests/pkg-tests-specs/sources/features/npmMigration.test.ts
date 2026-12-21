import {Filename, PortablePath, ppath, xfs} from '@yarnpkg/fslib';
import {tests}                              from 'pkg-tests-core';

const PACKAGE_LOCK = `package-lock.json` as Filename;

// The tarball url the npm registry would have recorded for the given package
const registryEntry = async (name: string, version: string, extra: Record<string, unknown> = {}) => {
  const registryUrl = await tests.startPackageServer();
  const localName = name.replace(/^@[^/]+\//, ``);

  return {
    version,
    resolved: `${registryUrl}/${name}/-/${localName}-${version}.tgz`,
    integrity: `sha512-AAAA`,
    ...extra,
  };
};

const writePackageLock = async (path: PortablePath, packages: Record<string, unknown>, {filename = PACKAGE_LOCK, lockfileVersion = 3}: {filename?: Filename, lockfileVersion?: number} = {}) => {
  await xfs.writeJsonPromise(ppath.join(path, filename), {
    name: `my-project`,
    version: `1.0.0`,
    lockfileVersion,
    requires: true,
    packages,
  });
};

describe(`Features`, () => {
  describe(`npm Migration`, () => {
    test(
      `it should keep the versions of direct and transitive dependencies, and write a regular lockfile`,
      makeTemporaryEnv({
        dependencies: {
          [`one-range-dep`]: `^1.0.0`,
          [`@scoped/no-deps`]: `^1.0.0`,
        },
      }, async ({path, run, source}) => {
        // A fresh install would resolve no-deps@^1.0.0 to 1.1.0, and @scoped/no-deps@^1.0.0 to 1.0.1
        await writePackageLock(path, {
          [``]: {
            name: `my-project`,
            dependencies: {
              [`one-range-dep`]: `^1.0.0`,
              [`@scoped/no-deps`]: `^1.0.0`,
            },
          },
          [`node_modules/@scoped/no-deps`]: await registryEntry(`@scoped/no-deps`, `1.0.0`),
          [`node_modules/no-deps`]: await registryEntry(`no-deps`, `1.0.0`),
          [`node_modules/one-range-dep`]: await registryEntry(`one-range-dep`, `1.0.0`, {
            dependencies: {
              [`no-deps`]: `^1.0.0`,
            },
          }),
        });

        const {stdout} = await run(`install`);

        expect(stdout).toContain(`Migrating from npm (package-lock.json); 3 descriptors will keep the version they were locked to`);
        expect(stdout).toContain(`package-lock.json has been left untouched`);
        expect(stdout).not.toContain(`Can't import`);

        await expect(source(`require('@scoped/no-deps/package.json').version`)).resolves.toEqual(`1.0.0`);
        await expect(source(`require('one-range-dep').dependencies['no-deps'].version`)).resolves.toEqual(`1.0.0`);

        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));
        expect(lockfile.entries[`no-deps@npm:^1.0.0`].resolution.resolution).toEqual(`no-deps@npm:1.0.0`);
        expect(lockfile.entries[`@scoped/no-deps@npm:^1.0.0`].resolution.resolution).toEqual(`@scoped/no-deps@npm:1.0.0`);

        // The npm lockfile is left in place
        await expect(xfs.existsPromise(ppath.join(path, PACKAGE_LOCK))).resolves.toEqual(true);

        // The migrated lockfile is now stable, and takes precedence
        const {stdout: secondStdout} = await run(`install`, `--immutable`);
        expect(secondStdout).not.toContain(`Migrating from npm`);
      }),
    );

    test(
      `it should import the dependencies of the workspaces`,
      makeTemporaryEnv({
        private: true,
        workspaces: [`packages/*`],
        dependencies: {
          [`no-deps`]: `^1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.mkdirpPromise(ppath.join(path, `packages/a`));
        await xfs.mkdirpPromise(ppath.join(path, `packages/b`));

        await xfs.writeJsonPromise(ppath.join(path, `packages/a/package.json`), {
          name: `a`,
          version: `1.0.0`,
          dependencies: {
            [`b`]: `*`,
            [`one-range-dep`]: `^1.0.0`,
          },
        });

        await xfs.writeJsonPromise(ppath.join(path, `packages/b/package.json`), {
          name: `b`,
          version: `1.0.0`,
          dependencies: {
            [`no-deps`]: `~1.0.0`,
          },
        });

        await writePackageLock(path, {
          [``]: {
            name: `my-project`,
            workspaces: [`packages/*`],
            dependencies: {
              [`no-deps`]: `^1.0.0`,
            },
          },
          [`node_modules/a`]: {resolved: `packages/a`, link: true},
          [`node_modules/b`]: {resolved: `packages/b`, link: true},
          [`node_modules/no-deps`]: await registryEntry(`no-deps`, `1.0.1`),
          [`node_modules/one-range-dep`]: await registryEntry(`one-range-dep`, `1.0.0`, {
            dependencies: {
              [`no-deps`]: `^1.0.0`,
            },
          }),
          [`packages/a`]: {
            version: `1.0.0`,
            dependencies: {
              [`b`]: `*`,
              [`one-range-dep`]: `^1.0.0`,
            },
          },
          [`packages/b`]: {
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `~1.0.0`,
            },
          },
          [`packages/b/node_modules/no-deps`]: await registryEntry(`no-deps`, `1.0.0`),
        });

        const {stdout} = await run(`install`);

        // The project folders listed in the lockfile aren't packages to import
        expect(stdout).not.toContain(`Can't import`);

        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));
        expect(lockfile.entries[`no-deps@npm:^1.0.0`].resolution.resolution).toEqual(`no-deps@npm:1.0.1`);
        expect(lockfile.entries[`no-deps@npm:~1.0.0`].resolution.resolution).toEqual(`no-deps@npm:1.0.0`);
        expect(lockfile.entries[`one-range-dep@npm:^1.0.0`].resolution.resolution).toEqual(`one-range-dep@npm:1.0.0`);

        // The dependency on the other workspace isn't pinned to a registry package
        expect(Object.keys(lockfile.entries).filter(key => key.startsWith(`b@`))).toEqual([]);

        await expect(source(`require('no-deps/package.json').version`)).resolves.toEqual(`1.0.1`);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should import aliases`,
      makeTemporaryEnv({
        dependencies: {
          [`my-no-deps`]: `npm:no-deps@^1.0.0`,
        },
      }, async ({path, run, source}) => {
        await writePackageLock(path, {
          [``]: {
            dependencies: {
              [`my-no-deps`]: `npm:no-deps@^1.0.0`,
            },
          },
          [`node_modules/my-no-deps`]: {
            name: `no-deps`,
            ...await registryEntry(`no-deps`, `1.0.0`),
          },
        });

        await run(`install`);

        await expect(source(`require('my-no-deps/package.json')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it should import version 1 lockfiles`,
      makeTemporaryEnv({
        dependencies: {
          [`one-range-dep`]: `^1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, PACKAGE_LOCK), {
          name: `my-project`,
          version: `1.0.0`,
          lockfileVersion: 1,
          requires: true,
          dependencies: {
            [`no-deps`]: await registryEntry(`no-deps`, `1.0.0`),
            [`one-range-dep`]: await registryEntry(`one-range-dep`, `1.0.0`, {
              requires: {
                [`no-deps`]: `^1.0.0`,
              },
            }),
          },
        });

        await run(`install`);

        await expect(source(`require('one-range-dep/package.json').version`)).resolves.toEqual(`1.0.0`);
        await expect(source(`require('one-range-dep').dependencies['no-deps'].version`)).resolves.toEqual(`1.0.0`);
      }),
    );

    test(
      `it should resolve again the entries it can't import, and report them`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^1.0.0`,
        },
      }, async ({path, run, source}) => {
        // The tarball of an arbitrary url, for example because of an override
        await writePackageLock(path, {
          [``]: {
            dependencies: {
              [`no-deps`]: `^1.0.0`,
            },
          },
          [`node_modules/no-deps`]: {
            version: `1.0.0`,
            resolved: `https://example.com/some-tarball.tgz`,
          },
        });

        const {stdout} = await run(`install`);

        expect(stdout).toMatch(/no-deps.*https:\/\/example\.com\/some-tarball\.tgz.*Can't import this entry from package-lock\.json/);

        await expect(source(`require('no-deps/package.json').version`)).resolves.toEqual(`1.1.0`);
      }),
    );

    test(
      `it should refuse to migrate the lockfile during immutable installs`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^1.0.0`,
        },
      }, async ({path, run}) => {
        await writePackageLock(path, {
          [``]: {
            dependencies: {
              [`no-deps`]: `^1.0.0`,
            },
          },
          [`node_modules/no-deps`]: await registryEntry(`no-deps`, `1.0.0`),
        });

        const packageLock = await xfs.readFilePromise(ppath.join(path, PACKAGE_LOCK), `utf8`);

        await expect(run(`install`, `--immutable`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`The dependencies are locked by package-lock.json, which isn't a Yarn lockfile; migrating it requires an install without --immutable`),
        });

        await expect(xfs.existsPromise(ppath.join(path, Filename.lockfile))).resolves.toEqual(false);
        await expect(xfs.readFilePromise(ppath.join(path, PACKAGE_LOCK), `utf8`)).resolves.toEqual(packageLock);
      }),
    );

    test(
      `it should warn about lockfiles it can't read, and resolve the dependencies again`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeFilePromise(ppath.join(path, PACKAGE_LOCK), `{"lockfileVersion": 3, "packages": {`);

        const {stdout} = await run(`install`);

        expect(stdout).toContain(`Can't import package-lock.json`);
        expect(stdout).toContain(`the dependencies will be resolved again`);

        await expect(source(`require('no-deps/package.json').version`)).resolves.toEqual(`1.1.0`);
      }),
    );

    describe(`Precedence`, () => {
      test(
        `it should ignore the npm lockfile when the project has a Yarn lockfile`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps`]: `^1.0.0`,
          },
        }, async ({path, run, source}) => {
          await xfs.writeFilePromise(ppath.join(path, Filename.lockfile), [
            `# THIS IS AN AUTOGENERATED FILE. DO NOT EDIT THIS FILE DIRECTLY.\n`,
            `# yarn lockfile v1\n`,
            `\n`,
            `\n`,
            `no-deps@^1.0.0:\n`,
            `  version "1.0.1"\n`,
            `  resolved "https://registry.yarnpkg.com/no-deps/-/no-deps-1.0.1.tgz#0000000000000000000000000000000000000000"\n`,
          ].join(``));

          await writePackageLock(path, {
            [``]: {
              dependencies: {
                [`no-deps`]: `^1.0.0`,
              },
            },
            [`node_modules/no-deps`]: await registryEntry(`no-deps`, `1.0.0`),
          });

          const {stdout} = await run(`install`);

          expect(stdout).not.toContain(`package-lock.json`);

          await expect(source(`require('no-deps/package.json').version`)).resolves.toEqual(`1.0.1`);
        }),
      );

      test(
        `it should prefer npm-shrinkwrap.json over package-lock.json`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps`]: `^1.0.0`,
          },
        }, async ({path, run, source}) => {
          await writePackageLock(path, {
            [``]: {
              dependencies: {
                [`no-deps`]: `^1.0.0`,
              },
            },
            [`node_modules/no-deps`]: await registryEntry(`no-deps`, `1.0.0`),
          });

          await writePackageLock(path, {
            [``]: {
              dependencies: {
                [`no-deps`]: `^1.0.0`,
              },
            },
            [`node_modules/no-deps`]: await registryEntry(`no-deps`, `1.0.1`),
          }, {filename: `npm-shrinkwrap.json` as Filename});

          const {stdout} = await run(`install`);

          expect(stdout).toContain(`Migrating from npm (npm-shrinkwrap.json)`);
          expect(stdout).toContain(`package-lock.json has been ignored, since npm-shrinkwrap.json takes precedence over it`);

          await expect(source(`require('no-deps/package.json').version`)).resolves.toEqual(`1.0.1`);
        }),
      );
    });
  });
});
