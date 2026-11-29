import {Filename, ppath, xfs} from '@yarnpkg/fslib';
import {yarn}                 from 'pkg-tests-core';

describe(`Features`, () => {
  describe(`Workspace Profiles`, () => {
    test(
      `it should install devDependencies from a profile when a workspace extends it`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            extends: [`typescript`],
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            workspaceProfiles: {
              typescript: {
                devDependencies: {
                  [`no-deps`]: `1.0.0`,
                },
              },
            },
          });

          await run(`install`);

          // The devDependency from the profile should be available in the workspace
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should merge multiple profiles when a workspace extends them`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            extends: [`typescript`, `testing`],
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            workspaceProfiles: {
              typescript: {
                devDependencies: {
                  [`no-deps`]: `1.0.0`,
                },
              },
              testing: {
                devDependencies: {
                  [`one-fixed-dep`]: `1.0.0`,
                },
              },
            },
          });

          await run(`install`);

          // Both profiles' devDependencies should be available
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });

          await expect(
            source(`require('one-fixed-dep')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `one-fixed-dep`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should support profile inheritance (profiles extending other profiles)`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            extends: [`fullstack`],
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            workspaceProfiles: {
              typescript: {
                devDependencies: {
                  [`no-deps`]: `1.0.0`,
                },
              },
              testing: {
                devDependencies: {
                  [`one-fixed-dep`]: `1.0.0`,
                },
              },
              fullstack: {
                extends: [`typescript`, `testing`],
                devDependencies: {
                  [`one-range-dep`]: `1.0.0`,
                },
              },
            },
          });

          await run(`install`);

          // devDependencies from fullstack profile
          await expect(
            source(`require('one-range-dep')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `one-range-dep`,
            version: `1.0.0`,
          });

          // devDependencies inherited from typescript profile
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });

          // devDependencies inherited from testing profile
          await expect(
            source(`require('one-fixed-dep')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `one-fixed-dep`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should automatically include the default profile`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            // No explicit extends, but default profile should still apply
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            workspaceProfiles: {
              default: {
                devDependencies: {
                  [`no-deps`]: `1.0.0`,
                },
              },
            },
          });

          await run(`install`);

          // The devDependency from the default profile should be available
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should include default profile alongside explicit profiles`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            extends: [`typescript`],
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            workspaceProfiles: {
              default: {
                devDependencies: {
                  [`one-fixed-dep`]: `1.0.0`,
                },
              },
              typescript: {
                devDependencies: {
                  [`no-deps`]: `1.0.0`,
                },
              },
            },
          });

          await run(`install`);

          // devDependencies from explicit typescript profile
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });

          // devDependencies from implicit default profile
          await expect(
            source(`require('one-fixed-dep')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `one-fixed-dep`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should let workspace devDependencies take precedence over profiles`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            extends: [`typescript`],
            devDependencies: {
              [`no-deps`]: `2.0.0`, // Override the profile version
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            workspaceProfiles: {
              typescript: {
                devDependencies: {
                  [`no-deps`]: `1.0.0`,
                },
              },
            },
          });

          await run(`install`);

          // Workspace's own devDependency version should take precedence
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });
        },
      ),
    );

    test(
      `it should not apply profiles to regular dependencies`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            extends: [`typescript`],
            dependencies: {
              [`one-fixed-dep`]: `1.0.0`,
            },
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            workspaceProfiles: {
              typescript: {
                devDependencies: {
                  [`no-deps`]: `1.0.0`,
                },
              },
            },
          });

          await run(`install`);

          // Regular dependency should work
          await expect(
            source(`require('one-fixed-dep')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `one-fixed-dep`,
            version: `1.0.0`,
          });

          // devDependency from profile should also work
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should apply profiles independently to multiple workspaces`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            extends: [`typescript`],
          },
          [`packages/workspace-b`]: {
            name: `workspace-b`,
            version: `1.0.0`,
            extends: [`testing`],
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            workspaceProfiles: {
              typescript: {
                devDependencies: {
                  [`no-deps`]: `1.0.0`,
                },
              },
              testing: {
                devDependencies: {
                  [`one-fixed-dep`]: `1.0.0`,
                },
              },
            },
          });

          await run(`install`);

          // workspace-a should have typescript profile's devDependencies
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.0.0`,
          });

          // workspace-b should have testing profile's devDependencies
          await expect(
            source(`require('one-fixed-dep')`, {cwd: `${path}/packages/workspace-b`}),
          ).resolves.toMatchObject({
            name: `one-fixed-dep`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should resolve later profiles over earlier ones when they define the same dependency`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            extends: [`first`, `second`],
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            workspaceProfiles: {
              first: {
                devDependencies: {
                  [`no-deps`]: `1.0.0`,
                },
              },
              second: {
                devDependencies: {
                  [`no-deps`]: `2.0.0`,
                },
              },
            },
          });

          await run(`install`);

          // The second profile's version should take precedence
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });
        },
      ),
    );

    test(
      `it should work with version ranges in profiles`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/workspace-a`]: {
            name: `workspace-a`,
            version: `1.0.0`,
            extends: [`typescript`],
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            workspaceProfiles: {
              typescript: {
                devDependencies: {
                  [`no-deps`]: `^1.0.0`,
                },
              },
            },
          });

          await run(`install`);

          // Should resolve to the highest compatible version
          await expect(
            source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
          ).resolves.toMatchObject({
            name: `no-deps`,
            version: `1.1.0`,
          });
        },
      ),
    );

    describe(`yarn up`, () => {
      test(
        `it should upgrade the dependencies provided by a profile`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              extends: [`testing`],
            },
          },
          async ({path, run, source}) => {
            await xfs.writeFilePromise(ppath.join(path, Filename.rc), [
              `# The profiles used by our workspaces`,
              `workspaceProfiles:`,
              `  testing:`,
              `    devDependencies:`,
              `      # Our test runner`,
              `      no-deps: ^1.0.0`,
              `      one-fixed-dep: 1.0.0`,
              ``,
            ].join(`\n`));

            await run(`install`);
            await run(`up`, `no-deps`);

            await expect(xfs.readFilePromise(ppath.join(path, Filename.rc), `utf8`)).resolves.toEqual([
              `# The profiles used by our workspaces`,
              `workspaceProfiles:`,
              `  testing:`,
              `    devDependencies:`,
              `      # Our test runner`,
              `      no-deps: ^2.0.0`,
              `      one-fixed-dep: 1.0.0`,
              ``,
            ].join(`\n`));

            await expect(
              source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
            ).resolves.toMatchObject({
              name: `no-deps`,
              version: `2.0.0`,
            });
          },
        ),
      );

      test(
        `it should upgrade both the profile and the workspaces declaring the dependency themselves`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              extends: [`testing`],
            },
            [`packages/workspace-b`]: {
              name: `workspace-b`,
              version: `1.0.0`,
              extends: [`testing`],
              devDependencies: {
                [`no-deps`]: `1.0.0`,
              },
            },
          },
          async ({path, run, source}) => {
            await xfs.writeFilePromise(ppath.join(path, Filename.rc), [
              `workspaceProfiles:`,
              `  testing:`,
              `    devDependencies:`,
              `      no-deps: 1.1.0`,
              ``,
            ].join(`\n`));

            await run(`install`);
            await run(`up`, `no-deps`);

            await expect(yarn.readConfiguration(path)).resolves.toEqual({
              workspaceProfiles: {
                testing: {
                  devDependencies: {
                    [`no-deps`]: `^2.0.0`,
                  },
                },
              },
            });

            await expect(yarn.readManifest(ppath.join(path, `packages/workspace-b`))).resolves.toMatchObject({
              devDependencies: {
                [`no-deps`]: `^2.0.0`,
              },
            });

            for (const workspace of [`workspace-a`, `workspace-b`]) {
              await expect(
                source(`require('no-deps')`, {cwd: `${path}/packages/${workspace}`}),
              ).resolves.toMatchObject({
                name: `no-deps`,
                version: `2.0.0`,
              });
            }
          },
        ),
      );

      test(
        `it should upgrade every profile declaring a dependency matched by a pattern`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              extends: [`typescript`],
            },
          },
          async ({path, run, source}) => {
            await xfs.writeFilePromise(ppath.join(path, Filename.rc), [
              `workspaceProfiles:`,
              `  default:`,
              `    devDependencies:`,
              `      "@types/is-number": 1.0.0`,
              `  typescript:`,
              `    devDependencies:`,
              `      "@types/no-deps": 1.0.0`,
              `      no-deps: 1.0.0`,
              ``,
            ].join(`\n`));

            await run(`install`);
            await run(`up`, `@types/*@>=2.0.0`);

            await expect(yarn.readConfiguration(path)).resolves.toEqual({
              workspaceProfiles: {
                default: {
                  devDependencies: {
                    [`@types/is-number`]: `>=2.0.0`,
                  },
                },
                typescript: {
                  devDependencies: {
                    [`@types/no-deps`]: `>=2.0.0`,
                    [`no-deps`]: `1.0.0`,
                  },
                },
              },
            });

            await expect(
              source(`require('@types/no-deps/package.json').version`, {cwd: `${path}/packages/workspace-a`}),
            ).resolves.toEqual(`2.0.0`);
          },
        ),
      );

      test(
        `it should upgrade a dependency that one workspace gets from a profile and another declares itself`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              extends: [`testing`],
            },
            [`packages/workspace-b`]: {
              name: `workspace-b`,
              version: `1.0.0`,
              dependencies: {
                [`no-deps`]: `~1.0.0`,
              },
            },
          },
          async ({path, run, source}) => {
            await xfs.writeFilePromise(ppath.join(path, Filename.rc), [
              `workspaceProfiles:`,
              `  testing:`,
              `    devDependencies:`,
              `      no-deps: 1.0.0`,
              ``,
            ].join(`\n`));

            await run(`install`);
            await run(`up`, `no-*`);

            await expect(yarn.readConfiguration(path)).resolves.toEqual({
              workspaceProfiles: {
                testing: {
                  devDependencies: {
                    [`no-deps`]: `^2.0.0`,
                  },
                },
              },
            });

            await expect(yarn.readManifest(ppath.join(path, `packages/workspace-b`))).resolves.toMatchObject({
              dependencies: {
                [`no-deps`]: `^2.0.0`,
              },
            });

            for (const workspace of [`workspace-a`, `workspace-b`]) {
              await expect(
                source(`require('no-deps')`, {cwd: `${path}/packages/${workspace}`}),
              ).resolves.toMatchObject({
                name: `no-deps`,
                version: `2.0.0`,
              });
            }
          },
        ),
      );

      test(
        `it should keep the patch of a patched dependency provided by a profile`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              extends: [`testing`],
            },
          },
          async ({path, run, source}) => {
            await xfs.mkdirPromise(ppath.join(path, `patches`));
            await xfs.writeFilePromise(ppath.join(path, `patches/no-deps.patch`), [
              `diff --git a/index.js b/index.js`,
              `--- a/index.js`,
              `+++ b/index.js`,
              `@@ -1,5 +1,7 @@`,
              ` module.exports = require(\`./package.json\`);`,
              ` `,
              `+module.exports.hello = \`world\`;`,
              `+`,
              ` for (const key of [\`dependencies\`, \`devDependencies\`, \`peerDependencies\`]) {`,
              `   for (const dep of Object.keys(module.exports[key] || {})) {`,
              `     module.exports[key][dep] = require(dep);`,
              ``,
            ].join(`\n`));

            await xfs.writeFilePromise(ppath.join(path, Filename.rc), [
              `workspaceProfiles:`,
              `  testing:`,
              `    devDependencies:`,
              `      no-deps: patch:no-deps@^1.0.0#~/patches/no-deps.patch`,
              ``,
            ].join(`\n`));

            await run(`install`);

            await expect(
              source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
            ).resolves.toMatchObject({
              version: `1.1.0`,
              hello: `world`,
            });

            await run(`up`, `no-deps`);

            await expect(yarn.readConfiguration(path)).resolves.toEqual({
              workspaceProfiles: {
                testing: {
                  devDependencies: {
                    [`no-deps`]: `patch:no-deps%40%5E2.0.0#~/patches/no-deps.patch`,
                  },
                },
              },
            });

            await expect(
              source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
            ).resolves.toMatchObject({
              version: `2.0.0`,
              hello: `world`,
            });
          },
        ),
      );

      test(
        `it should upgrade the aliases provided by a profile within the package they point to`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              extends: [`testing`],
            },
          },
          async ({path, run, source}) => {
            await xfs.writeFilePromise(ppath.join(path, Filename.rc), [
              `workspaceProfiles:`,
              `  testing:`,
              `    devDependencies:`,
              `      my-alias: npm:no-deps@^1.0.0`,
              ``,
            ].join(`\n`));

            await run(`install`);
            await run(`up`, `my-alias`);

            await expect(yarn.readConfiguration(path)).resolves.toEqual({
              workspaceProfiles: {
                testing: {
                  devDependencies: {
                    [`my-alias`]: `npm:no-deps@^2.0.0`,
                  },
                },
              },
            });

            await expect(
              source(`require('my-alias')`, {cwd: `${path}/packages/workspace-a`}),
            ).resolves.toMatchObject({
              name: `no-deps`,
              version: `2.0.0`,
            });
          },
        ),
      );

      test(
        `it shouldn't modify the configuration file when the install fails`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              extends: [`testing`],
            },
            [`packages/workspace-b`]: {
              name: `workspace-b`,
              version: `1.0.0`,
              dependencies: {
                [`no-deps`]: `1.0.0`,
              },
            },
          },
          async ({path, run, source}) => {
            await xfs.writeFilePromise(ppath.join(path, Filename.rc), [
              `workspaceProfiles:`,
              `  testing:`,
              `    devDependencies:`,
              `      no-deps: 1.0.0`,
              ``,
            ].join(`\n`));

            await run(`install`);

            const watchedPaths = [
              ppath.join(path, Filename.rc),
              ppath.join(path, `packages/workspace-b`, Filename.manifest),
              ppath.join(path, Filename.lockfile),
            ];

            const contentBefore = await Promise.all(watchedPaths.map(p => xfs.readFilePromise(p, `utf8`)));

            await expect(run(`up`, `no-deps@>=99.0.0`)).rejects.toThrow(/No candidates found/);

            await expect(Promise.all(watchedPaths.map(p => xfs.readFilePromise(p, `utf8`)))).resolves.toEqual(contentBefore);

            // The project must remain usable
            await run(`install`);
          },
        ),
      );
    });
  });
});
