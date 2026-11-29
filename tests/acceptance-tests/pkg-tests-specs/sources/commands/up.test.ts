import {Filename, ppath, xfs} from '@yarnpkg/fslib';
import {tests}                from 'pkg-tests-core';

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

    test.each([
      [`a semver range`, `my-alias@^2.0.0`, `npm:no-deps@^2.0.0`],
      [`a tag`, `my-alias@latest`, `npm:no-deps@^2.0.0`],
      [`a range for another package`, `my-alias@npm:one-fixed-dep@^1.0.0`, `npm:one-fixed-dep@^1.0.0`],
    ])(
      `it should keep the target of an alias unless the requested range names another one (%s)`,
      (_description, request, expected) => makeTemporaryEnv({
        dependencies: {
          [`my-alias`]: `npm:no-deps@^1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);
        await run(`up`, request);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          dependencies: {
            [`my-alias`]: expected,
          },
        });
      })(),
    );

    test(
      `it should refresh the resolution of an alias whose range doesn't change`,
      makeTemporaryEnv({
        dependencies: {
          [`my-alias`]: `npm:no-deps@^1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);
        await run(`set`, `resolution`, `no-deps@npm:^1.0.0`, `npm:1.0.0`);

        await expect(source(`require('my-alias/package.json').version`)).resolves.toEqual(`1.0.0`);

        await run(`up`, `my-alias@^1.0.0`);

        await expect(source(`require('my-alias/package.json').version`)).resolves.toEqual(`1.1.0`);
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
      `it should keep using the workspace when a bare semver range is requested for a workspace dependency`,
      makeTemporaryMonorepoEnv({
        workspaces: [`packages/*`],
      }, {
        [`packages/no-deps`]: {
          name: `no-deps`,
          version: `1.5.0`,
        },
        [`packages/bar`]: {
          name: `bar`,
          dependencies: {
            [`no-deps`]: `workspace:*`,
          },
        },
      }, async ({path, run, source}) => {
        await run(`install`);
        await run(`up`, `no-deps@^1.0.0`);

        await expect(xfs.readJsonPromise(ppath.join(path, `packages/bar`, Filename.manifest))).resolves.toMatchObject({
          dependencies: {
            [`no-deps`]: `workspace:^1.0.0`,
          },
        });

        // The registry has a package with the same name, which mustn't be used
        await expect(source(`require('no-deps/package.json').version`, {cwd: ppath.join(path, `packages/bar`)})).resolves.toEqual(`1.5.0`);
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
      `it should keep both the patch and the alias of a patched alias`,
      makeTemporaryEnv({
        dependencies: {
          [`my-alias`]: `patch:my-alias@${encodeURIComponent(`npm:no-deps@^1.0.0`)}#${PATCH_NAME}`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeFilePromise(ppath.join(path, PATCH_NAME), NO_DEPS_PATCH);

        await run(`install`);
        await run(`up`, `my-alias`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toStrictEqual({
          dependencies: {
            [`my-alias`]: `patch:my-alias%40npm%3Ano-deps%40%5E2.0.0#${PATCH_NAME}`,
          },
        });

        await expect(source(`require('my-alias')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `2.0.0`,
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

    test.each([
      [`a name`, [`does-not-exist`], `Pattern does-not-exist doesn't match any dependency declared by the workspaces or the workspace profiles of this project`],
      [`a name with a range`, [`does-not-exist@^1.0.0`], `Pattern does-not-exist doesn't match any dependency declared by the workspaces or the workspace profiles of this project`],
      [`a glob`, [`@does-not-exist/*`], `Pattern @does-not-exist/* doesn't match any dependency declared by the workspaces or the workspace profiles of this project`],
      [`some of the patterns`, [`no-deps`, `does-not-exist`, `one-*`], `Patterns does-not-exist, one-* don't match any dependency declared by the workspaces or the workspace profiles of this project`],
    ])(
      `it should fail when a pattern doesn't match any dependency (%s)`,
      (_description, patterns, expectedError) => makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^1.0.0`,
        },
        peerDependencies: {
          [`one-fixed-dep`]: `*`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const manifestBefore = await xfs.readFilePromise(ppath.join(path, Filename.manifest), `utf8`);

        await expect(run(`up`, ...patterns)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(expectedError),
        });

        await expect(xfs.readFilePromise(ppath.join(path, Filename.manifest), `utf8`)).resolves.toEqual(manifestBefore);
      })(),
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
