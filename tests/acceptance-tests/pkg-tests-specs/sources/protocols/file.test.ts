import {xfs, PortablePath, ppath} from '@yarnpkg/fslib';

const {
  fs: {packToFile},
  tests: {getPackageArchivePath},
} = require(`pkg-tests-core`);

describe(`Protocols`, () => {
  describe(`file:`, () => {
    test(
      `it should update the cache when a file:./folder reference gets updated`,
      makeTemporaryEnv({
        dependencies: {
          [`pkg`]: `file:./folder`,
        },
      }, async ({path, run, source}) => {
        await xfs.mkdirPromise(`${path}/folder` as PortablePath);

        await xfs.writeJsonPromise(`${path}/folder/package.json` as PortablePath, {
          name: `pkg`,
          version: `1.0.0`,
        });

        await xfs.writeFilePromise(`${path}/folder/index.js` as PortablePath, `
          module.exports = 42;
        `);

        await run(`install`);

        await xfs.writeFilePromise(`${path}/folder/index.js` as PortablePath, `
          module.exports = 100;
        `);

        await run(`install`);

        await expect(source(`require('pkg')`)).resolves.toEqual(100);
      }),
    );

    test(
      `it should ignore unrelated \`requirements\` fields in file:./folder manifests`,
      makeTemporaryEnv({
        dependencies: {
          [`pkg`]: `file:./folder`,
        },
      }, async ({path, run, source}) => {
        await xfs.mkdirPromise(`${path}/folder` as PortablePath);

        await xfs.writeJsonPromise(`${path}/folder/package.json` as PortablePath, {
          name: `pkg`,
          version: `1.0.0`,
          requirements: {os: `any`},
        });

        await xfs.writeFilePromise(`${path}/folder/index.js` as PortablePath, `
          module.exports = 42;
        `);

        await run(`install`);

        await expect(source(`require('pkg')`)).resolves.toEqual(42);
      }),
    );

    test(
      `it should reuse a file:./folder cache entry when the cache is immutable`,
      makeTemporaryEnv({
        dependencies: {
          [`pkg`]: `file:./folder`,
        },
      }, async ({path, run, source}) => {
        await xfs.mkdirPromise(`${path}/folder` as PortablePath);

        await xfs.writeJsonPromise(`${path}/folder/package.json` as PortablePath, {
          name: `pkg`,
          version: `1.0.0`,
        });

        await xfs.writeFilePromise(`${path}/folder/index.js` as PortablePath, `
          module.exports = 42;
        `);

        await run(`install`);
        await run(`install`, `--immutable-cache`);

        await expect(source(`require('pkg')`)).resolves.toEqual(42);
      }),
    );

    test(
      `it should update the cache when a file:./file.tgz reference gets updated`,
      makeTemporaryEnv({
        dependencies: {
          [`pkg`]: `file:./pkg.tgz`,
        },
      }, async ({path, run, source}) => {
        const noDeps1 = await getPackageArchivePath(`no-deps`, `1.0.0`);
        const noDeps2 = await getPackageArchivePath(`no-deps`, `2.0.0`);

        const destination = ppath.join(path, `pkg.tgz`);

        await xfs.copyPromise(destination, noDeps1);
        await run(`install`);
        await expect(source(`require('pkg/package.json')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.0.0`,
        });

        await xfs.copyPromise(destination, noDeps2);
        await run(`install`);
        await expect(source(`require('pkg/package.json')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `2.0.0`,
        });
      }),
    );

    test(
      `it should reuse a file:./file.tgz cache entry when the cache is immutable`,
      makeTemporaryEnv({
        dependencies: {
          [`pkg`]: `file:./pkg.tgz`,
        },
      }, async ({path, run, source}) => {
        const noDeps = await getPackageArchivePath(`no-deps`, `1.0.0`);
        const destination = ppath.join(path, `pkg.tgz`);

        await xfs.copyPromise(destination, noDeps);

        await run(`install`);
        await run(`install`, `--immutable-cache`);

        await expect(source(`require('pkg/package.json')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it should reject archives with paths that only differ by case`,
      makeTemporaryEnv({
        dependencies: {
          [`pkg`]: `file:./pkg.tgz`,
        },
      }, async ({path, run}) => {
        // The first segment of the archive paths is stripped, so the
        // files of two separate folders end up in `lib` and `Lib`;
        // this fixture can be written on case-insensitive filesystems too
        const fixture = ppath.join(path, `fixture`);

        await xfs.mkdirPromise(ppath.join(fixture, `first/lib`), {recursive: true});
        await xfs.mkdirPromise(ppath.join(fixture, `second/Lib`), {recursive: true});

        await xfs.writeJsonPromise(ppath.join(fixture, `first/package.json`), {
          name: `pkg`,
          version: `1.0.0`,
        });

        await xfs.writeFilePromise(ppath.join(fixture, `first/lib/a.js`), ``);
        await xfs.writeFilePromise(ppath.join(fixture, `second/Lib/b.js`), ``);

        await packToFile(ppath.join(path, `pkg.tgz`), fixture, {});

        await expect(run(`install`)).rejects.toThrow(/contains paths that only differ by case/);
      }),
    );

    // Other platforms default to case-insensitive filesystems, where
    // the fixture itself couldn't be written
    if (process.platform === `linux`) {
      test(
        `it should reject packages with paths that only differ by case`,
        makeTemporaryEnv({
          dependencies: {
            [`pkg`]: `file:./folder`,
          },
        }, async ({path, run}) => {
          await xfs.mkdirPromise(`${path}/folder/lib` as PortablePath, {recursive: true});
          await xfs.mkdirPromise(`${path}/folder/Lib` as PortablePath);

          await xfs.writeJsonPromise(`${path}/folder/package.json` as PortablePath, {
            name: `pkg`,
            version: `1.0.0`,
          });

          await xfs.writeFilePromise(`${path}/folder/lib/a.js` as PortablePath, ``);
          await xfs.writeFilePromise(`${path}/folder/Lib/b.js` as PortablePath, ``);

          await expect(run(`install`)).rejects.toThrow(/contains paths that only differ by case/);
        }),
      );
    }
  });
});
