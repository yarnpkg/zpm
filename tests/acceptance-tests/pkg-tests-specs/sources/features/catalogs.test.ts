import {PortablePath, xfs}   from '@yarnpkg/fslib';
import {yarn, fs as fsUtils} from 'pkg-tests-core';

describe(`Features`, () => {
  describe(`Catalogs`, () => {
    test(
      `it should resolve dependencies from the default catalog during install`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`no-deps`]: `catalog:`,
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `2.0.0`,
            },
          });

          await run(`install`);

          await expect(source(`require('no-deps')`)).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });
        },
      ),
    );

    test(
      `it should resolve dependencies from named catalogs during install`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`no-deps`]: `catalog:react18`,
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            catalogs: {
              react18: {
                [`no-deps`]: `2.0.0`,
              },
            },
          });

          await run(`install`);

          await expect(source(`require('no-deps')`)).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });
        },
      ),
    );

    test(
      `it should resolve scoped package dependencies from catalogs`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`@scoped/create-test-app`]: `catalog:`,
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`@scoped/create-test-app`]: `1.0.0`,
            },
          });

          await run(`install`);

          // Verify that the scoped package was resolved from catalog
          const lockfile = await xfs.readFilePromise(`${path}/yarn.lock` as PortablePath, `utf8`);
          expect(lockfile).toMatch(/@scoped\/create-test-app@npm:1\.0\.0/);
        },
      ),
    );

    test(
      `it should support multiple catalog entries in the same project`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`no-deps`]: `catalog:`,
            [`one-fixed-dep`]: `catalog:react18`,
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `2.0.0`,
            },
            catalogs: {
              react18: {
                [`one-fixed-dep`]: `1.0.0`,
              },
            },
          });

          await run(`install`);

          await expect(source(`require('no-deps')`)).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });

          await expect(source(`require('one-fixed-dep')`)).resolves.toMatchObject({
            name: `one-fixed-dep`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should work with different dependency types (devDependencies, peerDependencies)`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`one-fixed-dep`]: `catalog:tools`,
          },
          devDependencies: {
            [`no-deps`]: `catalog:`,
          },
          peerDependencies: {
            [`no-deps`]: `catalog:`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `2.0.0`,
            },
            catalogs: {
              tools: {
                [`one-fixed-dep`]: `1.0.0`,
              },
            },
          });

          await run(`install`);

          // Check that the lockfile contains the resolved versions
          const lockfile = await xfs.readFilePromise(`${path}/yarn.lock` as PortablePath, `utf8`);
          expect(lockfile).toMatch(/no-deps@npm:2\.0\.0/);
          expect(lockfile).toMatch(/one-fixed-dep@npm:1\.0\.0/);
        },
      ),
    );

    test(
      `it should replace catalog references with actual versions during pack`,
      makeTemporaryEnv(
        {
          name: `my-package`,
          version: `1.0.0`,
          dependencies: {
            [`no-deps`]: `catalog:`,
          },
          devDependencies: {
            [`one-fixed-dep`]: `catalog:dev`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `^2.0.0`,
            },
            catalogs: {
              dev: {
                [`one-fixed-dep`]: `~1.0.0`,
              },
            },
          });

          await run(`install`);
          await run(`pack`);

          // Unpack the tarball and check the package.json content
          await fsUtils.unpackToDirectory(path, `${path}/package.tgz` as PortablePath);

          const packedManifest = await xfs.readJsonPromise(`${path}/package/package.json` as PortablePath);

          expect(packedManifest.dependencies[`no-deps`]).toBe(`^2.0.0`);
          expect(packedManifest.devDependencies[`one-fixed-dep`]).toBe(`~1.0.0`);
        },
      ),
    );

    test(
      `it should handle complex version ranges in catalogs`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`no-deps`]: `catalog:`,
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `>=1.0.0 <3.0.0`,
            },
          });

          await run(`install`);

          // Should resolve to the highest compatible version (2.0.0)
          await expect(source(`require('no-deps')`)).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });
        },
      ),
    );

    test(
      `it should throw an error when catalog is not found`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`no-deps`]: `catalog:nonexistent`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `2.0.0`,
            },
          });

          await expect(run(`install`)).rejects.toThrow();
        },
      ),
    );

    test(
      `it should throw an error when catalog entry is not found`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`nonexistent-package`]: `catalog:`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `2.0.0`,
            },
          });

          await expect(run(`install`)).rejects.toThrow();
        },
      ),
    );

    test(
      `it should throw an error when default catalog is empty`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`no-deps`]: `catalog:`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            catalog: {},
          });

          await expect(run(`install`)).rejects.toThrow();
        },
      ),
    );

    test(
      `it should throw an error when protocol in catalog isn't supported by any resolver`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`no-deps`]: `catalog:`,
          },
        },
        async ({path, run, source}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `unknown-protocol:2.0.0`,
            },
          });

          await expect(run(`install`)).rejects.toThrow();
        },
      ),
    );

    test(
      `it should work with file: protocol ranges in catalogs`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`my-local-package`]: `catalog:`,
          },
        },
        async ({path, run, source}) => {
          await xfs.mkdirPromise(`${path}/local-package` as PortablePath, {recursive: true});
          await xfs.writeJsonPromise(`${path}/local-package/package.json` as PortablePath, {
            name: `my-local-package`,
            version: `1.0.0`,
          });

          await yarn.writeConfiguration(path, {
            catalog: {
              [`my-local-package`]: `file:./local-package`,
            },
          });

          await run(`install`);

          await expect(source(`require('my-local-package/package.json')`)).resolves.toMatchObject({
            name: `my-local-package`,
            version: `1.0.0`,
          });
        },
      ),
    );

    test(
      `it should work in workspace environments`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          packages: {},
        },
        async ({path, run}) => {
          // Create workspace package
          await xfs.mkdirPromise(`${path}/packages/workspace-a` as PortablePath, {recursive: true});
          await xfs.writeJsonPromise(`${path}/packages/workspace-a/package.json` as PortablePath, {
            name: `workspace-a`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `catalog:`,
            },
          });

          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `2.0.0`,
            },
          });

          await run(`install`);

          // Verify that the workspace dependency was resolved from catalog
          const lockfile = await xfs.readFilePromise(`${path}/yarn.lock` as PortablePath, `utf8`);
          expect(lockfile).toMatch(/no-deps@npm:2\.0\.0/);
        },
      ),
    );

    test(
      `it should report a catalog entry that references itself`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`no-deps`]: `catalog:`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `catalog:`,
            },
          });

          // Expanding the entry used to recurse until the stack overflowed,
          // which aborts the process rather than reporting anything
          await expect(run(`install`)).rejects.toThrow(/references itself/);
        },
      ),
    );

    test(
      `it should report catalog entries that reference each other`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`no-deps`]: `catalog:`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            catalogs: {
              default: {
                [`no-deps`]: `catalog:other`,
              },
              other: {
                [`no-deps`]: `catalog:`,
              },
            },
          });

          await expect(run(`install`)).rejects.toThrow(/references itself/);
        },
      ),
    );

    test(
      `it should work with catalog references in peer dependencies`,
      makeTemporaryEnv(
        {
          peerDependencies: {
            [`no-deps`]: `catalog:`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `2.0.0`,
            },
          });

          await run(`install`);

          const manifest = await xfs.readJsonPromise(`${path}/package.json` as PortablePath);
          expect(manifest.peerDependencies[`no-deps`]).toBe(`catalog:`);
        },
      ),
    );

    test(
      `it should resolve catalog references in workspace peer dependencies`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          packages: {},
        },
        async ({path, run}) => {
          await xfs.mkdirPromise(`${path}/packages/my-lib` as PortablePath, {recursive: true});
          await xfs.writeJsonPromise(`${path}/packages/my-lib/package.json` as PortablePath, {
            name: `my-lib`,
            version: `1.0.0`,
            peerDependencies: {
              [`no-deps`]: `catalog:`,
            },
          });

          await xfs.mkdirPromise(`${path}/packages/my-app` as PortablePath, {recursive: true});
          await xfs.writeJsonPromise(`${path}/packages/my-app/package.json` as PortablePath, {
            name: `my-app`,
            version: `1.0.0`,
            dependencies: {
              [`my-lib`]: `workspace:*`,
              [`no-deps`]: `2.0.0`,
            },
          });

          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `2.0.0`,
            },
          });

          await run(`install`);

          const lockfile = await xfs.readFilePromise(`${path}/yarn.lock` as PortablePath, `utf8`);

          expect(lockfile).toMatch(/no-deps@npm:2\.0\.0/);
        },
      ),
    );

    const makePeerCatalogWorkspaces = async (path: PortablePath, peerRange: string, providedVersion: string) => {
      await xfs.mkdirPromise(`${path}/packages/my-lib` as PortablePath, {recursive: true});
      await xfs.writeJsonPromise(`${path}/packages/my-lib/package.json` as PortablePath, {
        name: `my-lib`,
        version: `1.0.0`,
        peerDependencies: {
          [`no-deps`]: peerRange,
        },
      });

      await xfs.mkdirPromise(`${path}/packages/my-app` as PortablePath, {recursive: true});
      await xfs.writeJsonPromise(`${path}/packages/my-app/package.json` as PortablePath, {
        name: `my-app`,
        version: `1.0.0`,
        dependencies: {
          [`my-lib`]: `workspace:*`,
          [`no-deps`]: providedVersion,
        },
      });
    };

    test(
      `it should check workspace peer dependencies against the range from the default catalog`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          packages: {},
        },
        async ({path, run}) => {
          await makePeerCatalogWorkspaces(path, `catalog:`, `2.0.0`);

          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `^1.0.0`,
            },
          });

          const {stdout: installOut} = await run(`install`);
          expect(installOut).toMatch(/Some peer dependencies are incorrectly met/);

          const {stdout} = await run(`explain`, `peer-requirements`);
          expect(stdout).toMatch(/✘ .* provides no-deps .* to my-lib/);
        },
      ),
    );

    test(
      `it should accept workspace peer dependencies satisfying the range from the catalog`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          packages: {},
        },
        async ({path, run}) => {
          await makePeerCatalogWorkspaces(path, `catalog:`, `2.0.0`);

          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `^2.0.0`,
            },
          });

          const {stdout: installOut} = await run(`install`);
          expect(installOut).not.toMatch(/Some peer dependencies are incorrectly met/);

          const {stdout} = await run(`explain`, `peer-requirements`);
          expect(stdout).toMatch(/✓ .* provides no-deps .* to my-lib/);
        },
      ),
    );

    test(
      `it should check workspace peer dependencies against the range from a named catalog`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          packages: {},
        },
        async ({path, run}) => {
          await makePeerCatalogWorkspaces(path, `catalog:legacy`, `2.0.0`);

          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `^2.0.0`,
            },
            catalogs: {
              legacy: {
                [`no-deps`]: `^1.0.0`,
              },
            },
          });

          const {stdout: installOut} = await run(`install`);
          expect(installOut).toMatch(/Some peer dependencies are incorrectly met/);

          const {stdout} = await run(`explain`, `peer-requirements`);
          expect(stdout).toMatch(/✘ .* provides no-deps .* to my-lib/);
        },
      ),
    );

    test(
      `it should throw an error when the catalog entry of a peer dependency is not found`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          packages: {},
        },
        async ({path, run}) => {
          await makePeerCatalogWorkspaces(path, `catalog:`, `2.0.0`);

          await yarn.writeConfiguration(path, {
            catalog: {
              [`one-fixed-dep`]: `1.0.0`,
            },
          });

          await expect(run(`install`)).rejects.toThrow(/The no-deps peer dependency of my-lib@workspace:my-lib references the default catalog, which doesn't have an entry for it/);
        },
      ),
    );

    test(
      `it should throw an error when the catalog of a peer dependency is not found`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          packages: {},
        },
        async ({path, run}) => {
          await makePeerCatalogWorkspaces(path, `catalog:nonexistent`, `2.0.0`);

          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `2.0.0`,
            },
          });

          await expect(run(`install`)).rejects.toThrow(/The no-deps peer dependency of my-lib@workspace:my-lib references the nonexistent catalog, which doesn't exist/);
        },
      ),
    );

    test(
      `it should throw an error when the catalog entry of a peer dependency can't be used as a peer range`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          packages: {},
        },
        async ({path, run}) => {
          await makePeerCatalogWorkspaces(path, `catalog:`, `2.0.0`);

          for (const [range, pattern] of [
            [`link:./no-deps`, /The no-deps peer dependency of my-lib@workspace:my-lib references the default catalog, whose entry \(link:\.\/no-deps\) can't be used as a peer range/],
            [`npm:no-deps-bins@^1.0.0`, /The no-deps peer dependency of my-lib@workspace:my-lib references the default catalog, whose entry \(npm:no-deps-bins@\^1\.0\.0\) can't be used as a peer range/],
            [`jsr:no-deps-bins@^1.0.0`, /The no-deps peer dependency of my-lib@workspace:my-lib references the default catalog, whose entry \(jsr:no-deps-bins@\^1\.0\.0\) can't be used as a peer range/],
          ] as const) {
            await yarn.writeConfiguration(path, {
              catalog: {
                [`no-deps`]: range,
              },
            });

            await expect(run(`install`)).rejects.toThrow(pattern);
          }
        },
      ),
    );

    test(
      `it should accept catalog entries naming the peer dependency itself through a protocol`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          packages: {},
        },
        async ({path, run}) => {
          await makePeerCatalogWorkspaces(path, `catalog:`, `2.0.0`);

          for (const range of [`npm:no-deps@^2.0.0`, `jsr:no-deps@^2.0.0`]) {
            await yarn.writeConfiguration(path, {
              catalog: {
                [`no-deps`]: range,
              },
            });

            const {stdout: installOut} = await run(`install`);
            expect(installOut).not.toMatch(/Some peer dependencies are incorrectly met/);

            const {stdout} = await run(`explain`, `peer-requirements`);
            expect(stdout).toMatch(/✓ .* provides no-deps .* to my-lib/);
          }
        },
      ),
    );

    test(
      `it should keep catalog references when adding peer dependencies`,
      makeTemporaryEnv(
        {},
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `^2.0.0`,
            },
            catalogs: {
              dev: {
                [`one-fixed-dep`]: `~1.0.0`,
              },
            },
          });

          await run(`add`, `-P`, `no-deps@catalog:`, `one-fixed-dep@catalog:dev`);

          const manifest = await xfs.readJsonPromise(`${path}/package.json` as PortablePath);
          expect(manifest.peerDependencies).toEqual({
            [`no-deps`]: `catalog:`,
            [`one-fixed-dep`]: `catalog:dev`,
          });
        },
      ),
    );

    test(
      `it should replace catalog references in peer dependencies during pack`,
      makeTemporaryEnv(
        {
          name: `my-package`,
          version: `1.0.0`,
          dependencies: {
            [`no-deps`]: `catalog:`,
          },
          peerDependencies: {
            [`no-deps`]: `catalog:`,
            [`one-fixed-dep`]: `catalog:dev`,
          },
        },
        async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            catalog: {
              [`no-deps`]: `^2.0.0`,
            },
            catalogs: {
              dev: {
                [`one-fixed-dep`]: `npm:~1.0.0`,
              },
            },
          });

          await run(`install`);
          await run(`pack`);

          await fsUtils.unpackToDirectory(path, `${path}/package.tgz` as PortablePath);

          const packedManifest = await xfs.readJsonPromise(`${path}/package/package.json` as PortablePath);

          expect(packedManifest.dependencies[`no-deps`]).toBe(`^2.0.0`);
          expect(packedManifest.peerDependencies[`no-deps`]).toBe(`^2.0.0`);
          expect(packedManifest.peerDependencies[`one-fixed-dep`]).toBe(`~1.0.0`);

          // The workspace manifest itself is left untouched
          const manifest = await xfs.readJsonPromise(`${path}/package.json` as PortablePath);
          expect(manifest.peerDependencies[`no-deps`]).toBe(`catalog:`);
        },
      ),
    );

    test(
      `it should not use the project catalogs for the peer dependencies of registry packages`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`peer-deps-catalog`]: `1.0.0`,
            [`no-deps`]: `2.0.0`,
          },
        },
        async ({path, run, source}) => {
          // The project catalog doesn't contain any entry for no-deps; a
          // `catalog:` peer range coming from the registry must neither
          // look into it nor make the install fail
          await yarn.writeConfiguration(path, {
            catalog: {
              [`one-fixed-dep`]: `1.0.0`,
            },
          });

          const {stdout} = await run(`install`);
          expect(stdout).not.toMatch(/Some peer dependencies are incorrectly met/);

          await expect(source(`require('peer-deps-catalog')`)).resolves.toMatchObject({
            name: `peer-deps-catalog`,
            version: `1.0.0`,
            peerDependencies: {
              [`no-deps`]: {
                name: `no-deps`,
                version: `2.0.0`,
              },
            },
          });
        },
      ),
    );

    describe(`Resolutions`, () => {
      test(
        `it should apply resolutions selecting the range from the default catalog`,
        makeTemporaryEnv(
          {
            dependencies: {
              [`no-deps`]: `catalog:`,
            },
            resolutions: {
              [`no-deps@^1.0.0`]: `2.0.0`,
            },
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              catalog: {
                [`no-deps`]: `^1.0.0`,
              },
            });

            await run(`install`);

            await expect(source(`require('no-deps')`)).resolves.toMatchObject({
              name: `no-deps`,
              version: `2.0.0`,
            });

            // The lockfile keeps the rule and the catalog entry it got
            // matched through, so that it describes the same tree
            await run(`install`, `--immutable`);

            await expect(source(`require('no-deps')`)).resolves.toMatchObject({
              name: `no-deps`,
              version: `2.0.0`,
            });
          },
        ),
      );

      test(
        `it should apply intersects: resolutions to the range from the catalog`,
        makeTemporaryEnv(
          {
            dependencies: {
              [`no-deps`]: `catalog:`,
            },
            resolutions: {
              [`no-deps@intersects:1.0.0`]: `2.0.0`,
            },
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              catalog: {
                [`no-deps`]: `^1.0.0`,
              },
            });

            await run(`install`);

            await expect(source(`require('no-deps')`)).resolves.toMatchObject({
              name: `no-deps`,
              version: `2.0.0`,
            });

            await run(`install`, `--immutable`);
          },
        ),
      );

      test(
        `it should apply resolutions selecting the range from a named catalog`,
        makeTemporaryEnv(
          {
            dependencies: {
              [`no-deps`]: `catalog:legacy`,
            },
            resolutions: {
              [`no-deps@npm:^1.0.0`]: `2.0.0`,
            },
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              catalogs: {
                legacy: {
                  [`no-deps`]: `npm:^1.0.0`,
                },
              },
            });

            await run(`install`);

            await expect(source(`require('no-deps')`)).resolves.toMatchObject({
              name: `no-deps`,
              version: `2.0.0`,
            });

            await run(`install`, `--immutable`);
          },
        ),
      );

      test(
        `it should apply resolutions selecting the range of chained catalog entries`,
        makeTemporaryEnv(
          {
            dependencies: {
              [`no-deps`]: `catalog:`,
            },
            resolutions: {
              [`no-deps@^1.0.0`]: `2.0.0`,
            },
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              catalog: {
                [`no-deps`]: `catalog:legacy`,
              },
              catalogs: {
                legacy: {
                  [`no-deps`]: `^1.0.0`,
                },
              },
            });

            await run(`install`);

            await expect(source(`require('no-deps')`)).resolves.toMatchObject({
              name: `no-deps`,
              version: `2.0.0`,
            });

            await run(`install`, `--immutable`);
          },
        ),
      );

      test(
        `it should apply patches selecting the range from a catalog`,
        makeTemporaryEnv(
          {
            dependencies: {
              [`no-deps`]: `catalog:`,
            },
            resolutions: {
              // The shape `yarn patch-commit -s` writes
              [`no-deps@npm:^1.0.0`]: `patch:no-deps@npm%3A^1.0.0#~/my.patch`,
            },
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              catalog: {
                [`no-deps`]: `^1.0.0`,
              },
            });

            await xfs.writeFilePromise(`${path}/my.patch` as PortablePath, [
              `diff --git a/index.js b/index.js`,
              `--- a/index.js`,
              `+++ b/index.js`,
              `@@ -1,0 +1,1 @@`,
              `+module.exports.patched = true;`,
              ``,
            ].join(`\n`));

            await run(`install`);

            await expect(source(`require('no-deps')`)).resolves.toMatchObject({
              name: `no-deps`,
              patched: true,
            });

            await run(`install`, `--immutable`);
          },
        ),
      );

      test(
        `it should not apply resolutions selecting another range than the one from the catalog`,
        makeTemporaryEnv(
          {
            dependencies: {
              [`no-deps`]: `catalog:`,
            },
            resolutions: {
              [`no-deps@^2.0.0`]: `1.0.0`,
            },
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              catalog: {
                [`no-deps`]: `^1.0.0`,
              },
            });

            await run(`install`);

            await expect(source(`require('no-deps')`)).resolves.toMatchObject({
              name: `no-deps`,
              version: `1.1.0`,
            });
          },
        ),
      );

      test(
        `it should remove dependencies when a removal rule selects the range from a catalog`,
        makeTemporaryEnv(
          {
            dependencies: {
              [`no-deps`]: `catalog:`,
              [`one-fixed-dep`]: `1.0.0`,
            },
            resolutions: {
              [`no-deps@^1.0.0`]: `-`,
            },
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              catalog: {
                [`no-deps`]: `^1.0.0`,
              },
            });

            await run(`install`);

            await expect(source(`require('no-deps')`)).rejects.toMatchObject({
              externalException: {code: `MODULE_NOT_FOUND`},
            });

            // one-fixed-dep declares no-deps@1.0.0, which the rule doesn't select
            await expect(source(`require('one-fixed-dep')`)).resolves.toMatchObject({
              dependencies: {[`no-deps`]: {version: `1.0.0`}},
            });

            await run(`install`, `--immutable`);
          },
        ),
      );
    });

    describe(`yarn up`, () => {
      test(
        `it should upgrade the entries of the default catalog when using --catalog, and leave the references to it untouched`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
            dependencies: {
              [`no-deps`]: `catalog:`,
            },
          },
          {
            [`packages/foo`]: {
              devDependencies: {
                [`no-deps`]: `catalog:`,
              },
            },
          },
          async ({path, run, source}) => {
            await xfs.writeFilePromise(`${path}/.yarnrc.yml` as PortablePath, [
              `catalog:`,
              `  # Shared by all our packages`,
              `  no-deps: ^1.0.0`,
              `  one-fixed-dep: 1.0.0`,
              ``,
            ].join(`\n`));

            await run(`install`);
            await run(`up`, `--catalog`, `no-deps`);

            await expect(xfs.readFilePromise(`${path}/.yarnrc.yml` as PortablePath, `utf8`)).resolves.toEqual([
              `catalog:`,
              `  # Shared by all our packages`,
              `  no-deps: ^2.0.0`,
              `  one-fixed-dep: 1.0.0`,
              ``,
            ].join(`\n`));

            await expect(yarn.readManifest(path)).resolves.toMatchObject({
              dependencies: {
                [`no-deps`]: `catalog:`,
              },
            });

            await expect(yarn.readManifest(`${path}/packages/foo` as PortablePath)).resolves.toMatchObject({
              devDependencies: {
                [`no-deps`]: `catalog:`,
              },
            });

            await expect(source(`require('no-deps')`)).resolves.toMatchObject({
              name: `no-deps`,
              version: `2.0.0`,
            });
          },
        ),
      );

      test(
        `it should upgrade the entries of a named catalog when using --catalog=<name>`,
        makeTemporaryEnv(
          {
            dependencies: {
              [`no-deps`]: `catalog:legacy`,
            },
          },
          async ({path, run, source}) => {
            await xfs.writeFilePromise(`${path}/.yarnrc.yml` as PortablePath, [
              `catalogs:`,
              `  legacy:`,
              `    no-deps: 1.0.0`,
              ``,
            ].join(`\n`));

            await run(`install`);
            await run(`up`, `--catalog=legacy`, `no-deps@~1.1.0`);

            await expect(yarn.readConfiguration(path)).resolves.toEqual({
              catalogs: {
                legacy: {
                  [`no-deps`]: `~1.1.0`,
                },
              },
            });

            await expect(yarn.readManifest(path)).resolves.toMatchObject({
              dependencies: {
                [`no-deps`]: `catalog:legacy`,
              },
            });

            await expect(source(`require('no-deps')`)).resolves.toMatchObject({
              name: `no-deps`,
              version: `1.1.0`,
            });
          },
        ),
      );

      test(
        `it should keep what wraps the range of a catalog entry`,
        makeTemporaryEnv(
          {
            dependencies: {
              [`my-alias`]: `catalog:`,
            },
          },
          async ({path, run, source}) => {
            await xfs.writeFilePromise(`${path}/.yarnrc.yml` as PortablePath, [
              `catalog:`,
              `  my-alias: npm:no-deps@^1.0.0`,
              ``,
            ].join(`\n`));

            await run(`install`);
            await run(`up`, `--catalog`, `my-alias`);

            await expect(yarn.readConfiguration(path)).resolves.toEqual({
              catalog: {
                [`my-alias`]: `npm:no-deps@^2.0.0`,
              },
            });

            await expect(source(`require('my-alias')`)).resolves.toMatchObject({
              name: `no-deps`,
              version: `2.0.0`,
            });
          },
        ),
      );

      test(
        `it should let a catalog reference replace regular ranges, but not catalog entries`,
        makeTemporaryMonorepoEnv(
          {
            workspaces: [`packages/*`],
            dependencies: {
              [`no-deps`]: `^1.0.0`,
            },
          },
          {
            [`packages/foo`]: {
              dependencies: {
                [`no-deps`]: `catalog:`,
              },
            },
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              catalog: {
                [`no-deps`]: `1.0.0`,
              },
              catalogs: {
                next: {
                  [`no-deps`]: `2.0.0`,
                },
              },
            });

            await run(`install`);
            await run(`up`, `no-deps@catalog:next`);

            await expect(yarn.readConfiguration(path)).resolves.toEqual({
              catalog: {
                [`no-deps`]: `1.0.0`,
              },
              catalogs: {
                next: {
                  [`no-deps`]: `2.0.0`,
                },
              },
            });

            await expect(yarn.readManifest(path)).resolves.toMatchObject({
              dependencies: {
                [`no-deps`]: `catalog:next`,
              },
            });

            await expect(yarn.readManifest(`${path}/packages/foo` as PortablePath)).resolves.toMatchObject({
              dependencies: {
                [`no-deps`]: `catalog:next`,
              },
            });

            await expect(source(`require('no-deps')`)).resolves.toMatchObject({
              name: `no-deps`,
              version: `2.0.0`,
            });
          },
        ),
      );

      const CATALOGS_RC = [
        `# The ranges shared by our packages`,
        `catalog:`,
        `  # Used everywhere`,
        `  no-deps: 1.0.0`,
        `  one-fixed-dep: 1.0.0`,
        ``,
        `catalogs:`,
        `  next:`,
        `    no-deps: 1.0.0`,
        ``,
        `workspaceProfiles:`,
        `  testing:`,
        `    devDependencies:`,
        `      no-deps: 1.0.0`,
        ``,
      ].join(`\n`);

      const makeCatalogsEnv = (cb: (env: {path: PortablePath, run: (...args: Array<any>) => Promise<any>, source: (...args: Array<any>) => Promise<any>, readState: () => Promise<{rc: string, root: any, foo: any, bar: any}>}) => Promise<void>) => makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
          dependencies: {
            [`no-deps`]: `catalog:`,
          },
        },
        {
          [`packages/foo`]: {
            extends: [`testing`],
            dependencies: {
              [`one-fixed-dep`]: `catalog:`,
            },
          },
          [`packages/bar`]: {
            optionalDependencies: {
              [`no-deps`]: `catalog:next`,
            },
          },
        },
        async ({path, run, source}) => {
          await xfs.writeFilePromise(`${path}/.yarnrc.yml` as PortablePath, CATALOGS_RC);

          const readState = async () => ({
            rc: await xfs.readFilePromise(`${path}/.yarnrc.yml` as PortablePath, `utf8`),
            root: await yarn.readManifest(path),
            foo: await yarn.readManifest(`${path}/packages/foo` as PortablePath),
            bar: await yarn.readManifest(`${path}/packages/bar` as PortablePath),
          });

          await run(`install`);
          await cb({path, run, source, readState});
        },
      );

      test(
        `it should only write the default catalog when using --catalog`,
        makeCatalogsEnv(async ({run, readState}) => {
          const before = await readState();

          await run(`up`, `--catalog`, `no-deps`);

          await expect(readState()).resolves.toEqual({
            ...before,
            rc: CATALOGS_RC.replace(`  # Used everywhere\n  no-deps: 1.0.0`, `  # Used everywhere\n  no-deps: ^2.0.0`),
          });
        }),
      );

      test(
        `it should only write the named catalog when using --catalog=<name>`,
        makeCatalogsEnv(async ({path, run, source, readState}) => {
          const before = await readState();

          await run(`up`, `--catalog=next`, `no-deps@~1.1.0`);

          await expect(readState()).resolves.toEqual({
            ...before,
            rc: CATALOGS_RC.replace(`  next:\n    no-deps: 1.0.0`, `  next:\n    no-deps: ~1.1.0`),
          });

          await expect(source(`require('no-deps/package.json').version`, {cwd: `${path}/packages/bar`})).resolves.toEqual(`1.1.0`);
          await expect(source(`require('no-deps/package.json').version`)).resolves.toEqual(`1.0.0`);
        }),
      );

      test(
        `it should treat the argument following --catalog as a pattern rather than as the name of a catalog`,
        makeCatalogsEnv(async ({run, readState}) => {
          const before = await readState();

          // "next" is a pattern here, and the default catalog has no such entry
          await expect(run(`up`, `--catalog`, `next`, `no-deps`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(`Pattern next doesn't match any entry of the default catalog`),
          });

          await expect(readState()).resolves.toEqual(before);
        }),
      );

      test(
        `it should upgrade all the entries of a catalog matching a glob, with the requested range modifier`,
        makeCatalogsEnv(async ({run, readState}) => {
          const before = await readState();

          await run(`up`, `--catalog`, `--exact`, `*`);

          await expect(readState()).resolves.toEqual({
            ...before,
            rc: CATALOGS_RC.replace(`  no-deps: 1.0.0\n  one-fixed-dep: 1.0.0`, `  no-deps: 2.0.0\n  one-fixed-dep: 2.0.0`),
          });
        }),
      );

      test(
        `it shouldn't modify the catalog when the install fails`,
        makeCatalogsEnv(async ({run, readState}) => {
          const before = await readState();

          await expect(run(`up`, `--catalog`, `no-deps@>=99.0.0`)).rejects.toThrow(/No candidates found/);

          await expect(readState()).resolves.toEqual(before);

          // The project must remain usable
          await run(`install`);
        }),
      );

      test(
        `it should fail when the catalog doesn't exist`,
        makeCatalogsEnv(async ({run, readState}) => {
          const before = await readState();

          await expect(run(`up`, `--catalog=does-not-exist`, `no-deps`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(`Catalog not found (does-not-exist)`),
          });

          await expect(readState()).resolves.toEqual(before);
        }),
      );

      test(
        `it should fail when a pattern doesn't match any entry of the catalog`,
        makeCatalogsEnv(async ({run, readState}) => {
          const before = await readState();

          // The package has an entry in the default catalog, but not in this one
          await expect(run(`up`, `--catalog=next`, `no-deps`, `one-fixed-dep`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(`Pattern one-fixed-dep doesn't match any entry of the next catalog`),
          });

          await expect(readState()).resolves.toEqual(before);
        }),
      );

      test(
        `it should refuse to combine --catalog with --recursive`,
        makeCatalogsEnv(async ({run, readState}) => {
          const before = await readState();

          await expect(run(`up`, `--catalog`, `-R`, `no-deps`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(`--catalog upgrades the entries of a catalog, whereas -R,--recursive only refreshes the lockfile`),
          });

          await expect(readState()).resolves.toEqual(before);
        }),
      );

      test(
        `it should fail without --catalog when a pattern only matches references to a catalog`,
        makeCatalogsEnv(async ({run, readState}) => {
          const before = await readState();

          await expect(run(`up`, `one-fixed-dep`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(`Pattern one-fixed-dep only matches dependencies whose range is set by the default catalog; use --catalog to upgrade its entries`),
          });

          await expect(readState()).resolves.toEqual(before);
        }),
      );

      test(
        `it should upgrade the regular declarations and leave the catalogs alone without --catalog`,
        makeCatalogsEnv(async ({path, run, source, readState}) => {
          const before = await readState();

          // The package is referenced through two catalogs, and declared with a regular range by a profile
          await run(`up`, `no-deps`);

          await expect(readState()).resolves.toEqual({
            ...before,
            rc: CATALOGS_RC.replace(`    devDependencies:\n      no-deps: 1.0.0`, `    devDependencies:\n      no-deps: ^2.0.0`),
          });

          await expect(source(`require('no-deps/package.json').version`)).resolves.toEqual(`1.0.0`);
        }),
      );

      test(
        `it should name every catalog to upgrade when the references of a pattern go through several of them`,
        makeTemporaryEnv(
          {
            dependencies: {
              [`no-deps`]: `catalog:`,
            },
            devDependencies: {
              [`one-fixed-dep`]: `catalog:next`,
            },
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              catalog: {
                [`no-deps`]: `1.0.0`,
              },
              catalogs: {
                next: {
                  [`one-fixed-dep`]: `1.0.0`,
                },
              },
            });

            await run(`install`);

            await expect(run(`up`, `*`)).rejects.toMatchObject({
              code: 1,
              stdout: expect.stringContaining(`Pattern * only matches dependencies whose range is set by the default, next catalogs; use --catalog or --catalog=next to upgrade their entries`),
            });
          },
        ),
      );

      test(
        `it should point at --catalog when a pattern only matches a catalog entry that nothing references`,
        makeTemporaryEnv(
          {
            dependencies: {
              [`one-fixed-dep`]: `1.0.0`,
            },
          },
          async ({path, run, source}) => {
            await yarn.writeConfiguration(path, {
              catalogs: {
                next: {
                  [`no-deps`]: `1.0.0`,
                },
              },
            });

            await run(`install`);

            await expect(run(`up`, `no-deps`)).rejects.toMatchObject({
              code: 1,
              stdout: expect.stringContaining(`Pattern no-deps only matches dependencies whose range is set by the next catalog; use --catalog=next to upgrade its entries`),
            });

            await run(`up`, `--catalog=next`, `no-deps`);

            await expect(yarn.readConfiguration(path)).resolves.toEqual({
              catalogs: {
                next: {
                  [`no-deps`]: `^2.0.0`,
                },
              },
            });
          },
        ),
      );
    });
  });
});
