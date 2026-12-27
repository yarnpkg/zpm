import {PortablePath, ppath, xfs} from '@yarnpkg/fslib';
import {tests, yarn}              from 'pkg-tests-core';

const {testIf} = tests;

async function sitePackagesHas(path: PortablePath, workspace: string, file: string) {
  const lib = ppath.join(path, `${workspace}/.venv/lib` as PortablePath);
  for (const entry of await xfs.readdirPromise(lib))
    if (await xfs.existsPromise(ppath.join(lib, entry, `site-packages`, file as PortablePath)))
      return true;
  return false;
}

describe(`Protocols`, () => {
  describe(`pypi:`, () => {
    test(
      `it should install a PyPI package with an explicit version and preserve archive bytes`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`pypi-no-deps`]: `pypi:1.0.0`,
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
          });

          await run(`install`);

          const cacheDir = ppath.join(path, `.yarn/cache`);
          const cacheEntries = await xfs.readdirPromise(cacheDir);
          const pypiArchive = cacheEntries.find(entry => entry.includes(`pypi-no-deps-pypi-1.0.0`) && entry.endsWith(`.zip`));

          expect(pypiArchive).toBeDefined();

          const cacheBytes = await xfs.readFilePromise(ppath.join(cacheDir, pypiArchive!));
          const wheelResponse = await fetch(`${registryUrl}/repositories/pypi/pypi_no_deps-1.0.0-py3-none-any.whl`);
          const wheelBytes = Buffer.from(await wheelResponse.arrayBuffer());

          expect(cacheBytes).toEqual(wheelBytes);
        },
      ),
    );

    test(
      `it should resolve PyPI ranges against metadata`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`pypi-no-deps`]: `pypi:>=1.0.0`,
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
          });

          await run(`install`);

          const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
          const zipEntries = cacheEntries.filter(entry => entry.endsWith(`.zip`));

          expect(zipEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.1.0`))).toEqual(true);
        },
      ),
    );

    test(
      `it should resolve PyPI packages through package rules`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`pypi-no-deps`]: `pypi:1.0.0`,
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            packageRules: [{
              ecosystemFilter: `pypi`,
              pypiRegistryServer: `${registryUrl}/simple/`,
            }],
          });

          await run(`install`);

          const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
          const zipEntries = cacheEntries.filter(entry => entry.endsWith(`.zip`));

          expect(zipEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.0.0`))).toEqual(true);
        },
      ),
    );

    test(
      `it should resolve dependencies from requires_dist and ignore marker-bearing requirements`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`pypi-one-dep`]: `pypi:1.0.0`,
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
          });

          await run(`install`);

          const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
          const zipEntries = cacheEntries.filter(entry => entry.endsWith(`.zip`));

          expect(zipEntries.some(entry => entry.includes(`pypi-one-dep-pypi-1.0.0`))).toEqual(true);
          expect(zipEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.1.0`))).toEqual(true);
          expect(zipEntries.some(entry => entry.includes(`marker-only-dep`))).toEqual(false);
        },
      ),
    );

    test(
      `it should only include extra requirements when requested`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`pypi-extra-provider`]: `pypi:1.0.0`,
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
          });

          await run(`install`);

          let cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));

          expect(cacheEntries.some(entry => entry.includes(`pypi-extra-provider-pypi-1.0.0`))).toEqual(true);
          expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps`))).toEqual(false);

          await xfs.removePromise(ppath.join(path, `.yarn/cache`));
          await xfs.removePromise(ppath.join(path, `yarn.lock` as any));

          await xfs.writeJsonPromise(ppath.join(path, `package.json` as any), {
            dependencies: {
              [`pypi-extra-provider`]: `pypi:1.0.0#extras=feature`,
            },
          });

          await run(`install`);

          cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));

          expect(cacheEntries.some(entry => entry.includes(`pypi-extra-provider-pypi-1.0.0`))).toEqual(true);
          expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.1.0`))).toEqual(true);
        },
      ),
    );

    test(
      `it should normalize PyPI extras when evaluating extra markers`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`pypi-extra-provider`]: `pypi:1.0.0#extras=feature-name`,
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
          });

          await run(`install`);

          const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));

          expect(cacheEntries.some(entry => entry.includes(`pypi-extra-provider-pypi-1.0.0`))).toEqual(true);
          expect(cacheEntries.some(entry => entry.includes(`pypi-entry-points-pypi-1.0.0`))).toEqual(true);
          expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps`))).toEqual(false);
        },
      ),
    );

    test(
      `it should resolve extras requested by PyPI dependencies`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`pypi-extra-forwarder`]: `pypi:1.0.0`,
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
          });

          await run(`install`);

          const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));

          expect(cacheEntries.some(entry => entry.includes(`pypi-extra-forwarder-pypi-1.0.0`))).toEqual(true);
          expect(cacheEntries.some(entry => entry.includes(`pypi-extra-provider-pypi-1.0.0`))).toEqual(true);
          expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.1.0`))).toEqual(true);
        },
      ),
    );

    test(
      `it should reject conflicting PyPI extra requirements for the same dependency`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`pypi-extra-overrides-base`]: `pypi:1.0.0`,
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
          });

          await run(`install`);

          const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));

          expect(cacheEntries.some(entry => entry.includes(`pypi-extra-overrides-base-pypi-1.0.0`))).toEqual(true);
          expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.0.0`))).toEqual(true);
          expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.1.0`))).toEqual(false);

          await xfs.removePromise(ppath.join(path, `.yarn/cache`));
          await xfs.removePromise(ppath.join(path, `yarn.lock` as any));

          await xfs.writeJsonPromise(ppath.join(path, `package.json` as any), {
            dependencies: {
              [`pypi-extra-overrides-base`]: `pypi:1.0.0#extras=feature`,
            },
          });

          await expect(run(`install`)).rejects.toThrow();
        },
      ),
    );

    test(
      `it should intersect overlapping PyPI extra requirements for the same dependency`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`pypi-extra-narrows-base`]: `pypi:1.0.0#extras=feature`,
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
          });

          await run(`install`);

          const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));

          expect(cacheEntries.some(entry => entry.includes(`pypi-extra-narrows-base-pypi-1.0.0`))).toEqual(true);
          expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.0.0`))).toEqual(true);
          expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.1.0`))).toEqual(false);
        },
      ),
    );

    test(
      `it should union multiple requested PyPI extras from range parameters`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`pypi-extra-provider`]: `pypi:1.0.0#extras=feature%2Ctools`,
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
          });

          await run(`install`);

          const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));

          expect(cacheEntries.some(entry => entry.includes(`pypi-extra-provider-pypi-1.0.0`))).toEqual(true);
          expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.1.0`))).toEqual(true);
          expect(cacheEntries.some(entry => entry.includes(`pypi-entry-points-pypi-1.0.0`))).toEqual(true);
        },
      ),
    );

    testIf(
      `venvLinker`,
      `it should resolve PyPI extras through venv islands`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/island-ws`]: {
            name: `island-ws`,
            version: `1.0.0`,
            dependencies: {
              [`pypi-extra-forwarder`]: `pypi:1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
            unstableIslands: {
              main: {
                workspaces: [`island-ws`],
                linker: `venv`,
              },
            },
          });
          await yarn.setWorkspaceEcosystem(path, [`island-ws`], `pypi`);

          await run(`install`);

          await expect(sitePackagesHas(path, `packages/island-ws`, `pypi_no_deps/__init__.py`)).resolves.toEqual(true);
        },
      ),
    );

    test(
      `it should reject conflicting PyPI extra requirements through venv islands`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/island-ws`]: {
            name: `island-ws`,
            version: `1.0.0`,
            dependencies: {
              [`pypi-extra-overrides-base`]: `pypi:1.0.0#extras=feature`,
            },
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
            unstableIslands: {
              main: {
                workspaces: [`island-ws`],
                linker: `venv`,
              },
            },
          });
          await yarn.setWorkspaceEcosystem(path, [`island-ws`], `pypi`);

          await expect(run(`install`)).rejects.toThrow();
        },
      ),
    );

    testIf(
      `venvLinker`,
      `it should keep base dependencies when a deeper transitive dependency later requests PyPI extras`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          [`packages/island-ws`]: {
            name: `island-ws`,
            version: `1.0.0`,
            dependencies: {
              [`pypi-base-with-base-forwarder`]: `pypi:1.0.0`,
              [`pypi-extra-with-base-chain-forwarder`]: `pypi:1.0.0`,
            },
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
            unstableIslands: {
              main: {
                workspaces: [`island-ws`],
                linker: `venv`,
              },
            },
          });
          await yarn.setWorkspaceEcosystem(path, [`island-ws`], `pypi`);

          await run(`install`);

          await expect(sitePackagesHas(path, `packages/island-ws`, `pypi_entry_points/__init__.py`)).resolves.toEqual(true);
          await expect(sitePackagesHas(path, `packages/island-ws`, `pypi_no_deps/__init__.py`)).resolves.toEqual(true);
        },
      ),
    );

    test(
      `it should support running install twice with a comma-separated PyPI range`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`pypi-no-deps`]: `pypi:>=1.0.0,<2.0.0`,
          },
        },
        async ({path, run}) => {
          const registryUrl = await tests.startPackageServer();

          await yarn.writeConfiguration(path, {
            pypiRegistryServer: `${registryUrl}/simple/`,
          });

          for (let i = 0; i < 2; i++) {
            await run(`install`);
          }
        },
      ),
    );
  });
});
