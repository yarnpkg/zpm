import {Filename, ppath, xfs} from '@yarnpkg/fslib';
import {tests}                from 'pkg-tests-core';

const {RequestType, startRegistryRecording} = tests;

// The packages whose metadata Yarn asked the registry for while running `fn`
const getMetadataRequests = async (fn: () => Promise<void>) => {
  const recording = await startRegistryRecording(fn);

  return recording.flatMap(request => request.type === RequestType.PackageInfo
    ? [request.scope ? `${request.scope}/${request.localName}` : request.localName]
    : []);
};

describe(`Features`, () => {
  describe(`Resolution cache`, () => {
    test(
      `it should use a cache metadata when resolving fixed versions`,
      makeTemporaryEnv({}, {
        enableGlobalCache: false,
      }, async ({path, run, source}) => {
        await run(`add`, `no-deps@2.0.0`);

        await xfs.removePromise(ppath.join(path, Filename.lockfile));

        // We now hide any version other than 1.0.0 from the registry. If the
        // install passes, it means that Yarn read the metadata from the cache rather
        // than the registry, as we wanted.

        await tests.setPackageWhitelist(new Map([
          [`no-deps`, new Set([`1.0.0`])],
        ]), async () => {
          await run(`install`);
        });
      }),
    );

    test(
      `it should properly separate the disk metadata cache from the network metadata cache`,
      makeTemporaryEnv({}, {
        enableGlobalCache: false,
      }, async ({path, run, source}) => {
        await tests.setPackageWhitelist(new Map([
          [`no-deps`, new Set([`1.0.0`])],
        ]), async () => {
          await run(`add`, `no-deps@1.0.0`);
        });

        await xfs.removePromise(ppath.join(path, Filename.lockfile));

        // At this point, no-deps has been added into the metadata cache, but only
        // with the 1.0.0 version. The metadata cache isn't aware of other versions.

        // Now, we need a way to force the resolution cache to be used before resolving
        // a version that it isn't aware of. To that end, we create a package.json with
        // a dependency on one-fixed-dep@2, and we run 'yarn add no-dep@1.0.0'. This
        // ensure that Yarn will run getCandidate on no-deps@1.0.0 first (because it's
        // required before adding it to the package.json), and no-deps@2.0.0 later.

        await xfs.writeFilePromise(ppath.join(path, Filename.manifest), JSON.stringify({
          dependencies: {
            [`one-fixed-dep`]: `2.0.0`,
          },
        }));

        await run(`add`, `no-deps@1.0.0`);
      }),
    );

    describe(`Metadata younger than npmMinimalAgeGate`, () => {
      test(
        `it should resolve semver ranges from the metadata cache without asking the registry`,
        makeTemporaryEnv({}, {
          npmMinimalAgeGate: `1d`,
        }, async ({path, run, source}) => {
          await run(`add`, `one-fixed-dep@^1.0.0`);

          await xfs.removePromise(ppath.join(path, Filename.lockfile));

          // The versions published since the metadata was fetched would be
          // too young for the gate, so the cached metadata is enough
          await expect(getMetadataRequests(async () => {
            await run(`install`);
          })).resolves.toEqual([]);

          await expect(source(`require('one-fixed-dep')`)).resolves.toMatchObject({
            name: `one-fixed-dep`,
            version: `1.0.0`,
          });
        }),
      );

      test(
        `it should keep applying npmTrustPolicy to the metadata cache`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `^1.0.0`},
        }, {
          npmMinimalAgeGate: `1d`,
          npmTrustPolicy: `no-downgrade`,
        }, async ({path, run, source}) => {
          await run(`install`);

          await xfs.removePromise(ppath.join(path, Filename.lockfile));

          // The cached metadata must have kept the trust evidence: without
          // the trusted publisher of 1.0.0, 1.1.0 wouldn't be a downgrade
          await expect(getMetadataRequests(async () => {
            await run(`install`);
          })).resolves.toEqual([]);

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            name: `trust-downgrade`,
            version: `1.0.0`,
          });
        }),
      );

      test(
        `it should ask the registry when the cached metadata has no version matching the range`,
        makeTemporaryEnv({}, {
          npmMinimalAgeGate: `1d`,
        }, async ({path, run, source}) => {
          await tests.setPackageWhitelist(new Map([
            [`no-deps`, new Set([`1.0.0`])],
          ]), async () => {
            await run(`add`, `no-deps@^1.0.0`);
          });

          await xfs.removePromise(ppath.join(path, Filename.lockfile));

          await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
            dependencies: {
              [`no-deps`]: `^2.0.0`,
            },
          });

          await expect(getMetadataRequests(async () => {
            await run(`install`);
          })).resolves.toEqual([`no-deps`]);

          await expect(source(`require('no-deps')`)).resolves.toMatchObject({
            name: `no-deps`,
            version: `2.0.0`,
          });
        }),
      );

      test(
        `it should ask the registry for the packages listed in npmPreapprovedPackages`,
        makeTemporaryEnv({}, {
          npmMinimalAgeGate: `1d`,
          npmPreapprovedPackages: [`no-deps@^2.0.0`],
        }, async ({path, run}) => {
          await run(`add`, `no-deps@^1.0.0`);

          await xfs.removePromise(ppath.join(path, Filename.lockfile));

          await expect(getMetadataRequests(async () => {
            await run(`install`);
          })).resolves.toEqual([`no-deps`]);
        }),
      );

      test(
        `it should ask the registry for the packages without release dates`,
        makeTemporaryEnv({}, {
          npmMinimalAgeGate: `1d`,
        }, async ({path, run}) => {
          await run(`add`, `no-time-deps@^1.0.0`);

          await xfs.removePromise(ppath.join(path, Filename.lockfile));

          await expect(getMetadataRequests(async () => {
            await run(`install`);
          })).resolves.toEqual([`no-time-deps`]);
        }),
      );

      test(
        `it should ask the registry when resolving tags`,
        makeTemporaryEnv({}, {
          npmMinimalAgeGate: `1d`,
        }, async ({path, run}) => {
          await run(`add`, `no-deps@^1.0.0`);

          await xfs.removePromise(ppath.join(path, Filename.lockfile));

          await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
            dependencies: {
              [`no-deps`]: `latest`,
            },
          });

          await expect(getMetadataRequests(async () => {
            await run(`install`);
          })).resolves.toEqual([`no-deps`]);
        }),
      );

      test(
        `it should ask the registry once the metadata is older than npmMinimalAgeGate`,
        makeTemporaryEnv({}, {
          npmMinimalAgeGate: `2s`,
        }, async ({path, run}) => {
          await run(`add`, `no-deps@^1.0.0`);

          await xfs.removePromise(ppath.join(path, Filename.lockfile));

          await new Promise(resolve => setTimeout(resolve, 3000));

          await expect(getMetadataRequests(async () => {
            await run(`install`);
          })).resolves.toEqual([`no-deps`]);
        }),
      );

      test(
        `it should ask the registry when the age gate is disabled`,
        makeTemporaryEnv({}, {
          npmMinimalAgeGate: 0,
        }, async ({path, run}) => {
          await run(`add`, `no-deps@^1.0.0`);

          await xfs.removePromise(ppath.join(path, Filename.lockfile));

          await expect(getMetadataRequests(async () => {
            await run(`install`);
          })).resolves.toEqual([`no-deps`]);
        }),
      );
    });
  });
});
