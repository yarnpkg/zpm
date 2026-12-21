import {Filename, PortablePath, ppath, xfs} from '@yarnpkg/fslib';
import {tests, yarn}                        from 'pkg-tests-core';

const linuxSystem = {
  YARN_CPU_OVERRIDE: `x64`,
  YARN_OS_OVERRIDE: `linux`,
  YARN_LIBC_OVERRIDE: `glibc`,
};

const lazyNode = {
  [`@yarnpkg/node`]: {
    lazy: true,
  },
};

// What a fresh clone of the project looks like: the lockfile, but nothing
// installed and an empty cache (the tests don't use the global one)
async function simulateFreshClone(path: PortablePath) {
  await xfs.removePromise(ppath.join(path, `.yarn`));
  await xfs.removePromise(ppath.join(path, `node_modules`));

  for (const file of await xfs.readdirPromise(path)) {
    if (file.startsWith(`.pnp.`)) {
      await xfs.removePromise(ppath.join(path, file));
    }
  }
}

async function isCached(path: PortablePath, slug: string) {
  const cachePath = ppath.join(path, `.yarn/cache`);
  if (!xfs.existsSync(cachePath))
    return false;

  return (await xfs.readdirPromise(cachePath)).some(file => file.startsWith(`${slug}-`));
}

describe(`Features`, () => {
  describe(`Lazy dependencies`, () => {
    test(
      `it should download the lazy packages when they're added to the project`,
      makeTemporaryEnv({
        dependencies: {
          [`has-bin-entries`]: `1.0.0`,
        },
        dependenciesMeta: {
          [`has-bin-entries`]: {
            lazy: true,
          },
        },
      }, async ({path, run}) => {
        await run(`install`);

        // So that the lockfile records its checksum
        await expect(isCached(path, `has-bin-entries-npm-1.0.0`)).resolves.toEqual(true);

        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));
        expect(lockfile.entries[`has-bin-entries@npm:1.0.0`].checksum).toEqual(expect.any(String));
      }),
    );

    test(
      `it should download the platform-specific lazy packages when they're added to the project`,
      makeTemporaryEnv({
        dependencies: {
          [`@yarnpkg/node`]: `builtin:^21.0.0`,
        },
        dependenciesMeta: lazyNode,
      }, async ({path, run}) => {
        await run(`install`, {env: linuxSystem});

        // Like any other package, the lockfile records the checksums of the
        // per-platform builds, which they have to be downloaded for
        await expect(isCached(path, `@yarnpkg-node-linux-x64-builtin-21.0.0`)).resolves.toEqual(true);

        await expect(run(`node`, `--version`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v21.0.0-linux-x64\n`,
        });
      }),
    );

    test(
      `it should only download the lazy packages of a fresh clone when their binaries are called`,
      makeTemporaryEnv({
        dependencies: {
          [`@yarnpkg/node`]: `builtin:^21.0.0`,
        },
        dependenciesMeta: lazyNode,
        scripts: {
          [`check-version`]: `node --version`,
        },
      }, async ({path, run}) => {
        await run(`install`, {env: linuxSystem});

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);

        await simulateFreshClone(path);
        await run(`install`, {env: linuxSystem});

        await expect(isCached(path, `@yarnpkg-node-linux-x64-builtin-21.0.0`)).resolves.toEqual(false);

        await expect(run(`check-version`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v21.0.0-linux-x64\n`,
        });

        await expect(isCached(path, `@yarnpkg-node-linux-x64-builtin-21.0.0`)).resolves.toEqual(true);

        // Downloading the package doesn't change the lockfile
        await expect(xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`)).resolves.toEqual(lockfile);

        // Once downloaded, the binary is used as-is
        await expect(run(`node`, `--version`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v21.0.0-linux-x64\n`,
        });
      }),
    );

    test(
      `it should install the lazy packages it finds in the cache`,
      makeTemporaryEnv({
        dependencies: {
          [`@yarnpkg/node`]: `builtin:^21.0.0`,
        },
        dependenciesMeta: lazyNode,
      }, async ({path, run}) => {
        await run(`install`, `--fetch-lazy`, {env: linuxSystem});

        // The cache is kept, but nothing else
        await xfs.removePromise(ppath.join(path, `.yarn/unplugged`));
        await xfs.removePromise(ppath.join(path, `.yarn/install-state.gz`));
        await xfs.removePromise(ppath.join(path, Filename.pnpCjs));

        await run(`install`, {env: linuxSystem});

        const unplugged = await xfs.readdirPromise(ppath.join(path, `.yarn/unplugged`));
        expect(unplugged.some(folder => folder.startsWith(`@yarnpkg-node-linux-x64-builtin-21.0.0-`))).toEqual(true);
      }),
    );

    test(
      `it should download the lazy packages with --fetch-lazy`,
      makeTemporaryEnv({
        dependencies: {
          [`@yarnpkg/node`]: `builtin:^21.0.0`,
        },
        dependenciesMeta: lazyNode,
      }, async ({path, run}) => {
        await run(`install`, {env: linuxSystem});

        await simulateFreshClone(path);
        await run(`install`, `--fetch-lazy`, {env: linuxSystem});

        await expect(isCached(path, `@yarnpkg-node-linux-x64-builtin-21.0.0`)).resolves.toEqual(true);
      }),
    );

    test(
      `it should download the lazy packages from the build scripts that need them, during the install`,
      makeTemporaryEnv({
        dependencies: {
          [`dep`]: `file:./dep`,
        },
        dependenciesMeta: lazyNode,
      }, async ({path, run}) => {
        await xfs.mkdirpPromise(ppath.join(path, `dep`));
        await xfs.writeJsonPromise(ppath.join(path, `dep/package.json`), {
          name: `dep`,
          version: `1.0.0`,
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^21.0.0`,
          },
          scripts: {
            postinstall: `node --version > "$PROJECT_CWD/node-version.txt"`,
          },
        });

        await yarn.writeConfiguration(path, {
          nodeLinker: `node-modules`,
        });

        await run(`install`, {env: linuxSystem});

        await simulateFreshClone(path);
        await xfs.removePromise(ppath.join(path, `node-version.txt`));

        await run(`install`, {env: linuxSystem});

        await expect(xfs.readFilePromise(ppath.join(path, `node-version.txt`), `utf8`)).resolves.toEqual(`node-v21.0.0-linux-x64\n`);
      }),
    );

    test(
      `it should download the lazy packages when asked for the path of their binaries`,
      makeTemporaryEnv({
        dependencies: {
          [`@yarnpkg/node`]: `builtin:^21.0.0`,
        },
        dependenciesMeta: lazyNode,
      }, async ({path, run}) => {
        await run(`install`, {env: linuxSystem});

        await simulateFreshClone(path);
        await run(`install`, {env: linuxSystem});

        const {stdout} = await run(`bin`, `node`, {env: linuxSystem});
        expect(xfs.existsSync(stdout.trim() as PortablePath)).toEqual(true);
      }),
    );

    test(
      `it should support lazy npm packages`,
      makeTemporaryEnv({
        dependencies: {
          [`has-bin-entries`]: `1.0.0`,
        },
        dependenciesMeta: {
          [`has-bin-entries`]: {
            lazy: true,
          },
        },
      }, async ({path, run}) => {
        await run(`install`);

        // The binaries are listed in the lockfile, since lazy packages
        // expose them before being downloaded
        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));
        expect(lockfile.entries[`has-bin-entries@npm:1.0.0`].resolution.bin).toMatchObject({
          [`has-bin-entries`]: `bin.js`,
          [`has-bin-entries-with-require`]: `bin-with-require.js`,
        });

        await simulateFreshClone(path);
        await run(`install`);

        await expect(isCached(path, `has-bin-entries-npm-1.0.0`)).resolves.toEqual(false);

        // The binary can require the dependencies of its package
        await expect(run(`has-bin-entries-with-require`)).resolves.toMatchObject({
          stdout: `no-deps\n1.0.0\n`,
        });

        await expect(run(`has-bin-entries`, `foo`, `bar`)).resolves.toMatchObject({
          stdout: `foo\nbar\n`,
        });

        await expect(isCached(path, `has-bin-entries-npm-1.0.0`)).resolves.toEqual(true);
      }),
    );

    test(
      `it should download the lazy packages whose checksum was computed on older archives`,
      makeTemporaryEnv({
        dependencies: {
          [`has-bin-entries`]: `1.0.0`,
        },
        dependenciesMeta: {
          [`has-bin-entries`]: {
            lazy: true,
          },
        },
      }, async ({path, run}) => {
        await run(`install`);

        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));
        const {checksum} = lockfile.entries[`has-bin-entries@npm:1.0.0`];

        // A lockfile written before the archives were last changed (version
        // 11 predates the alignment of their files), whose checksums don't
        // match the archives we build anymore
        await xfs.writeJsonPromise(ppath.join(path, Filename.lockfile), {
          ...lockfile,
          __metadata: {version: 11},
          entries: {
            ...lockfile.entries,
            [`has-bin-entries@npm:1.0.0`]: {
              ...lockfile.entries[`has-bin-entries@npm:1.0.0`],
              checksum: checksum.replace(/./g, `0`),
            },
          },
        });

        await simulateFreshClone(path);
        await run(`install`);

        await expect(run(`has-bin-entries`, `foo`, `bar`)).resolves.toMatchObject({
          stdout: `foo\nbar\n`,
        });

        const newLockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));
        expect(newLockfile.entries[`has-bin-entries@npm:1.0.0`].checksum).toEqual(checksum);
      }),
    );

    test(
      `it should support lazy npm packages with the node-modules linker`,
      makeTemporaryEnv({
        dependencies: {
          [`has-bin-entries`]: `1.0.0`,
        },
        dependenciesMeta: {
          [`has-bin-entries`]: {
            lazy: true,
          },
        },
      }, async ({path, run, source}) => {
        await yarn.writeConfiguration(path, {
          nodeLinker: `node-modules`,
        });

        await run(`install`);

        await simulateFreshClone(path);
        await run(`install`);

        await expect(isCached(path, `has-bin-entries-npm-1.0.0`)).resolves.toEqual(false);

        // The install keeps the folder of the package for when it's needed
        expect(xfs.existsSync(ppath.join(path, `node_modules/has-bin-entries/package.json`))).toEqual(false);

        await expect(run(`has-bin-entries-with-require`)).resolves.toMatchObject({
          stdout: `no-deps\n1.0.0\n`,
        });

        // The package was extracted where the linker reserved it, so it can
        // be required right away
        expect(xfs.existsSync(ppath.join(path, `node_modules/has-bin-entries/package.json`))).toEqual(true);
        await expect(source(`require('has-bin-entries/package.json').name`)).resolves.toEqual(`has-bin-entries`);

        // The next install links it like any other package, and keeps it
        await run(`install`);
        expect(xfs.existsSync(ppath.join(path, `node_modules/has-bin-entries/package.json`))).toEqual(true);
        expect(xfs.existsSync(ppath.join(path, `.yarn/ignore/lazy`))).toEqual(false);
      }),
    );

    test(
      `it should support lazy npm packages with the pnpm linker`,
      makeTemporaryEnv({
        dependencies: {
          [`has-bin-entries`]: `1.0.0`,
        },
        dependenciesMeta: {
          [`has-bin-entries`]: {
            lazy: true,
          },
        },
      }, async ({path, run}) => {
        await yarn.writeConfiguration(path, {
          nodeLinker: `pnpm`,
        });

        await run(`install`);

        await simulateFreshClone(path);
        await run(`install`);

        await expect(isCached(path, `has-bin-entries-npm-1.0.0`)).resolves.toEqual(false);

        await expect(run(`has-bin-entries-with-require`)).resolves.toMatchObject({
          stdout: `no-deps\n1.0.0\n`,
        });

        // Installs keep it from then on
        await run(`install`);

        await expect(run(`has-bin-entries`, `foo`)).resolves.toMatchObject({
          stdout: `foo\n`,
        });
      }),
    );

    test(
      `it should keep the lazy packages it downloaded across installs`,
      makeTemporaryEnv({
        dependencies: {
          [`@yarnpkg/node`]: `builtin:^21.0.0`,
        },
        dependenciesMeta: lazyNode,
      }, async ({path, run}) => {
        await run(`install`, {env: linuxSystem});

        await simulateFreshClone(path);
        await run(`install`, {env: linuxSystem});
        await run(`node`, `--version`, {env: linuxSystem});

        const unpluggedBefore = await xfs.readdirPromise(ppath.join(path, `.yarn/unplugged`));

        await run(`install`, {env: linuxSystem});
        await run(`install`, `--force`, {env: linuxSystem});

        await expect(xfs.readdirPromise(ppath.join(path, `.yarn/unplugged`))).resolves.toEqual(unpluggedBefore);

        await expect(run(`node`, `--version`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v21.0.0-linux-x64\n`,
        });
      }),
    );

    test(
      `it should only download a lazy package once when its binaries are called in parallel`,
      makeTemporaryEnv({
        dependencies: {
          [`@yarnpkg/node`]: `builtin:^21.0.0`,
        },
        dependenciesMeta: lazyNode,
        scripts: {
          [`parallel-calls`]: `node --version & node --version & node --version & wait`,
        },
      }, async ({path, run}) => {
        await run(`install`, {env: linuxSystem});

        await simulateFreshClone(path);
        await run(`install`, {env: linuxSystem});

        const downloadCount = tests.getNodeDistDownloadCount(`node-v21.0.0-linux-x64`);

        await expect(run(`parallel-calls`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v21.0.0-linux-x64\n`.repeat(3),
        });

        expect(tests.getNodeDistDownloadCount(`node-v21.0.0-linux-x64`) - downloadCount).toEqual(1);
      }),
    );
  });
});
