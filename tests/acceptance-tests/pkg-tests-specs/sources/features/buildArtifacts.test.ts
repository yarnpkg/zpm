import {PortablePath, ppath, xfs} from '@yarnpkg/fslib';

// Build scripts write files that aren't part of the package archives (say,
// the `build/Release/*.node` bindings of native modules). When a linker
// rewrites the folder of a package, those files may be removed, and the
// package then has to be built again even though its dependency tree
// didn't change.

async function findBuildArtifacts(path: PortablePath, name: string) {
  const found: Array<PortablePath> = [];

  const walk = async (p: PortablePath, depth: number) => {
    if (depth > 8)
      return;

    let entries;
    try {
      entries = await xfs.readdirPromise(p, {withFileTypes: true});
    } catch {
      return;
    }

    for (const entry of entries) {
      const entryPath = ppath.join(p, entry.name);

      if (entry.isSymbolicLink())
        continue;

      if (entry.isDirectory()) {
        if (entry.name === name && xfs.existsSync(ppath.join(entryPath, `package.json`))) {
          found.push(entryPath);
          continue;
        }

        await walk(entryPath, depth + 1);
      }
    }
  };

  await walk(ppath.join(path, `node_modules`), 0);

  return found;
}

async function expectBuilt(path: PortablePath, name: string) {
  const locations = await findBuildArtifacts(path, name);
  expect(locations).not.toEqual([]);

  for (const location of locations) {
    await expect(xfs.readFilePromise(ppath.join(location, `build/Release/binding.node`), `utf8`)).resolves.toEqual(`built\n`);
  }
}

describe(`Features`, () => {
  describe(`Build artifacts`, () => {
    describe(`node-modules linker`, () => {
      test(
        `it should rebuild a dev dependency after a production-only install`,
        makeTemporaryEnv({
          devDependencies: {
            [`no-deps-build-artifact`]: `1.0.0`,
          },
        }, {
          nodeLinker: `node-modules`,
        }, async ({path, run}) => {
          await run(`install`);
          await expectBuilt(path, `no-deps-build-artifact`);

          await run(`workspaces`, `focus`, `--production`);
          expect(xfs.existsSync(ppath.join(path, `node_modules/no-deps-build-artifact`))).toEqual(false);

          await run(`install`);
          await expectBuilt(path, `no-deps-build-artifact`);
        }),
      );

      test(
        `it should rebuild a package whose folder gets rewritten after a production-only install changed the hoisting`,
        makeTemporaryEnv({
          dependencies: {
            [`one-fixed-dep-build-artifact`]: `1.0.0`,
          },
          devDependencies: {
            // Takes the top-level spot, so that the `no-deps@1.0.0`
            // dependency of the package gets nested inside its folder
            [`no-deps`]: `2.0.0`,
          },
        }, {
          nodeLinker: `node-modules`,
        }, async ({path, run}) => {
          await run(`install`);
          await expectBuilt(path, `one-fixed-dep-build-artifact`);
          expect(xfs.existsSync(ppath.join(path, `node_modules/one-fixed-dep-build-artifact/node_modules/no-deps`))).toEqual(true);

          await run(`workspaces`, `focus`, `--production`);
          expect(xfs.existsSync(ppath.join(path, `node_modules/one-fixed-dep-build-artifact/node_modules/no-deps`))).toEqual(false);
          await expectBuilt(path, `one-fixed-dep-build-artifact`);

          await run(`install`);
          expect(xfs.existsSync(ppath.join(path, `node_modules/one-fixed-dep-build-artifact/node_modules/no-deps`))).toEqual(true);
          await expectBuilt(path, `one-fixed-dep-build-artifact`);
        }),
      );

      test(
        `it should keep the build artifacts across forced installs`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps-build-artifact`]: `1.0.0`,
          },
        }, {
          nodeLinker: `node-modules`,
        }, async ({path, run}) => {
          await run(`install`);
          await expectBuilt(path, `no-deps-build-artifact`);

          const {stdout} = await run(`install`, `--force`);
          await expectBuilt(path, `no-deps-build-artifact`);

          // The folder content didn't change; no need to build it again
          expect(stdout).not.toMatch(/no-deps-build-artifact@npm:1\.0\.0 must be built/);
        }),
      );

      test(
        `it should rebuild a package whose folder got rewritten from scratch`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps-build-artifact`]: `1.0.0`,
          },
        }, {
          nodeLinker: `node-modules`,
        }, async ({path, run}) => {
          await run(`install`);
          await expectBuilt(path, `no-deps-build-artifact`);

          // Without knowing which archive the folder was materialized
          // from, it's synced with the archive, which removes the files
          // it doesn't list
          await xfs.removePromise(ppath.join(path, `node_modules/.package-map.json`));

          const {stdout} = await run(`install`, `--force`);
          await expectBuilt(path, `no-deps-build-artifact`);
          expect(stdout).toMatch(/no-deps-build-artifact@npm:1\.0\.0 must be built/);
        }),
      );

      test(
        `it should keep the build artifacts of packages hosting nested dependencies across installs`,
        makeTemporaryEnv({
          dependencies: {
            [`one-fixed-dep-build-artifact`]: `1.0.0`,
            [`no-deps`]: `2.0.0`,
          },
        }, {
          nodeLinker: `node-modules`,
        }, async ({path, run}) => {
          await run(`install`);
          await expectBuilt(path, `one-fixed-dep-build-artifact`);

          const {stdout} = await run(`install`, `--force`);
          await expectBuilt(path, `one-fixed-dep-build-artifact`);

          // The folder content didn't change; no need to build it again
          expect(stdout).not.toMatch(/one-fixed-dep-build-artifact@npm:1\.0\.0 must be built/);
        }),
      );
    });

    describe(`pnpm linker`, () => {
      test(
        `it should rebuild a dev dependency after a production-only install`,
        makeTemporaryEnv({
          devDependencies: {
            [`no-deps-build-artifact`]: `1.0.0`,
          },
        }, {
          nodeLinker: `pnpm`,
        }, async ({path, run}) => {
          await run(`install`);
          await expectBuilt(path, `no-deps-build-artifact`);

          await run(`workspaces`, `focus`, `--production`);

          await run(`install`);
          await expectBuilt(path, `no-deps-build-artifact`);
        }),
      );

      test(
        `it should rebuild a package whose store folder got reconciled`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps-build-artifact`]: `1.0.0`,
          },
        }, {
          nodeLinker: `pnpm`,
        }, async ({path, run}) => {
          await run(`install`);

          const [location] = await findBuildArtifacts(path, `no-deps-build-artifact`);
          expect(location).toBeDefined();

          // Without its marker, the store folder is reconciled with the
          // archive, which removes the files the archive doesn't list
          await xfs.removePromise(ppath.join(location!, `.ready`));

          await run(`install`, `--force`);
          await expectBuilt(path, `no-deps-build-artifact`);

          // Changing an unrelated dependency relinks the project, but
          // doesn't touch the up-to-date store folders, which thus don't
          // have to be built again
          await xfs.writeJsonPromise(ppath.join(path, `package.json`), {
            dependencies: {
              [`no-deps-build-artifact`]: `1.0.0`,
              [`no-deps`]: `1.0.0`,
            },
          });

          const {stdout} = await run(`install`);
          expect(stdout).not.toMatch(/no-deps-build-artifact@npm:1\.0\.0 must be built/);
          await expectBuilt(path, `no-deps-build-artifact`);
        }),
      );
    });
  });
});
