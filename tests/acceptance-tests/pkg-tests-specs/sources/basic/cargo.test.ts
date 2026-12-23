import {Filename, PortablePath, ppath, xfs} from '@yarnpkg/fslib';
import {tests, yarn}                        from 'pkg-tests-core';

async function readLockfile(path: PortablePath) {
  return JSON.parse(await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`));
}

/**
 * The packages of the lockfile, and what they depend on.
 */
async function getLockedPackages(path: PortablePath) {
  const lockfile = await readLockfile(path);

  return Object.fromEntries(Object.values<any>(lockfile.entries ?? {}).map(entry => {
    return [entry.resolution.resolution, entry.resolution.dependencies ?? {}];
  }));
}

async function setupCargoRegistry(path: PortablePath) {
  const registryUrl = await tests.startPackageServer();

  await yarn.writeConfiguration(path, {
    cargoRegistryServer: `${registryUrl}/cargo/`,
  });

  return registryUrl;
}

describe(`Protocols`, () => {
  describe(`cargo:`, () => {
    test(
      `it should resolve a crate to the highest version its requirement accepts that isn't yanked`,
      makeTemporaryEnv({
        dependencies: {
          [`cargo-no-deps`]: `cargo:1.0`,
        },
      }, async ({path, run}) => {
        await setupCargoRegistry(path);

        await run(`install`);

        // 1.2.0 is yanked, and the prereleases of 2.0.0 aren't accepted
        await expect(getLockedPackages(path)).resolves.toMatchObject({
          [`cargo-no-deps@cargo:1.1.0`]: {},
        });

        // The requirement is stored as Cargo reads it
        const lockfile = await readLockfile(path);
        expect(lockfile.entries[`cargo-no-deps@cargo:^1.0`].resolution.resolution).toEqual(`cargo-no-deps@cargo:1.1.0`);
      }),
    );

    test(
      `it should not pick yanked versions`,
      makeTemporaryEnv({
        dependencies: {
          [`cargo-no-deps`]: `cargo:=1.2.0`,
        },
      }, async ({path, run}) => {
        await setupCargoRegistry(path);

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
        });
      }),
    );

    test(
      `it should keep the build metadata of the versions`,
      makeTemporaryEnv({
        dependencies: {
          [`cargo-build-metadata`]: `cargo:300`,
        },
      }, async ({path, run}) => {
        await setupCargoRegistry(path);

        await run(`install`);

        await expect(getLockedPackages(path)).resolves.toHaveProperty([`cargo-build-metadata@cargo:300.5.0+3.5.0`]);
      }),
    );

    test(
      `it should depend on the normal and build dependencies of a crate, with the features they ask for`,
      makeTemporaryEnv({
        dependencies: {
          [`cargo-one-dep`]: `cargo:1.0.0`,
        },
      }, async ({path, run}) => {
        await setupCargoRegistry(path);

        await run(`install`);

        const packages = await getLockedPackages(path);

        // The normal dependency doesn't want the default features, but the
        // build dependency does
        expect(packages[`cargo-one-dep@cargo:1.0.0`]).toEqual({
          [`cargo-no-deps`]: `cargo:^1.0#features=std`,
        });

        // Development and optional dependencies are left out
        expect(Object.keys(packages).filter(locator => locator.includes(`@cargo:`)).sort()).toEqual([
          `cargo-no-deps@cargo:1.1.0`,
          `cargo-one-dep@cargo:1.0.0`,
        ]);
      }),
    );

    test(
      `it should support the dependencies a crate renames`,
      makeTemporaryEnv({
        dependencies: {
          [`cargo-renamed-dep`]: `cargo:1.0.0`,
        },
      }, async ({path, run}) => {
        await setupCargoRegistry(path);

        await run(`install`);

        const packages = await getLockedPackages(path);

        expect(packages[`cargo-renamed-dep@cargo:1.0.0`]).toEqual({
          [`renamed`]: `cargo:cargo-no-deps@=1.0.0`,
        });

        expect(packages).toHaveProperty([`cargo-no-deps@cargo:1.0.0`]);
      }),
    );

    test(
      `it should store the files of the crates in the cache`,
      makeTemporaryEnv({
        dependencies: {
          [`cargo-no-deps`]: `cargo:1.0`,
        },
      }, async ({path, run}) => {
        await setupCargoRegistry(path);

        await run(`install`);

        const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
        const crateArchive = cacheEntries.find(entry => entry.startsWith(`cargo-no-deps-cargo-1.1.0-`) && entry.endsWith(`.zip`));

        expect(crateArchive).toBeDefined();

        // The files of the crate are at the root of the archive
        const archive = await xfs.readFilePromise(ppath.join(path, `.yarn/cache`, crateArchive!));
        expect(archive.includes(`Cargo.toml`)).toBe(true);
        expect(archive.includes(`cargo-no-deps-1.1.0/`)).toBe(false);
      }),
    );

    test(
      `it should install again from the lockfile without downloading the crates again`,
      makeTemporaryEnv({
        dependencies: {
          [`cargo-one-dep`]: `cargo:1.0.0`,
        },
      }, async ({path, run}) => {
        await setupCargoRegistry(path);

        await run(`install`);

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);
        const downloads = tests.cargoDownloadRequests.length;

        await run(`install`, `--immutable`);

        expect(tests.cargoDownloadRequests.length).toEqual(downloads);
        await expect(xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`)).resolves.toEqual(lockfile);
      }),
    );

    test(
      `it should report the crates that aren't in the index`,
      makeTemporaryEnv({
        dependencies: {
          [`cargo-does-not-exist`]: `cargo:1.0`,
        },
      }, async ({path, run}) => {
        await setupCargoRegistry(path);

        await expect(run(`install`)).rejects.toMatchObject({
          stdout: expect.stringContaining(`Crate cargo-does-not-exist isn't in the index`),
        });
      }),
    );

    test(
      `it should report the crates whose name only differs by its case from one of the index`,
      makeTemporaryEnv({
        dependencies: {
          [`Cargo-No-Deps`]: `cargo:1.0`,
        },
      }, async ({path, run}) => {
        await setupCargoRegistry(path);

        await expect(run(`install`)).rejects.toMatchObject({
          stdout: expect.stringContaining(`Crate Cargo-No-Deps isn't in the index; its name is cargo-no-deps`),
        });
      }),
    );

    test(
      `it should refuse the archives that don't have the checksum of the index`,
      makeTemporaryEnv({
        dependencies: {
          [`cargo-bad-checksum`]: `cargo:1.0.0`,
        },
      }, async ({path, run}) => {
        await setupCargoRegistry(path);

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
        });

        const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`)).catch(() => []);
        expect(cacheEntries.some(entry => entry.startsWith(`cargo-bad-checksum-`))).toBe(false);
      }),
    );
  });
});
