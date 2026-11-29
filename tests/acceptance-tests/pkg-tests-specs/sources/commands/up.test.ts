import {Filename, ppath, xfs} from '@yarnpkg/fslib';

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
      `it shouldn't modify any manifest when the install fails`,
      makeTemporaryMonorepoEnv({
        workspaces: [`packages/*`],
        dependencies: {
          [`no-deps`]: `^1.0.0`,
        },
      }, {
        [`packages/foo`]: {
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        },
        [`packages/bar`]: {
          devDependencies: {
            [`no-deps`]: `~1.0.0`,
          },
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const watchedPaths = [
          ppath.join(path, Filename.manifest),
          ppath.join(path, `packages/foo`, Filename.manifest),
          ppath.join(path, `packages/bar`, Filename.manifest),
          ppath.join(path, Filename.lockfile),
        ];

        const contentBefore = await Promise.all(watchedPaths.map(p => xfs.readFilePromise(p, `utf8`)));

        await expect(run(`up`, `no-deps@>=99.0.0`)).rejects.toThrow(/No candidates found/);

        await expect(Promise.all(watchedPaths.map(p => xfs.readFilePromise(p, `utf8`)))).resolves.toEqual(contentBefore);

        // The project must remain usable
        await run(`install`);
      }),
    );
  });
});
