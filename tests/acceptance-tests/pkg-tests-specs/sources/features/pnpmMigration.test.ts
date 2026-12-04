import {Filename, PortablePath, ppath, xfs} from '@yarnpkg/fslib';
import {tests}                              from 'pkg-tests-core';

const PNPM_LOCKFILE = `pnpm-lock.yaml` as Filename;

type PnpmLockfileSections = {
  importers: Array<string>;
  packages: Array<string>;
  snapshots?: Array<string>;
};

// Follows the layout pnpm 10 uses when writing its lockfiles
const makePnpmLockfile = ({importers, packages, snapshots = []}: PnpmLockfileSections) => [
  `lockfileVersion: '9.0'`,
  ``,
  `settings:`,
  `  autoInstallPeers: true`,
  `  excludeLinksFromLockfile: false`,
  ``,
  `importers:`,
  ``,
  ...importers,
  ``,
  `packages:`,
  ``,
  ...packages,
  ``,
  `snapshots:`,
  ``,
  ...snapshots,
  ``,
].join(`\n`);

const writePnpmLockfile = async (path: PortablePath, sections: PnpmLockfileSections, rel: string = PNPM_LOCKFILE) => {
  const lockfilePath = ppath.join(path, rel as PortablePath);

  await xfs.mkdirpPromise(ppath.dirname(lockfilePath));
  await xfs.writeFilePromise(lockfilePath, makePnpmLockfile(sections));
};

// What pnpm writes for one-range-dep@1.0.0 and one-scoped-range-dep@1.0.0
// when only the 1.0.0 releases of their dependencies exist; a fresh install
// would pick no-deps@1.1.0 and @scoped/no-deps@1.0.1 for them instead
const RANGE_DEPS_LOCKFILE: PnpmLockfileSections = {
  importers: [
    `  .:`,
    `    dependencies:`,
    `      one-range-dep:`,
    `        specifier: 1.0.0`,
    `        version: 1.0.0`,
    `      one-scoped-range-dep:`,
    `        specifier: 1.0.0`,
    `        version: 1.0.0`,
  ],
  packages: [
    `  '@scoped/no-deps@1.0.0':`,
    `    resolution: {integrity: sha1-/wMup4dV55wgKYKT6vBSRs0mWJI=}`,
    ``,
    `  no-deps@1.0.0:`,
    `    resolution: {integrity: sha1-wF1j2cqzL1vayXreWYfapd7AwuA=}`,
    ``,
    `  one-range-dep@1.0.0:`,
    `    resolution: {integrity: sha1-ZrO3Uv2Oeg7SzRUphQppBlmB+SQ=}`,
    ``,
    `  one-scoped-range-dep@1.0.0:`,
    `    resolution: {integrity: sha1-AAAAAAAAAAAAAAAAAAAAAAAAAAA=}`,
  ],
  snapshots: [
    `  '@scoped/no-deps@1.0.0': {}`,
    ``,
    `  no-deps@1.0.0: {}`,
    ``,
    `  one-range-dep@1.0.0:`,
    `    dependencies:`,
    `      no-deps: 1.0.0`,
    ``,
    `  one-scoped-range-dep@1.0.0:`,
    `    dependencies:`,
    `      '@scoped/no-deps': 1.0.0`,
  ],
};

const MIGRATION_MODE = {
  enableMigrationMode: true,
};

const RANGE_DEPS_MANIFEST = {
  dependencies: {
    [`one-range-dep`]: `1.0.0`,
    [`one-scoped-range-dep`]: `1.0.0`,
  },
};

const expectRangeDepsToBeLocked = async (source: (script: string) => Promise<unknown>) => {
  await expect(source(`require('one-scoped-range-dep')`)).resolves.toMatchObject({
    name: `one-scoped-range-dep`,
    version: `1.0.0`,
    dependencies: {
      [`@scoped/no-deps`]: {
        name: `@scoped/no-deps`,
        version: `1.0.0`,
      },
    },
  });

  await expect(source(`require('one-range-dep')`)).resolves.toMatchObject({
    name: `one-range-dep`,
    version: `1.0.0`,
    dependencies: {
      [`no-deps`]: {
        name: `no-deps`,
        version: `1.0.0`,
      },
    },
  });
};

describe(`Features`, () => {
  describe(`Pnpm Migration`, () => {
    test(
      `it should keep the versions of direct and transitive dependencies, and write a regular lockfile`,
      makeTemporaryEnv(RANGE_DEPS_MANIFEST, async ({path, run, source}) => {
        await writePnpmLockfile(path, RANGE_DEPS_LOCKFILE);

        const {stdout} = await run(`install`);

        expect(stdout).toContain(`Migrating from pnpm (pnpm-lock.yaml); 2 descriptors will keep the version they were locked to, and the others will prefer the 4 versions it lists`);
        expect(stdout).toContain(`pnpm-lock.yaml has been left untouched`);
        expect(stdout).not.toContain(`Can't import`);

        await expectRangeDepsToBeLocked(source);

        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));
        expect(lockfile.entries[`no-deps@npm:^1.0.0`].resolution.resolution).toEqual(`no-deps@npm:1.0.0`);
        expect(lockfile.entries[`@scoped/no-deps@npm:^1.0.0`].resolution.resolution).toEqual(`@scoped/no-deps@npm:1.0.0`);

        await expect(xfs.existsPromise(ppath.join(path, PNPM_LOCKFILE))).resolves.toEqual(true);

        // The Yarn lockfile is now complete, and takes precedence
        const {stdout: immutableStdout} = await run(`install`, `--immutable`);
        expect(immutableStdout).not.toContain(`Migrating from pnpm`);
      }),
    );

    test(
      `it should import the dependencies of the workspaces, and report the ones Yarn doesn't know about`,
      makeTemporaryEnv({
        private: true,
        workspaces: [`packages/*`],
      }, async ({path, run}) => {
        await xfs.mkdirpPromise(ppath.join(path, `packages/a`));
        await xfs.mkdirpPromise(ppath.join(path, `packages/b`));

        await xfs.writeJsonPromise(ppath.join(path, `packages/a/package.json`), {
          name: `a`,
          version: `1.0.0`,
          dependencies: {
            [`b`]: `workspace:*`,
            [`no-deps`]: `^1.0.0`,
          },
        });

        await xfs.writeJsonPromise(ppath.join(path, `packages/b/package.json`), {
          name: `b`,
          version: `1.0.0`,
          dependencies: {
            [`one-range-dep`]: `^1.0.0`,
          },
        });

        await writePnpmLockfile(path, {
          importers: [
            `  .: {}`,
            ``,
            `  packages/a:`,
            `    dependencies:`,
            `      b:`,
            `        specifier: workspace:*`,
            `        version: link:../b`,
            `      no-deps:`,
            `        specifier: ^1.0.0`,
            `        version: 1.0.1`,
            ``,
            `  packages/b:`,
            `    dependencies:`,
            `      one-range-dep:`,
            `        specifier: ^1.0.0`,
            `        version: 1.0.0`,
            ``,
            `  packages/c: {}`,
          ],
          packages: [
            `  no-deps@1.0.1:`,
            `    resolution: {integrity: sha1-AAAAAAAAAAAAAAAAAAAAAAAAAAA=}`,
            ``,
            `  one-range-dep@1.0.0:`,
            `    resolution: {integrity: sha1-ZrO3Uv2Oeg7SzRUphQppBlmB+SQ=}`,
          ],
          snapshots: [
            `  no-deps@1.0.1: {}`,
            ``,
            `  one-range-dep@1.0.0:`,
            `    dependencies:`,
            `      no-deps: 1.0.1`,
          ],
        });

        const {stdout} = await run(`install`);

        expect(stdout).toContain(`Migrating from pnpm (pnpm-lock.yaml); 2 descriptors will keep the version they were locked to`);
        expect(stdout).toContain(`pnpm-lock.yaml lists the packages/c workspace, which isn't part of the project`);

        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));
        expect(lockfile.entries[`no-deps@npm:^1.0.0`].resolution.resolution).toEqual(`no-deps@npm:1.0.1`);
        expect(lockfile.entries[`one-range-dep@npm:^1.0.0`].resolution.resolution).toEqual(`one-range-dep@npm:1.0.0`);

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
        await writePnpmLockfile(path, {
          importers: [
            `  .:`,
            `    dependencies:`,
            `      my-no-deps:`,
            `        specifier: npm:no-deps@^1.0.0`,
            `        version: no-deps@1.0.0`,
          ],
          packages: [
            `  no-deps@1.0.0:`,
            `    resolution: {integrity: sha1-wF1j2cqzL1vayXreWYfapd7AwuA=}`,
          ],
          snapshots: [
            `  no-deps@1.0.0: {}`,
          ],
        });

        await run(`install`);

        await expect(source(`require('my-no-deps/package.json')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it should correctly import resolutions from packages with non-conventional urls`,
      makeTemporaryEnv({
        dependencies: {
          [`unconventional-tarball`]: `*`,
        },
      }, async ({path, run, source}) => {
        const registryUrl = await tests.startPackageServer();

        // A fresh install would resolve unconventional-tarball@* to 2.0.0
        await writePnpmLockfile(path, {
          importers: [
            `  .:`,
            `    dependencies:`,
            `      unconventional-tarball:`,
            `        specifier: '*'`,
            `        version: 1.0.0`,
          ],
          packages: [
            `  unconventional-tarball@1.0.0:`,
            `    resolution: {integrity: sha1-Ktc2y/z7NTTxNB6xcpGjnfFaKso=, tarball: ${registryUrl}/unconventional-tarball/tralala/unconventional-tarball-1.0.0.tgz}`,
          ],
          snapshots: [
            `  unconventional-tarball@1.0.0: {}`,
          ],
        });

        const {stdout} = await run(`install`);

        expect(stdout).not.toContain(`Can't import`);

        await expect(source(`require('unconventional-tarball')`)).resolves.toMatchObject({
          name: `unconventional-tarball`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it should import the copy of the lockfile pnpm keeps in node_modules when the project doesn't have one`,
      makeTemporaryEnv(RANGE_DEPS_MANIFEST, async ({path, run, source}) => {
        await writePnpmLockfile(path, RANGE_DEPS_LOCKFILE, `node_modules/.pnpm/lock.yaml`);

        const {stdout} = await run(`install`);

        expect(stdout).toContain(`Migrating from pnpm (node_modules/.pnpm/lock.yaml)`);

        await expectRangeDepsToBeLocked(source);
      }),
    );

    test(
      `it should import the lockfile in migration mode, without writing a lockfile at the root`,
      makeTemporaryEnv(RANGE_DEPS_MANIFEST, async ({path, run, source}) => {
        await writePnpmLockfile(path, RANGE_DEPS_LOCKFILE);

        const {stdout} = await run(`install`, MIGRATION_MODE);

        expect(stdout).toContain(`Migrating from pnpm (pnpm-lock.yaml)`);

        await expect(xfs.existsPromise(ppath.join(path, Filename.lockfile))).resolves.toEqual(false);
        await expect(xfs.existsPromise(ppath.join(path, `.yarn/ignore/migration/yarn.lock` as PortablePath))).resolves.toEqual(true);

        await expectRangeDepsToBeLocked(script => source(script, MIGRATION_MODE));
      }),
    );

    test(
      `it should refuse to migrate the lockfile during immutable installs`,
      makeTemporaryEnv(RANGE_DEPS_MANIFEST, async ({path, run}) => {
        await writePnpmLockfile(path, RANGE_DEPS_LOCKFILE);

        await expect(run(`install`, `--immutable`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`The dependencies are locked by pnpm-lock.yaml, which isn't a Yarn lockfile; migrating it requires an install without --immutable`),
        });

        await expect(xfs.existsPromise(ppath.join(path, Filename.lockfile))).resolves.toEqual(false);
      }),
    );

    test(
      `it should warn about lockfiles it can't read, and resolve the dependencies again`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeFilePromise(ppath.join(path, PNPM_LOCKFILE), `lockfileVersion: '9.0'\nimporters: [\n`);

        const {stdout} = await run(`install`);

        expect(stdout).toContain(`Can't import pnpm-lock.yaml`);
        expect(stdout).toContain(`the dependencies will be resolved again`);

        await expect(source(`require('no-deps/package.json').version`)).resolves.toEqual(`1.1.0`);
      }),
    );

    test(
      `it should warn about lockfile versions it doesn't support, and resolve the dependencies again`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeFilePromise(ppath.join(path, PNPM_LOCKFILE), [
          `lockfileVersion: 5.4`,
          ``,
          `specifiers:`,
          `  no-deps: ^1.0.0`,
          ``,
          `dependencies:`,
          `  no-deps: 1.0.0`,
          ``,
          `packages:`,
          ``,
          `  /no-deps/1.0.0:`,
          `    resolution: {integrity: sha1-wF1j2cqzL1vayXreWYfapd7AwuA=}`,
          `    dev: false`,
          ``,
        ].join(`\n`));

        const {stdout} = await run(`install`);

        expect(stdout).toContain(`Can't import pnpm-lock.yaml`);
        expect(stdout).toContain(`5.4`);

        await expect(source(`require('no-deps/package.json').version`)).resolves.toEqual(`1.1.0`);
      }),
    );

    describe(`Precedence`, () => {
      test(
        `it should ignore the pnpm lockfile once the project has a Yarn lockfile`,
        makeTemporaryEnv({
          dependencies: {
            [`@scoped/no-deps`]: `^1.0.0`,
          },
        }, async ({path, run, source}) => {
          const lockedTo = (version: string) => ({
            importers: [
              `  .:`,
              `    dependencies:`,
              `      '@scoped/no-deps':`,
              `        specifier: ^1.0.0`,
              `        version: ${version}`,
            ],
            packages: [
              `  '@scoped/no-deps@${version}':`,
              `    resolution: {integrity: sha1-AAAAAAAAAAAAAAAAAAAAAAAAAAA=}`,
            ],
            snapshots: [
              `  '@scoped/no-deps@${version}': {}`,
            ],
          });

          await writePnpmLockfile(path, lockedTo(`1.0.0`));
          await run(`install`);

          await writePnpmLockfile(path, lockedTo(`1.0.1`));
          const {stdout} = await run(`install`);

          expect(stdout).not.toContain(`Migrating from pnpm`);

          await expect(source(`require('@scoped/no-deps/package.json').version`)).resolves.toEqual(`1.0.0`);
        }),
      );

      test(
        `it should prefer the pnpm lockfile over the npm one`,
        makeTemporaryEnv(RANGE_DEPS_MANIFEST, async ({path, run, source}) => {
          await writePnpmLockfile(path, RANGE_DEPS_LOCKFILE);

          await xfs.writeJsonPromise(ppath.join(path, `package-lock.json` as Filename), {
            lockfileVersion: 3,
            packages: {
              [``]: {
                dependencies: RANGE_DEPS_MANIFEST.dependencies,
              },
              [`node_modules/one-range-dep`]: {
                version: `1.0.0`,
                dependencies: {
                  [`no-deps`]: `^1.0.0`,
                },
              },
              [`node_modules/no-deps`]: {
                version: `1.0.1`,
              },
            },
          });

          const {stdout} = await run(`install`);

          expect(stdout).toContain(`Migrating from pnpm (pnpm-lock.yaml)`);
          expect(stdout).toContain(`package-lock.json has been ignored, since pnpm-lock.yaml takes precedence over it`);

          await expectRangeDepsToBeLocked(source);
        }),
      );
    });
  });
});
