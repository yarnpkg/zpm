import {xfs}             from '@yarnpkg/fslib';
import {fs, tests, yarn} from 'pkg-tests-core';

const {writeFile} = fs;
const {setPackageWhitelist, startPackageServer, validLogins} = tests;

describe(`Commands`, () => {
  describe(`dlx`, () => {
    test(
      `it should run the specified binary`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await expect(run(`dlx`, `-q`, `has-bin-entries`)).resolves.toMatchObject({
          stdout: ``,
        });
      }),
    );

    test(
      `it should forward the arguments to the binary`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await expect(run(`dlx`, `-q`, `has-bin-entries`, `--foo`, `hello`, `world`)).resolves.toMatchObject({
          stdout: `--foo\nhello\nworld\n`,
        });
      }),
    );

    test(
      `it should return the exit code from the binary`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await expect(run(`dlx`, `-q`, `-p`, `has-bin-entries`, `has-bin-entries-with-exit-code`, `42`)).rejects.toMatchObject({
          code: 42,
        });
      }),
    );

    test(
      `it should support running different binaries than the default one`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await expect(run(`dlx`, `-q`, `-p`, `has-bin-entries`, `has-bin-entries-with-relative-require`)).resolves.toMatchObject({
          // Note: must be updated if you add further versions of "has-bin-entries", since it will always use the latest unless specified otherwise
          stdout: `2.0.0\n`,
        });
      }),
    );

    test(
      `it should support running arbitrary versions`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await expect(run(`dlx`, `-q`, `-p`, `has-bin-entries@1.0.0`, `has-bin-entries-with-relative-require`)).resolves.toMatchObject({
          stdout: `1.0.0\n`,
        });
      }),
    );

    test(
      `it should always update the binary between two calls`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await setPackageWhitelist(new Map([[`has-bin-entries`, new Set([`1.0.0`])]]), async () => {
          await expect(run(`dlx`, `-q`, `-p`, `has-bin-entries`, `has-bin-entries-with-relative-require`)).resolves.toMatchObject({
            stdout: `1.0.0\n`,
          });
        });
        await setPackageWhitelist(new Map([[`has-bin-entries`, new Set([`1.0.0`, `2.0.0`])]]), async () => {
          await expect(run(`dlx`, `-q`, `-p`, `has-bin-entries`, `has-bin-entries-with-relative-require`)).resolves.toMatchObject({
            stdout: `2.0.0\n`,
          });
        });
      }),
    );

    test(
      `it should respect locally configured registry scopes`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        const url = await startPackageServer();

        await writeFile(`${path}/.yarnrc.yml`, [
          `npmScopes:`,
          `  private:`,
          `    npmRegistryServer: "${url}"`,
          `    npmAuthToken: ${validLogins.fooUser.npmAuthToken}`,
        ].join(`\n`));

        await expect(run(`dlx`, `-q`, `@private/has-bin-entry`)).resolves.toMatchObject({
          stdout: `1.0.0\n`,
        });
      }),
    );

    test(
      `it should use the exact tag specified`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await expect(run(`dlx`, `-q`, `has-bin-entries-tags@rc`)).resolves.toMatchObject({
          stdout: `1.0.0\n`,
        });
      }),
    );

    test(
      `it should skip the caller's constraints for temporary installs with auto-dedupe enabled while checking normal installs`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await yarn.writeConfiguration(path, {
          enableConstraintsChecks: true,
          enableAutoDedupe: true,
        });

        await writeFile(`${path}/yarn.config.cjs`, [
          `exports.constraints = ({ Yarn }) => {`,
          `  for (const workspace of Yarn.workspaces()) {`,
          `    workspace.set('foo', 'bar');`,
          `  }`,
          `};`,
        ].join(`\n`));

        await expect(run(`dlx`, `has-bin-entries`)).resolves.toBeDefined();

        await expect(run(`install`)).rejects.toThrow(/Constraint check failed; run yarn constraints for more details/);
      }),
    );

    test(
      `it shouldn't warn on unused package extensions in projects created by dlx (dependencies)`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`various-requires`]: `1.0.0`,
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            packageExtensions: {
              [`various-requires@*`]: {
                dependencies: {
                  [`no-deps`]: `1.0.0`,
                },
              },
            },
          });

          await expect(run(`dlx`, `has-bin-entries`)).resolves.toMatchObject({
            stdout: expect.not.stringContaining(`No matching package in the dependency tree`),
          });
        },
      ),
    );

    test(
      `it shouldn't warn on unused package extensions in projects created by dlx (peerDependencies)`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`no-deps`]: `2.0.0`,
            [`various-requires`]: `1.0.0`,
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            packageExtensions: {
              [`various-requires@*`]: {
                peerDependencies: {
                  [`no-deps`]: `*`,
                },
              },
            },
          });

          await expect(run(`dlx`, `has-bin-entries`)).resolves.toMatchObject({
            stdout: expect.not.stringContaining(`No matching package in the dependency tree`),
          });
        },
      ),
    );

    test(
      `it shouldn't warn on unused package extensions in projects created by dlx (peerDependenciesMeta)`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`optional-peer-deps`]: `1.0.0`,
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            packageExtensions: {
              [`optional-peer-deps@*`]: {
                peerDependenciesMeta: {
                  [`no-deps`]: {
                    optional: true,
                  },
                },
              },
            },
          });

          await expect(run(`dlx`, `has-bin-entries`)).resolves.toMatchObject({
            stdout: expect.not.stringContaining(`No matching package in the dependency tree`),
          });
        },
      ),
    );

    test(
      `it should work on CI even though immutable installs are enabled by default`,
      makeTemporaryEnv({}, async ({run}) => {
        await expect(run(`dlx`, `-q`, `has-bin-entries`, `--foo`, {
          env: {
            CI: `true`,
          },
        })).resolves.toMatchObject({
          stdout: `--foo\n`,
        });
      }),
    );
  });
});
