import {PortablePath} from '@yarnpkg/fslib';
import {yarn}         from 'pkg-tests-core';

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

    describe(`precedence between the definitions of a same dependency`, () => {
      type Profiles = Record<string, {extends?: Array<string>, version?: string}>;

      // Each scenario gives the profiles the workspace extends, the profiles
      // of the project (with the version of no-deps they define, if any), and
      // the version the workspace is expected to get.
      const scenarios: Array<[string, {extends?: Array<string>, version?: string}, Profiles, string]> = [
        [
          `the workspace's own devDependencies win over every profile`,
          {extends: [`named`], version: `2.0.0`},
          {default: {version: `1.0.0`}, named: {version: `1.1.0`}},
          `2.0.0`,
        ],
        [
          `a profile wins over the ones listed before it`,
          {extends: [`first`, `second`]},
          {first: {version: `1.0.0`}, second: {version: `2.0.0`}},
          `2.0.0`,
        ],
        [
          `a profile wins over the profiles it extends`,
          {extends: [`child`]},
          {parent: {version: `1.0.0`}, child: {extends: [`parent`], version: `2.0.0`}},
          `2.0.0`,
        ],
        [
          `a profile wins over the ones listed before it in the profile that extends them`,
          {extends: [`combined`]},
          {first: {version: `1.0.0`}, second: {version: `2.0.0`}, combined: {extends: [`first`, `second`]}},
          `2.0.0`,
        ],
        [
          `a profile the workspace lists wins over what a profile listed after it inherits`,
          {extends: [`other`, `child`]},
          {parent: {version: `1.0.0`}, child: {extends: [`parent`]}, other: {version: `2.0.0`}},
          `2.0.0`,
        ],
        [
          `a profile the workspace lists wins over what a profile listed before it inherits`,
          {extends: [`child`, `other`]},
          {parent: {version: `1.0.0`}, child: {extends: [`parent`]}, other: {version: `2.0.0`}},
          `2.0.0`,
        ],
        [
          `a profile the workspace lists wins over the default profile`,
          {extends: [`named`]},
          {default: {version: `1.0.0`}, named: {version: `2.0.0`}},
          `2.0.0`,
        ],
        [
          `a profile the workspace inherits wins over the default profile`,
          {extends: [`child`]},
          {default: {version: `1.0.0`}, parent: {version: `2.0.0`}, child: {extends: [`parent`]}},
          `2.0.0`,
        ],
        [
          `the default profile stays the fallback when a profile listed later extends it`,
          {extends: [`other`, `named`]},
          {default: {version: `1.0.0`}, other: {version: `2.0.0`}, named: {extends: [`default`]}},
          `2.0.0`,
        ],
        [
          `the default profile stays the fallback when the workspace lists it last`,
          {extends: [`named`, `default`]},
          {default: {version: `1.0.0`}, named: {version: `2.0.0`}},
          `2.0.0`,
        ],
        [
          `the default profile wins over the profiles it extends`,
          {},
          {base: {version: `1.0.0`}, default: {extends: [`base`], version: `2.0.0`}},
          `2.0.0`,
        ],
        [
          `the default profile applies when nothing else defines the dependency`,
          {extends: [`named`]},
          {default: {version: `2.0.0`}, named: {}},
          `2.0.0`,
        ],
      ];

      for (const [title, workspace, profiles, expectedVersion] of scenarios) {
        test(
          title,
          makeTemporaryMonorepoEnv(
            {
              workspaces: [`packages/*`],
            },
            {
              [`packages/workspace-a`]: {
                name: `workspace-a`,
                version: `1.0.0`,
                extends: workspace.extends,
                devDependencies: typeof workspace.version !== `undefined`
                  ? {[`no-deps`]: workspace.version}
                  : undefined,
              },
            },
            async ({path, run, source}) => {
              await yarn.writeConfiguration(path, {
                workspaceProfiles: Object.fromEntries(Object.entries(profiles).map(([name, profile]) => [name, {
                  extends: profile.extends,
                  devDependencies: typeof profile.version !== `undefined`
                    ? {[`no-deps`]: profile.version}
                    : undefined,
                }])),
              });

              await run(`install`);

              await expect(
                source(`require('no-deps')`, {cwd: `${path}/packages/workspace-a`}),
              ).resolves.toMatchObject({
                name: `no-deps`,
                version: expectedVersion,
              });
            },
          ),
        );
      }

      test(
        `a profile can override the Node.js version of the default profile for the workspaces that extend it`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
          },
          {
            [`packages/workspace-a`]: {
              name: `workspace-a`,
              version: `1.0.0`,
              extends: [`legacy`],
            },
            [`packages/workspace-b`]: {
              name: `workspace-b`,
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
                legacy: {
                  devDependencies: {
                    [`@yarnpkg/node`]: `builtin:^20.0.0`,
                  },
                },
              },
            });

            // The mock registry only serves Node.js for this system
            const env = {
              YARN_CPU_OVERRIDE: `x64`,
              YARN_OS_OVERRIDE: `linux`,
            };

            await run(`install`, {env});

            await expect(run(`node`, `--version`, {cwd: `${path}/packages/workspace-a` as PortablePath, env})).resolves.toMatchObject({
              stdout: `node-v20.0.0-linux-x64\n`,
            });

            await expect(run(`node`, `--version`, {cwd: `${path}/packages/workspace-b` as PortablePath, env})).resolves.toMatchObject({
              stdout: `node-v22.0.0-linux-x64\n`,
            });
          },
        ),
      );
    });
  });
});
