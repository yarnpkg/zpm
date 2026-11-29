import {Filename, ppath, xfs} from '@yarnpkg/fslib';
import {tests}                from 'pkg-tests-core';

describe(`Commands`, () => {
  describe(`up`, () => {
    test(
      `it should bump dependency ranges to their latest`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`up`, `no-deps`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          dependencies: {
            [`no-deps`]: `^2.0.0`,
          },
        });
      }),
    );

    test(
      `it shouldn't do anything when the dependency is already the latest`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^2.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`up`, `no-deps`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          dependencies: {
            [`no-deps`]: `^2.0.0`,
          },
        });
      }),
    );

    test(
      `it should upgrade all dependencies matching a glob pattern (scope & star)`,
      makeTemporaryEnv({
        dependencies: {
          [`@types/is-number`]: `1.0.0`,
          [`@types/no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`up`, `@types/*`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          dependencies: {
            [`@types/is-number`]: `^2.0.0`,
            [`@types/no-deps`]: `^2.0.0`,
          },
        });
      }),
    );

    test(
      `it should upgrade all dependencies matching a glob pattern (scope & star & range)`,
      makeTemporaryEnv({
        dependencies: {
          [`@types/is-number`]: `2.0.0`,
          [`@types/no-deps`]: `2.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`up`, `@types/*@1.0.0`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          dependencies: {
            [`@types/is-number`]: `1.0.0`,
            [`@types/no-deps`]: `1.0.0`,
          },
        });
      }),
    );

    test(
      `it should upgrade all dependencies when the name is *`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^1.0.0`,
          [`@types/is-number`]: `1.0.0`,
          [`@types/no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`up`, `*`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          dependencies: {
            [`no-deps`]: `^2.0.0`,
            [`@types/is-number`]: `^2.0.0`,
            [`@types/no-deps`]: `^2.0.0`,
          },
        });
      }),
    );

    test(
      `it should upgrade regular dependencies to the current project (resolved tag)`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`up`, `no-deps@latest`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toMatchObject({
          dependencies: {
            [`no-deps`]: `^2.0.0`,
          },
        });
      }),
    );

    test.each([
      [`no-deps@^1.0.0`, [], `^1.0.0`, `1.1.0`],
      [`no-deps@~1.0.0`, [`-C`], `~1.0.0`, `1.0.1`],
      [`no-deps@1`, [], `1`, `1.1.0`],
      [`no-deps@^1.0.0`, [`-E`], `^1.0.0`, `1.1.0`],
    ])(
      `it should keep explicit semver ranges as-is (%s %j)`,
      (request, flags, expected, version) => makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `2.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`up`, request, ...flags);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          dependencies: {
            [`no-deps`]: expected,
          },
        });

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          name: `no-deps`,
          version,
        });
      })(),
    );

    test(
      `it should upgrade regular dependencies to the current project (fixed tag)`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`up`, `-F`, `no-deps@latest`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toMatchObject({
          dependencies: {
            [`no-deps`]: `latest`,
          },
        });
      }),
    );

    test(
      `it should upgrade the dependency even when preferReuse is enabled`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, {preferReuse: true}, async ({path, run, source}) => {
        await run(`up`, `no-deps`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          dependencies: {
            [`no-deps`]: `^2.0.0`,
          },
        });
      }),
    );

    test(
      `it should skip build scripts when using --mode=skip-build`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps-scripted`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        const {stdout} = await run(`up`, `no-deps-scripted`, `--mode=skip-build`, {
          env: {
            YARN_ENABLE_INLINE_BUILDS: `1`,
          },
        });

        expect(stdout).not.toContain(`no-deps-scripted@npm:1.0.0 must be built because it never has been before`);
        expect(stdout).not.toContain(`STDOUT preinstall out`);
      }),
    );

    test(
      `it should skip build scripts when using --mode=skip-build (recursive)`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps-scripted`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        const {stdout} = await run(`up`, `no-deps-scripted`, `--recursive`, `--mode=skip-build`, {
          env: {
            YARN_ENABLE_INLINE_BUILDS: `1`,
          },
        });

        expect(stdout).not.toContain(`no-deps-scripted@npm:1.0.0 must be built because it never has been before`);
        expect(stdout).not.toContain(`STDOUT preinstall out`);
      }),
    );

    test(
      `it should refresh the resolution of ranges that are kept as they are`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `>=1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);
        await run(`set`, `resolution`, `no-deps@npm:>=1.0.0`, `npm:1.0.0`);

        await expect(source(`require('no-deps/package.json').version`)).resolves.toEqual(`1.0.0`);

        await run(`up`, `no-deps@>=1.0.0`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          dependencies: {
            [`no-deps`]: `>=1.0.0`,
          },
        });

        await expect(source(`require('no-deps/package.json').version`)).resolves.toEqual(`2.0.0`);
      }),
    );

    test(
      `it should upgrade aliased dependencies to the latest release of the package they point to`,
      makeTemporaryEnv({
        dependencies: {
          [`my-alias`]: `npm:no-deps@^1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);
        await run(`up`, `my-alias`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          dependencies: {
            [`my-alias`]: `npm:no-deps@^2.0.0`,
          },
        });

        await expect(source(`require('my-alias/package.json')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `2.0.0`,
        });
      }),
    );

    test(
      `it should upgrade each dependency within the protocol it's declared with`,
      makeTemporaryMonorepoEnv({
        workspaces: [`packages/*`],
      }, {
        [`packages/foo`]: {
          dependencies: {
            [`no-deps`]: `^1.0.0`,
          },
        },
        [`packages/bar`]: {
          dependencies: {
            [`no-deps`]: `npm:one-fixed-dep@^1.0.0`,
          },
        },
      }, async ({path, run, source}) => {
        await run(`install`);
        await run(`up`, `no-deps`);

        await expect(xfs.readJsonPromise(ppath.join(path, `packages/foo`, Filename.manifest))).resolves.toMatchObject({
          dependencies: {
            [`no-deps`]: `^2.0.0`,
          },
        });

        await expect(xfs.readJsonPromise(ppath.join(path, `packages/bar`, Filename.manifest))).resolves.toMatchObject({
          dependencies: {
            [`no-deps`]: `npm:one-fixed-dep@^2.0.0`,
          },
        });
      }),
    );

    test(
      `it should leave workspace ranges untouched`,
      makeTemporaryMonorepoEnv({
        workspaces: [`packages/*`],
      }, {
        [`packages/foo`]: {
          name: `foo`,
          version: `1.0.0`,
        },
        [`packages/bar`]: {
          name: `bar`,
          dependencies: {
            [`foo`]: `workspace:*`,
          },
        },
      }, async ({path, run, source}) => {
        await run(`install`);
        await run(`up`, `foo`);

        await expect(xfs.readJsonPromise(ppath.join(path, `packages/bar`, Filename.manifest))).resolves.toMatchObject({
          dependencies: {
            [`foo`]: `workspace:*`,
          },
        });
      }),
    );

    test(
      `it shouldn't look for git dependencies on the npm registry`,
      makeTemporaryEnv({
        dependencies: {
          [`has-prepack`]: tests.startPackageServer().then(url => `${url}/repositories/has-prepack.git`),
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const manifestBefore = await xfs.readFilePromise(ppath.join(path, Filename.manifest), `utf8`);

        await run(`up`, `has-prepack`);

        await expect(xfs.readFilePromise(ppath.join(path, Filename.manifest), `utf8`)).resolves.toEqual(manifestBefore);
      }),
    );
  });
});
