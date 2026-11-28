import {Filename, ppath, PortablePath, xfs} from '@yarnpkg/fslib';
import {yarn}                               from 'pkg-tests-core';

describe(`Features`, () => {
  describe(`Node.js Versioning`, () => {
    test(
      `it should make the managed Node.js available through yarn node`,
      makeTemporaryEnv({
        dependencies: {
          [`@yarnpkg/node`]: `builtin:^22.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, {
          env: {
            YARN_CPU_OVERRIDE: `x64`,
            YARN_OS_OVERRIDE: `linux`,
            YARN_LIBC_OVERRIDE: `glibc`,
          },
        });

        const {stdout} = await run(`node`, `--version`);
        expect(stdout.trim()).toMatch(/^node-v22.0.0-linux-x64$/);
      }),
    );

    test(
      `it should make the managed Node.js available through yarn exec`,
      makeTemporaryEnv({
        dependencies: {
          [`@yarnpkg/node`]: `builtin:^22.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, {
          env: {
            YARN_CPU_OVERRIDE: `x64`,
            YARN_OS_OVERRIDE: `linux`,
            YARN_LIBC_OVERRIDE: `glibc`,
          },
        });

        const {stdout} = await run(`exec`, `node`, `--version`);
        expect(stdout.trim()).toMatch(/^node-v22.0.0-linux-x64$/);
      }),
    );

    test(
      `it should run scripts with the managed Node.js version`,
      makeTemporaryEnv({
        dependencies: {
          [`@yarnpkg/node`]: `builtin:^22.0.0`,
        },
        scripts: {
          [`check-version`]: `node --version`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, {
          env: {
            YARN_CPU_OVERRIDE: `x64`,
            YARN_OS_OVERRIDE: `linux`,
            YARN_LIBC_OVERRIDE: `glibc`,
          },
        });

        const {stdout} = await run(`check-version`);
        expect(stdout.trim()).toMatch(/^node-v22.0.0-linux-x64$/);
      }),
    );

    test(
      `it should run the constraints with the managed Node.js version`,
      makeTemporaryEnv({
        dependencies: {
          [`@yarnpkg/node`]: `builtin:^22.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, {
          env: {
            YARN_CPU_OVERRIDE: `x64`,
            YARN_OS_OVERRIDE: `linux`,
            YARN_LIBC_OVERRIDE: `glibc`,
          },
        });

        await xfs.writeFilePromise(ppath.join(path, `yarn.config.cjs`), `
          exports.constraints = () => {};
        `);

        // The Node.js builds served by the test registry only print their
        // name, so the command can't complete; what matters is which binary
        // it attempted to run the constraints with.
        await expect(run(`constraints`)).rejects.toMatchObject({
          stdout: expect.stringContaining(`node-v22.0.0-linux-x64`),
        });
      }),
    );

    describe(`musl systems`, () => {
      const muslSystem = {
        YARN_CPU_OVERRIDE: `x64`,
        YARN_OS_OVERRIDE: `linux`,
        YARN_LIBC_OVERRIDE: `musl`,
      };

      const glibcSystem = {
        ...muslSystem,
        YARN_LIBC_OVERRIDE: `glibc`,
      };

      test(
        `it should install the musl build on musl systems`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^21.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`, {env: muslSystem});

          const {stdout} = await run(`node`, `--version`, {env: muslSystem});
          expect(stdout.trim()).toEqual(`node-v21.0.0-linux-x64-musl`);

          const allCachedFiles = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
          const nodeFiles = allCachedFiles.sort().filter(file => file.startsWith(`@yarnpkg-node-`));

          expect(nodeFiles).toEqual([
            expect.stringMatching(/@yarnpkg-node-linux-x64-musl-builtin-21\.0\.0-/),
          ]);
        }),
      );

      test(
        `it should install the official build on glibc systems`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^21.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`, {env: glibcSystem});

          const {stdout} = await run(`node`, `--version`, {env: glibcSystem});
          expect(stdout.trim()).toEqual(`node-v21.0.0-linux-x64`);
        }),
      );

      test(
        `it should only pick releases that have been built for musl when resolving on a musl system`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:>=20.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`, {env: muslSystem});

          // 22.0.0 exists, but hasn't been built for musl systems yet
          const {stdout} = await run(`node`, `--version`, {env: muslSystem});
          expect(stdout.trim()).toEqual(`node-v21.0.0-linux-x64-musl`);
        }),
      );

      test(
        `it should pick the latest release when resolving on a glibc system`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:>=20.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`, {env: glibcSystem});

          const {stdout} = await run(`node`, `--version`, {env: glibcSystem});
          expect(stdout.trim()).toEqual(`node-v22.0.0-linux-x64`);
        }),
      );

      test(
        `it should produce the same lockfile on glibc and musl systems`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^21.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`, {env: muslSystem});

          const lockfilePath = ppath.join(path, Filename.lockfile);
          const lockfileMusl = await xfs.readFilePromise(lockfilePath, `utf8`);

          expect(lockfileMusl).toContain(`@yarnpkg/node-linux-x64@builtin:21.0.0`);
          expect(lockfileMusl).toContain(`@yarnpkg/node-linux-x64-musl@builtin:21.0.0`);
          expect(lockfileMusl).toContain(`@yarnpkg/node-linux-arm64-musl@builtin:21.0.0`);

          await xfs.removePromise(lockfilePath);
          await run(`install`, {env: glibcSystem});

          const lockfileGlibc = await xfs.readFilePromise(lockfilePath, `utf8`);

          expect(lockfileGlibc).toEqual(lockfileMusl);
        }),
      );

      test(
        `it should let a musl system install a release locked on a glibc one`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^21.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`, {env: glibcSystem});

          const lockfilePath = ppath.join(path, Filename.lockfile);
          const lockfile = await xfs.readFilePromise(lockfilePath, `utf8`);

          await run(`install`, {env: muslSystem});

          const {stdout} = await run(`node`, `--version`, {env: muslSystem});
          expect(stdout.trim()).toEqual(`node-v21.0.0-linux-x64-musl`);

          await expect(xfs.readFilePromise(lockfilePath, `utf8`)).resolves.toEqual(lockfile);
        }),
      );

      test(
        `it should explain why a release locked on a glibc system can't be installed when it hasn't been built for musl`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^22.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`, {env: glibcSystem});

          await expect(run(`install`, {env: muslSystem})).rejects.toMatchObject({
            stdout: expect.stringContaining(`Node.js 22.0.0 isn't available for linux-x64-musl`),
          });
        }),
      );

      test(
        `it should fetch the builds of both libc when supportedArchitectures asks for them`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^21.0.0`,
          },
        }, async ({path, run, source}) => {
          await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
            supportedArchitectures: {
              os: [`linux`],
              cpu: [`x64`],
              libc: [`glibc`, `musl`],
            },
          });

          await run(`install`, {env: glibcSystem});

          const allCachedFiles = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
          const nodeFiles = allCachedFiles.sort().filter(file => file.startsWith(`@yarnpkg-node-`));

          expect(nodeFiles).toEqual([
            expect.stringMatching(/@yarnpkg-node-linux-x64-builtin-21\.0\.0-/),
            expect.stringMatching(/@yarnpkg-node-linux-x64-musl-builtin-21\.0\.0-/),
          ]);
        }),
      );
    });

    describe(`Monorepo support`, () => {
      test(
        `it should allow declaring @yarnpkg/node in a workspace profile`,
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
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              workspaceProfiles: {
                default: {
                  devDependencies: {
                    [`@yarnpkg/node`]: `builtin:^22.0.0`,
                  },
                },
              },
            });

            await run(`install`, {
              env: {
                YARN_CPU_OVERRIDE: `x64`,
                YARN_OS_OVERRIDE: `linux`,
                YARN_LIBC_OVERRIDE: `glibc`,
              },
            });

            // Should be able to use the managed Node.js from the workspace
            const {stdout} = await run(`node`, `--version`, {cwd: `${path}/packages/workspace-a` as PortablePath});
            expect(stdout.trim()).toMatch(/^node-v22.0.0-linux-x64$/);
          },
        ),
      );
    });

    describe(`Different versions`, () => {
      test(
        `it should support Node.js 20.x`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^20.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`, {
            env: {
              YARN_CPU_OVERRIDE: `x64`,
              YARN_OS_OVERRIDE: `linux`,
              YARN_LIBC_OVERRIDE: `glibc`,
            },
          });

          const {stdout} = await run(`node`, `--version`);
          expect(stdout.trim()).toMatch(/^node-v20.0.0-linux-x64$/);
        }),
      );

      test(
        `it should support Node.js 22.x`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^22.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`, {
            env: {
              YARN_CPU_OVERRIDE: `x64`,
              YARN_OS_OVERRIDE: `linux`,
              YARN_LIBC_OVERRIDE: `glibc`,
            },
          });

          const {stdout} = await run(`node`, `--version`);
          expect(stdout.trim()).toMatch(/^node-v22.0.0-linux-x64$/);
        }),
      );
    });

    describe(`Platform support`, () => {
      test(
        `it should by default only fetch the @yarnpkg/node package for the current platform`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^22.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`, {
            env: {
              YARN_CPU_OVERRIDE: `x64`,
              YARN_OS_OVERRIDE: `linux`,
              YARN_LIBC_OVERRIDE: `glibc`,
            },
          });

          const allCachedFiles = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
          const nodeFiles = allCachedFiles.sort().filter(file => file.startsWith(`@yarnpkg-node-`));

          expect(nodeFiles).toEqual([
            expect.stringMatching(/@yarnpkg-node-linux-x64-builtin-22\.0\.0-/),
          ]);
        }),
      );

      test(
        `it should fetch @yarnpkg/node packages for multiple platforms when supportedArchitectures is configured`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^22.0.0`,
          },
        }, async ({path, run, source}) => {
          await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
            supportedArchitectures: {
              os: [`linux`, `darwin`],
              cpu: [`x64`],
            },
          });

          await run(`install`, {
            env: {
              YARN_CPU_OVERRIDE: `x64`,
              YARN_OS_OVERRIDE: `linux`,
              YARN_LIBC_OVERRIDE: `glibc`,
            },
          });

          const allCachedFiles = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
          const nodeFiles = allCachedFiles.sort().filter(file => file.startsWith(`@yarnpkg-node-`));

          expect(nodeFiles).toEqual([
            expect.stringMatching(/@yarnpkg-node-darwin-x64-builtin-22\.0\.0-/),
            expect.stringMatching(/@yarnpkg-node-linux-x64-builtin-22\.0\.0-/),
          ]);
        }),
      );

      test(
        `it should produce a stable lockfile regardless of the current platform`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^22.0.0`,
          },
        }, async ({path, run, source}) => {
          await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
            supportedArchitectures: {
              os: [`linux`, `darwin`],
              cpu: [`x64`],
            },
          });

          await run(`install`, {
            env: {
              YARN_CPU_OVERRIDE: `x64`,
              YARN_OS_OVERRIDE: `linux`,
              YARN_LIBC_OVERRIDE: `glibc`,
            },
          });

          const lockfileLinux = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);

          await run(`install`, {
            env: {
              YARN_CPU_OVERRIDE: `x64`,
              YARN_OS_OVERRIDE: `darwin`,
            },
          });

          const lockfileDarwin = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);

          expect(lockfileDarwin).toEqual(lockfileLinux);
        }),
      );

      test(
        `it should resolve platform-specific packages for arm64 and x64 when both are configured`,
        makeTemporaryEnv({
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^22.0.0`,
          },
        }, async ({path, run, source}) => {
          await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
            supportedArchitectures: {
              os: [`linux`],
              cpu: [`x64`, `arm64`],
            },
          });

          await run(`install`, {
            env: {
              YARN_CPU_OVERRIDE: `x64`,
              YARN_OS_OVERRIDE: `linux`,
              YARN_LIBC_OVERRIDE: `glibc`,
            },
          });

          const allCachedFiles = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
          const nodeFiles = allCachedFiles.sort().filter(file => file.startsWith(`@yarnpkg-node-`));

          expect(nodeFiles).toEqual([
            expect.stringMatching(/@yarnpkg-node-linux-arm64-builtin-22\.0\.0-/),
            expect.stringMatching(/@yarnpkg-node-linux-x64-builtin-22\.0\.0-/),
          ]);
        }),
      );
    });
  });
});
