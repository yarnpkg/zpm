import {Filename, ppath, xfs} from '@yarnpkg/fslib';

const NO_DEPS_PATCH = `diff --git a/index.js b/index.js
index bb9c6f687..5b141d3df 100644
--- a/index.js
+++ b/index.js
@@ -1,5 +1,7 @@
 module.exports = require(\`./package.json\`);

+module.exports.hello = \`world\`;
+
 for (const key of [\`dependencies\`, \`devDependencies\`, \`peerDependencies\`]) {
   for (const dep of Object.keys(module.exports[key] || {})) {
     module.exports[key][dep] = require(dep);
`;

// Only applies to the 1.x releases
const NO_DEPS_V1_PATCH = `diff --git a/package.json b/package.json
--- a/package.json
+++ b/package.json
@@ -1,4 +1,5 @@
 {
     "name": "no-deps",
-    "version": "1.0.0"
+    "version": "1.0.0",
+    "hello": "world"
 }
`;

const PATCH_NAME = `my-patch.patch` as Filename;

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
      `it should keep the patch of a patched dependency`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `patch:no-deps@^1.0.0#${PATCH_NAME}`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeFilePromise(ppath.join(path, PATCH_NAME), NO_DEPS_PATCH);

        await run(`install`);
        await run(`up`, `no-deps`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          dependencies: {
            [`no-deps`]: `patch:no-deps%40%5E2.0.0#${PATCH_NAME}`,
          },
        });

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          version: `2.0.0`,
          hello: `world`,
        });
      }),
    );

    test(
      `it should keep the patch of a patched dependency (explicit range)`,
      makeTemporaryEnv({
        devDependencies: {
          [`no-deps`]: `patch:no-deps@1.0.0#~/patches/${PATCH_NAME}`,
        },
      }, async ({path, run, source}) => {
        await xfs.mkdirPromise(ppath.join(path, `patches`));
        await xfs.writeFilePromise(ppath.join(path, `patches`, PATCH_NAME), NO_DEPS_PATCH);

        await run(`install`);
        await run(`up`, `no-deps@~1.1.0`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          devDependencies: {
            [`no-deps`]: `patch:no-deps%40~1.1.0#~/patches/${PATCH_NAME}`,
          },
        });

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          version: `1.1.0`,
          hello: `world`,
        });
      }),
    );

    test(
      `it should refresh the resolution of a patched dependency whose range doesn't change`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `patch:no-deps@^1.0.0#${PATCH_NAME}`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeFilePromise(ppath.join(path, PATCH_NAME), NO_DEPS_PATCH);

        await run(`install`);
        await run(`set`, `resolution`, `no-deps@npm:^1.0.0`, `npm:1.0.0`);

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          version: `1.0.0`,
          hello: `world`,
        });

        await run(`up`, `no-deps@^1.0.0`);

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          version: `1.1.0`,
          hello: `world`,
        });
      }),
    );

    test(
      `it should only keep the patch of the workspaces that have one`,
      makeTemporaryMonorepoEnv({
        workspaces: [`packages/*`],
      }, {
        [`packages/patched`]: {
          dependencies: {
            [`no-deps`]: `patch:no-deps@^1.0.0#${PATCH_NAME}`,
          },
        },
        [`packages/regular`]: {
          dependencies: {
            [`no-deps`]: `^1.0.0`,
          },
        },
      }, async ({path, run, source}) => {
        await xfs.writeFilePromise(ppath.join(path, `packages/patched`, PATCH_NAME), NO_DEPS_PATCH);

        await run(`install`);
        await run(`up`, `no-deps`);

        await expect(xfs.readJsonPromise(ppath.join(path, `packages/patched`, Filename.manifest))).resolves.toMatchObject({
          dependencies: {
            [`no-deps`]: `patch:no-deps%40%5E2.0.0#${PATCH_NAME}`,
          },
        });

        await expect(xfs.readJsonPromise(ppath.join(path, `packages/regular`, Filename.manifest))).resolves.toMatchObject({
          dependencies: {
            [`no-deps`]: `^2.0.0`,
          },
        });
      }),
    );

    test(
      `it should fail the install when the patch doesn't apply to the new version`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `patch:no-deps@1.0.0#${PATCH_NAME}`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeFilePromise(ppath.join(path, PATCH_NAME), NO_DEPS_V1_PATCH);

        await run(`install`);

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          version: `1.0.0`,
          hello: `world`,
        });

        await expect(run(`up`, `no-deps`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`no-deps@patch:no-deps%40npm%3A%5E2.0.0#${PATCH_NAME}: Unmatched hunk`),
        });
      }),
    );
  });
});
