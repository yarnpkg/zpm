import {Filename, PortablePath, ppath, xfs} from '@yarnpkg/fslib';
import {parseSyml}                          from '@yarnpkg/parsers';
import {tests}                              from 'pkg-tests-core';

const {RequestType, startRegistryRecording} = tests;

export {};

describe(`Features`, () => {
  describe(`Pruned native deps`, () => {
    for (const cpu of [`x64`, `x86`]) {
      it(`should only download the dependencies for the current system when systemFetch is lazy (foo-${cpu})`, makeTemporaryEnv({
        dependencies: {
          [`optional-native`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        const recording = await startRegistryRecording(async () => {
          await run(`install`, {
            env: {
              YARN_CPU_OVERRIDE: cpu,
              YARN_OS_OVERRIDE: `foo`,
              YARN_LIBC_OVERRIDE: `none`,
              YARN_SYSTEM_FETCH: `lazy`,
            },
          });
        });

        const tarballRequests = recording.filter(request => {
          return request.type === RequestType.PackageTarball;
        }).sort((a, b) => {
          const aJson = JSON.stringify(a);
          const bJson = JSON.stringify(b);
          return aJson < bJson ? -1 : aJson > bJson ? 1 : 0;
        });

        expect(tarballRequests).toEqual([{
          type: RequestType.PackageTarball,
          localName: `native-foo-${cpu}`,
          version: `1.0.0`,
        }, {
          type: RequestType.PackageTarball,
          localName: `optional-native`,
          version: `1.0.0`,
        }]);
      }));
    }

    for (const libc of [`glibc`, `musl`]) {
      it(`should accept the string form of the os, cpu, and libc fields (${libc})`, makeTemporaryEnv({
        dependencies: {
          [`optional-native-string`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        const recording = await startRegistryRecording(async () => {
          await run(`install`, {
            env: {
              YARN_CPU_OVERRIDE: `x64`,
              YARN_OS_OVERRIDE: `foo`,
              YARN_LIBC_OVERRIDE: libc,
              YARN_SYSTEM_FETCH: `lazy`,
            },
          });
        });

        const tarballRequests = recording.filter(request => {
          return request.type === RequestType.PackageTarball;
        }).sort((a, b) => {
          const aJson = JSON.stringify(a);
          const bJson = JSON.stringify(b);
          return aJson < bJson ? -1 : aJson > bJson ? 1 : 0;
        });

        expect(tarballRequests).toEqual([{
          type: RequestType.PackageTarball,
          localName: `native-string-libc-${libc}`,
          version: `1.0.0`,
        }, {
          type: RequestType.PackageTarball,
          localName: `optional-native-string`,
          version: `1.0.0`,
        }]);
      }));
    }

    it(`should accept the string form of the os, cpu, and libc fields with supportedArchitectures`, makeTemporaryEnv({
      dependencies: {
        [`optional-native-string`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          os: [`foo`],
          cpu: [`x64`],
          libc: [`glibc`],
        },
      });

      const recording = await startRegistryRecording(async () => {
        await run(`install`);
      });

      const tarballRequests = recording.filter(request => {
        return request.type === RequestType.PackageTarball;
      }).sort((a, b) => {
        const aJson = JSON.stringify(a);
        const bJson = JSON.stringify(b);
        return aJson < bJson ? -1 : aJson > bJson ? 1 : 0;
      });

      expect(tarballRequests).toEqual([{
        type: RequestType.PackageTarball,
        localName: `native-string-libc-glibc`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `optional-native-string`,
        version: `1.0.0`,
      }]);

      // The lockfile must still list every variant
      await run(`install`, `--immutable`);
    }));

    it(`should accept the string form of the os, cpu, and libc fields in workspaces`, makeTemporaryEnv({
      os: `foo`,
      cpu: `x64`,
      libc: `glibc`,
    }, async ({path, run, source}) => {
      await run(`install`);
    }));

    const getTarballRequests = (recording: Array<any>) => recording.filter(request => {
      return request.type === RequestType.PackageTarball;
    }).sort((a, b) => {
      const aJson = JSON.stringify(a);
      const bJson = JSON.stringify(b);
      return aJson < bJson ? -1 : aJson > bJson ? 1 : 0;
    }).map(request => {
      return request.localName;
    });

    // Negated entries follow npm: a value must match none of the negated
    // entries, and one of the regular entries if the list contains any
    for (const [os, cpu, libc, expected] of [
      [`foo`, `x64`, `glibc`, [`native-foo-not-bar`, `native-not-musl`]],
      [`bar`, `x86`, `musl`, [`native-not-foo`]],
      [`baz`, `arm64`, `glibc`, [`native-not-foo`, `native-not-musl`, `native-not-x64-x86`]],
    ] as const) {
      it(`should support negated entries in the os, cpu, and libc fields (${os}-${cpu}-${libc})`, makeTemporaryEnv({
        dependencies: {
          [`optional-native-negated`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        const recording = await startRegistryRecording(async () => {
          await run(`install`, {
            env: {
              YARN_CPU_OVERRIDE: cpu,
              YARN_OS_OVERRIDE: os,
              YARN_LIBC_OVERRIDE: libc,
              YARN_SYSTEM_FETCH: `lazy`,
            },
          });
        });

        expect(getTarballRequests(recording)).toEqual([
          ...expected,
          `optional-native-negated`,
        ]);
      }));
    }

    it(`should support negated entries with supportedArchitectures`, makeTemporaryEnv({
      dependencies: {
        [`optional-native-negated`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          os: [`foo`, `bar`],
          cpu: [`x64`],
          libc: [`glibc`],
        },
      });

      const recording = await startRegistryRecording(async () => {
        await run(`install`);
      });

      expect(getTarballRequests(recording)).toEqual([
        `native-foo-not-bar`,
        `native-not-foo`,
        `native-not-musl`,
        `optional-native-negated`,
      ]);
    }));

    it(`should support negated entries with the list form of supportedArchitectures, including the current system`, makeTemporaryEnv({
      dependencies: {
        [`optional-native-negated`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: [{
          os: `current`,
          cpu: `current`,
          libc: `current`,
        }, {
          os: `bar`,
          cpu: `x86`,
          libc: `musl`,
        }],
      });

      const env = {
        YARN_CPU_OVERRIDE: `x64`,
        YARN_OS_OVERRIDE: `foo`,
        YARN_LIBC_OVERRIDE: `glibc`,
      };

      const recording = await startRegistryRecording(async () => {
        await run(`install`, {env});
      });

      expect(getTarballRequests(recording)).toEqual([
        `native-foo-not-bar`,
        `native-not-foo`,
        `native-not-musl`,
        `optional-native-negated`,
      ]);
    }));

    it(`should keep the negated entries in the lockfile`, makeTemporaryEnv({
      dependencies: {
        [`optional-native-negated`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      const env = {
        YARN_CPU_OVERRIDE: `x64`,
        YARN_OS_OVERRIDE: `foo`,
        YARN_LIBC_OVERRIDE: `glibc`,
      };

      await run(`install`, {env});

      const file = parseSyml(await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`));

      const dependencies = tests.FEATURE_CHECKS.jsonLockfile
        ? file.entries
        : file;

      expect(dependencies[`native-not-foo@npm:1.0.0`].resolution.requirements).toEqual({os: [`!foo`]});
      expect(dependencies[`native-not-x64-x86@npm:1.0.0`].resolution.requirements).toEqual({cpu: [`!x64`, `!x86`]});
      expect(dependencies[`native-not-musl@npm:1.0.0`].resolution.requirements).toEqual({libc: [`!musl`]});
      expect(dependencies[`native-foo-not-bar@npm:1.0.0`].resolution.requirements).toEqual({os: [`foo`, `!bar`]});

      // The lockfile doesn't depend on the system it was generated on
      const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);

      await run(`install`, `--immutable`, {
        env: {
          YARN_CPU_OVERRIDE: `x86`,
          YARN_OS_OVERRIDE: `bar`,
          YARN_LIBC_OVERRIDE: `musl`,
        },
      });

      await expect(xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`)).resolves.toEqual(lockfile);

      // Installing again from the lockfile must make the same choices
      // as the resolution did
      await xfs.removePromise(ppath.join(path, `.yarn`));

      const recording = await startRegistryRecording(async () => {
        await run(`install`, `--immutable`, {env});
      });

      expect(getTarballRequests(recording)).toEqual([
        `native-foo-not-bar`,
        `native-not-musl`,
        `optional-native-negated`,
      ]);
    }));

    for (const [os, expected] of [
      [`bar`, true],
      [`foo`, false],
    ] as const) {
      it(`should ${expected ? `install` : `skip`} regular dependencies with negated entries when the system is ${expected ? `included` : `excluded`}`, makeTemporaryEnv({
        dependencies: {
          [`native-not-foo`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          nodeLinker: `node-modules`,
        });

        await run(`install`, {
          env: {
            YARN_OS_OVERRIDE: os,
          },
        });

        expect(xfs.existsSync(ppath.join(path, Filename.nodeModules, `native-not-foo`, Filename.manifest))).toEqual(expected);
      }));
    }

    it(`should resolve all dependencies, regardless of the system`, makeTemporaryEnv({
      dependencies: {
        [`optional-native`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          cpu: [`foo`],
          os: [`x64`],
          libc: [`glibc`],
        },
      });

      await run(`install`);

      const file = parseSyml(await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`));

      const dependencies = tests.FEATURE_CHECKS.jsonLockfile
        ? file.entries
        : file;

      delete dependencies.__metadata;

      // The JSON lockfile doesn't store the workspaces; their manifests
      // are the only place where they're described.
      const workspaceKeys = tests.FEATURE_CHECKS.jsonLockfile
        ? []
        : [expect.stringMatching(/^root-workspace.*/)];

      expect(Object.keys(dependencies)).toEqual(expect.arrayContaining([
        `native-bar-x64@npm:1.0.0`,
        `native-foo-x64@npm:1.0.0`,
        `native-foo-x86@npm:1.0.0`,
        `native-libc-glibc@npm:1.0.0`,
        `native-libc-musl@npm:1.0.0`,
        `optional-native@npm:1.0.0`,
        ...workspaceKeys,
      ]));
      expect(Object.keys(dependencies)).toHaveLength(6 + workspaceKeys.length);
    }));

    it(`shouldn't fetch packages that it won't need`, makeTemporaryEnv({
      dependencies: {
        [`optional-native`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          os: [`foo`],
          cpu: [`x64`],
          libc: [`glibc`],
        },
      });

      const recording = await startRegistryRecording(async () => {
        await run(`install`);
      });

      const tarballRequests = recording.filter(request => {
        return request.type === RequestType.PackageTarball;
      }).sort((a, b) => {
        const aJson = JSON.stringify(a);
        const bJson = JSON.stringify(b);
        return aJson < bJson ? -1 : aJson > bJson ? 1 : 0;
      });

      expect(tarballRequests).toEqual([{
        type: RequestType.PackageTarball,
        localName: `native-foo-x64`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `native-libc-glibc`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `optional-native`,
        version: `1.0.0`,
      }]);
    }));

    it(`should overfetch if requested to do so`, makeTemporaryEnv({
      dependencies: {
        [`optional-native`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          os: [`foo`],
          cpu: [`x64`, `x86`],
          libc: [`glibc`, `musl`],
        },
      });

      const recording = await startRegistryRecording(async () => {
        await run(`install`);
      });

      const tarballRequests = recording.filter(request => {
        return request.type === RequestType.PackageTarball;
      }).sort((a, b) => {
        const aJson = JSON.stringify(a);
        const bJson = JSON.stringify(b);
        return aJson < bJson ? -1 : aJson > bJson ? 1 : 0;
      });

      expect(tarballRequests).toEqual([{
        type: RequestType.PackageTarball,
        localName: `native-foo-x64`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `native-foo-x86`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `native-libc-glibc`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `native-libc-musl`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `optional-native`,
        version: `1.0.0`,
      }]);
    }));

    it(`should only fetch the exact architectures listed when using the list form`, makeTemporaryEnv({
      dependencies: {
        [`optional-native`]: `1.0.0`,
      },
    }, async ({path, run}) => {
      // The matrix form would fetch the cross product of both entries (and
      // thus also fetch native-foo-x86 and native-bar-x64); the list form only
      // fetches packages compatible with one of the entries taken as a whole.
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: [{
          os: `foo`,
          cpu: `x64`,
          libc: `glibc`,
        }, {
          os: `bar`,
          cpu: `x86`,
          libc: `musl`,
        }],
      });

      const recording = await startRegistryRecording(async () => {
        await run(`install`);
      });

      const tarballRequests = recording.filter(request => {
        return request.type === RequestType.PackageTarball;
      }).sort((a, b) => {
        const aJson = JSON.stringify(a);
        const bJson = JSON.stringify(b);
        return aJson < bJson ? -1 : aJson > bJson ? 1 : 0;
      });

      expect(tarballRequests).toEqual([{
        type: RequestType.PackageTarball,
        localName: `native-foo-x64`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `native-libc-glibc`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `native-libc-musl`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `optional-native`,
        version: `1.0.0`,
      }]);
    }));

    it(`should support the list form with multiple values and nulls inside a single entry`, makeTemporaryEnv({
      dependencies: {
        [`optional-native`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: [{
          os: `foo`,
          cpu: [`x64`, `x86`],
          libc: null,
        }],
      });

      const recording = await startRegistryRecording(async () => {
        await run(`install`);
      });

      const tarballRequests = recording.filter(request => {
        return request.type === RequestType.PackageTarball;
      }).sort((a, b) => {
        const aJson = JSON.stringify(a);
        const bJson = JSON.stringify(b);
        return aJson < bJson ? -1 : aJson > bJson ? 1 : 0;
      });

      expect(tarballRequests).toEqual([{
        type: RequestType.PackageTarball,
        localName: `native-foo-x64`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `native-foo-x86`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `native-libc-glibc`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `native-libc-musl`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `optional-native`,
        version: `1.0.0`,
      }]);
    }));

    it(`should treat a list with a single entry just like the legacy object form`, makeTemporaryEnv({
      dependencies: {
        [`optional-native`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: [{
          os: [`foo`],
          cpu: [`x64`],
          libc: [`glibc`],
        }],
      });

      const recording = await startRegistryRecording(async () => {
        await run(`install`);
      });

      const tarballRequests = recording.filter(request => {
        return request.type === RequestType.PackageTarball;
      }).sort((a, b) => {
        const aJson = JSON.stringify(a);
        const bJson = JSON.stringify(b);
        return aJson < bJson ? -1 : aJson > bJson ? 1 : 0;
      });

      expect(tarballRequests).toEqual([{
        type: RequestType.PackageTarball,
        localName: `native-foo-x64`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `native-libc-glibc`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `optional-native`,
        version: `1.0.0`,
      }]);
    }));

    it(`should produce a stable lockfile, regardless of the architecture`, makeTemporaryEnv({
      dependencies: {
        [`optional-native`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        systemSet: [
          {os: `foo`, cpu: `x64`, libc: `glibc`},
          {os: `bar`, cpu: `x86`, libc: `musl`},
        ],
      });

      await run(`install`, {
        env: {
          YARN_CPU_OVERRIDE: `x64`,
          YARN_OS_OVERRIDE: `foo`,
          YARN_LIBC_OVERRIDE: `glibc`,
        },
      });

      const lockfile64 = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);

      await xfs.removePromise(ppath.join(path, Filename.lockfile));
      await xfs.removePromise(ppath.join(path, `.yarn`));

      await run(`install`, {
        env: {
          YARN_CPU_OVERRIDE: `x86`,
          YARN_OS_OVERRIDE: `bar`,
          YARN_LIBC_OVERRIDE: `musl`,
        },
      });

      const lockfile86 = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);

      expect(lockfile86).toEqual(lockfile64);
    }));

    it(`should produce a stable PnP hook, regardless of the architecture`, makeTemporaryEnv({
      dependencies: {
        [`optional-native`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          os: [`foo`],
          cpu: [`x64`],
          libc: [`glibc`],
        },
      });

      await run(`install`);
      const hook64 = await xfs.readFilePromise(ppath.join(path, Filename.pnpCjs), `utf8`);

      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          os: [`bar`],
          cpu: [`x86`],
          libc: [`musl`],
        },
      });

      await run(`install`);
      const hook86 = await xfs.readFilePromise(ppath.join(path, Filename.pnpCjs), `utf8`);

      expect(hook86).toEqual(hook64);
    }));

    it(`shouldn't break when using --check-cache with native packages`, makeTemporaryEnv({
      dependencies: {
        [`optional-native`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          os: [`foo`],
          cpu: [`x64`],
          libc: [`glibc`],
        },
      });

      await run(`install`);

      const cacheFolder = ppath.join(path, `.yarn/cache`);
      const cacheListing = await xfs.readdirPromise(cacheFolder);
      const nativeFile = cacheListing.find(entry => entry.startsWith(`native-foo-x64-`));

      // Sanity check
      expect(nativeFile).toBeDefined();

      await run(`install`, `--check-cache`);
    }));

    it(`should detect packages being tampered when using --check-cache`, makeTemporaryEnv({
      dependencies: {
        [`optional-native`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          os: [`foo`],
          cpu: [`x64`],
          libc: [`glibc`],
        },
      });

      await run(`install`);

      const cacheFolder = ppath.join(path, `.yarn/cache`);
      const cacheListing = await xfs.readdirPromise(cacheFolder);
      const nativeFile = cacheListing.find(entry => entry.startsWith(`native-foo-x64-`));

      // Sanity check
      expect(nativeFile).toBeDefined();

      await xfs.appendFilePromise(ppath.join(cacheFolder, nativeFile as Filename), Buffer.from([0]));

      await expect(async () => {
        await run(`install`, `--check-cache`);
      }).rejects.toThrow();
    }));

    it(`should also validate other architectures than the current one if necessary when using --check-cache`, makeTemporaryEnv({
      dependencies: {
        [`optional-native`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          os: [`foo`],
          cpu: [`x64`, `x86`],
          libc: [`glibc`],
        },
      });

      await run(`install`);

      const cacheFolder = ppath.join(path, `.yarn/cache`);
      const cacheListing = await xfs.readdirPromise(cacheFolder);
      const nativeFile = cacheListing.find(entry => entry.startsWith(`native-foo-x64-`));

      // Sanity check
      expect(nativeFile).toBeDefined();

      await xfs.appendFilePromise(ppath.join(cacheFolder, nativeFile as Filename), Buffer.from([0]));

      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          os: [`foo`],
          cpu: [`x86`],
          libc: [`glibc`],
        },
      });

      await expect(async () => {
        await run(`install`, `--check-cache`);
      }).rejects.toThrow();
    }));

    it(`should only fetch other architectures when using --check-cache if they are already in the cache`, makeTemporaryEnv({
      dependencies: {
        [`optional-native`]: `1.0.0`,
      },
    }, async ({path, run, source}) => {
      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          os: [`foo`],
          cpu: [`x64`, `x86`],
          libc: [`glibc`],
        },
      });

      await run(`install`);

      await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
        supportedArchitectures: {
          os: [`foo`],
          cpu: [`x64`],
          libc: [`glibc`],
        },
      });

      const recording = await startRegistryRecording(async () => {
        await run(`install`, `--check-cache`);
      });

      const tarballRequests = recording.filter(request => {
        return request.type === RequestType.PackageTarball;
      }).sort((a, b) => {
        const aJson = JSON.stringify(a);
        const bJson = JSON.stringify(b);
        return aJson < bJson ? -1 : aJson > bJson ? 1 : 0;
      });

      expect(tarballRequests).toEqual([{
        type: RequestType.PackageTarball,
        localName: `native-foo-x64`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `native-foo-x86`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `native-libc-glibc`,
        version: `1.0.0`,
      }, {
        type: RequestType.PackageTarball,
        localName: `optional-native`,
        version: `1.0.0`,
      }]);
    }));

    describe(`System set`, () => {
      const FOO_X64_GLIBC = {
        YARN_CPU_OVERRIDE: `x64`,
        YARN_OS_OVERRIDE: `foo`,
        YARN_LIBC_OVERRIDE: `glibc`,
      };

      const BAR_X64_MUSL = {
        YARN_CPU_OVERRIDE: `x64`,
        YARN_OS_OVERRIDE: `bar`,
        YARN_LIBC_OVERRIDE: `musl`,
      };

      const SYSTEM_SET = [
        {os: `foo`, cpu: `x64`, libc: `glibc`},
        {os: `bar`, cpu: `x64`, libc: `musl`},
      ];

      // Which of the native packages have their checksum in the lockfile
      const getRecordedChecksums = async (path: PortablePath) => {
        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));

        return Object.fromEntries(Object.entries(lockfile.entries as Record<string, any>).filter(([locator]) => {
          return locator.startsWith(`native-`);
        }).map(([locator, entry]) => {
          return [locator.replace(/@npm:.*/, ``), typeof entry.checksum === `string`];
        }));
      };

      it(`should by default also download the dependencies for Linux x64 (glibc)`, makeTemporaryEnv({
        dependencies: {
          [`optional-native`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        const recording = await startRegistryRecording(async () => {
          await run(`install`, {
            env: {
              YARN_CPU_OVERRIDE: `x86`,
              YARN_OS_OVERRIDE: `foo`,
              YARN_LIBC_OVERRIDE: `none`,
            },
          });
        });

        expect(getTarballRequests(recording)).toEqual([
          `native-foo-x86`,
          `native-libc-glibc`,
          `optional-native`,
        ]);
      }));

      it(`should record the checksums of the packages it downloads`, makeTemporaryEnv({
        dependencies: {
          [`optional-native`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: [{os: `foo`, cpu: `x64`, libc: `glibc`}],
        });

        await run(`install`, {env: FOO_X64_GLIBC});

        await expect(getRecordedChecksums(path)).resolves.toEqual({
          [`native-bar-x64`]: false,
          [`native-foo-x64`]: true,
          [`native-foo-x86`]: false,
          [`native-libc-glibc`]: true,
          [`native-libc-musl`]: false,
        });
      }));

      it(`should download the packages of the other systems whose checksum is missing from the lockfile when systemFetch is lazy-lockfile`, makeTemporaryEnv({
        dependencies: {
          [`optional-native`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: SYSTEM_SET,
        });

        const firstRecording = await startRegistryRecording(async () => {
          await run(`install`, {env: FOO_X64_GLIBC});
        });

        expect(getTarballRequests(firstRecording)).toEqual([
          `native-bar-x64`,
          `native-foo-x64`,
          `native-libc-glibc`,
          `native-libc-musl`,
          `optional-native`,
        ]);

        await expect(getRecordedChecksums(path)).resolves.toEqual({
          [`native-bar-x64`]: true,
          [`native-foo-x64`]: true,
          [`native-foo-x86`]: false,
          [`native-libc-glibc`]: true,
          [`native-libc-musl`]: true,
        });

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);
        await xfs.removePromise(ppath.join(path, `.yarn`));

        const secondRecording = await startRegistryRecording(async () => {
          await run(`install`, `--immutable`, {env: FOO_X64_GLIBC});
        });

        expect(getTarballRequests(secondRecording)).toEqual([
          `native-foo-x64`,
          `native-libc-glibc`,
          `optional-native`,
        ]);

        await expect(xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`)).resolves.toEqual(lockfile);
      }));

      it(`should only download the packages of the current system when systemFetch is lazy`, makeTemporaryEnv({
        dependencies: {
          [`optional-native`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: SYSTEM_SET,
          systemFetch: `lazy`,
        });

        const recording = await startRegistryRecording(async () => {
          await run(`install`, {env: FOO_X64_GLIBC});
        });

        expect(getTarballRequests(recording)).toEqual([
          `native-foo-x64`,
          `native-libc-glibc`,
          `optional-native`,
        ]);

        await expect(getRecordedChecksums(path)).resolves.toEqual({
          [`native-bar-x64`]: false,
          [`native-foo-x64`]: true,
          [`native-foo-x86`]: false,
          [`native-libc-glibc`]: true,
          [`native-libc-musl`]: false,
        });
      }));

      it(`should download the packages of every system of the system set when systemFetch is eager`, makeTemporaryEnv({
        dependencies: {
          [`optional-native`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: SYSTEM_SET,
        });

        await run(`install`, {env: FOO_X64_GLIBC});
        await xfs.removePromise(ppath.join(path, `.yarn`));

        const recording = await startRegistryRecording(async () => {
          await run(`install`, `--immutable`, {env: {...FOO_X64_GLIBC, YARN_SYSTEM_FETCH: `eager`}});
        });

        expect(getTarballRequests(recording)).toEqual([
          `native-bar-x64`,
          `native-foo-x64`,
          `native-libc-glibc`,
          `native-libc-musl`,
          `optional-native`,
        ]);
      }));

      it(`should download the packages whose checksum the lockfile records when systemFetch is eager-lockfile`, makeTemporaryEnv({
        dependencies: {
          [`optional-native`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: SYSTEM_SET,
        });

        await run(`install`, {env: FOO_X64_GLIBC});

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);
        await xfs.removePromise(ppath.join(path, `.yarn`));

        // Even those of the systems the system set doesn't list anymore
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: [{os: `foo`, cpu: `x64`, libc: `glibc`}],
        });

        const recording = await startRegistryRecording(async () => {
          await run(`install`, `--immutable`, {env: {...FOO_X64_GLIBC, YARN_SYSTEM_FETCH: `eager-lockfile`}});
        });

        expect(getTarballRequests(recording)).toEqual([
          `native-bar-x64`,
          `native-foo-x64`,
          `native-libc-glibc`,
          `native-libc-musl`,
          `optional-native`,
        ]);

        await expect(xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`)).resolves.toEqual(lockfile);
      }));

      it(`shouldn't download the packages whose checksum is missing from the lockfile when systemFetch is eager-lockfile`, makeTemporaryEnv({
        dependencies: {
          [`optional-native`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: [{os: `foo`, cpu: `x64`, libc: `glibc`}],
        });

        await run(`install`, {env: FOO_X64_GLIBC});
        await xfs.removePromise(ppath.join(path, `.yarn`));

        // The lockfile doesn't record the checksums of the packages of the
        // system added to the system set
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: SYSTEM_SET,
        });

        const recording = await startRegistryRecording(async () => {
          await run(`install`, `--immutable`, {env: {...FOO_X64_GLIBC, YARN_SYSTEM_FETCH: `eager-lockfile`}});
        });

        expect(getTarballRequests(recording)).toEqual([
          `native-foo-x64`,
          `native-libc-glibc`,
          `optional-native`,
        ]);

        // Whereas eager downloads them, which immutable installs refuse
        await expect(run(`install`, `--immutable`, {env: {...FOO_X64_GLIBC, YARN_SYSTEM_FETCH: `eager`}})).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`lacks the checksums of packages restricted to some systems`),
        });
      }));

      it(`should run a full install when systemFetch changes`, makeTemporaryEnv({
        dependencies: {
          [`optional-native`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: SYSTEM_SET,
        });

        // Lazy, as on CI
        await run(`install`, {env: {...FOO_X64_GLIBC, YARN_SYSTEM_FETCH: `lazy`}});

        await expect(getRecordedChecksums(path)).resolves.toMatchObject({
          [`native-bar-x64`]: false,
          [`native-libc-musl`]: false,
        });

        // Nothing but the setting changes, yet the install mustn't consider
        // the project up-to-date, or the lockfile would keep lacking the
        // checksums of the other systems
        const recording = await startRegistryRecording(async () => {
          await run(`install`, {env: FOO_X64_GLIBC});
        });

        expect(getTarballRequests(recording)).toEqual([
          `native-bar-x64`,
          `native-libc-musl`,
        ]);

        await expect(getRecordedChecksums(path)).resolves.toMatchObject({
          [`native-bar-x64`]: true,
          [`native-libc-musl`]: true,
        });
      }));

      it(`should pick the default of systemFetch depending on the environment`, makeTemporaryEnv({}, async ({path, run, source}) => {
        await expect(run(`config`, `get`, `systemFetch`)).resolves.toMatchObject({
          stdout: `lazy-lockfile\n`,
        });

        await expect(run(`config`, `get`, `systemFetch`, {env: {CI: `true`}})).resolves.toMatchObject({
          stdout: `lazy\n`,
        });

        await expect(run(`config`, `get`, `systemFetch`, {env: {YARN_ENABLE_HARDENED_MODE: `1`}})).resolves.toMatchObject({
          stdout: `eager-lockfile\n`,
        });
      }));

      it(`should keep the checksums of the packages it doesn't download`, makeTemporaryEnv({
        dependencies: {
          [`optional-native`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: SYSTEM_SET,
        });

        await run(`install`, {env: FOO_X64_GLIBC});

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);
        await xfs.removePromise(ppath.join(path, `.yarn`));

        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: [{os: `bar`, cpu: `x64`, libc: `musl`}],
          systemFetch: `lazy`,
        });

        const recording = await startRegistryRecording(async () => {
          await run(`install`, `--immutable`, {env: BAR_X64_MUSL});
        });

        expect(getTarballRequests(recording)).toEqual([
          `native-bar-x64`,
          `native-libc-musl`,
          `optional-native`,
        ]);

        await expect(xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`)).resolves.toEqual(lockfile);
      }));

      it(`should refuse immutable installs if the lockfile lacks the checksums of the packages they download`, makeTemporaryEnv({
        dependencies: {
          [`optional-native`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: [{os: `foo`, cpu: `x64`, libc: `glibc`}],
        });

        await run(`install`, {env: FOO_X64_GLIBC});

        await expect(run(`install`, `--immutable`, {env: {...BAR_X64_MUSL, YARN_SYSTEM_FETCH: `lazy`}})).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringMatching(/lacks the checksums of packages restricted to some systems \(native-bar-x64@npm:1\.0\.0, native-libc-musl@npm:1\.0\.0\).*systemSet.*\{os: bar, cpu: x64, libc: musl\}/),
        });

        // Listing the system in the system set lets local installs record
        // the checksums that immutable installs require
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          systemSet: SYSTEM_SET,
        });

        await run(`install`, {env: FOO_X64_GLIBC});
        await run(`install`, `--immutable`, {env: {...BAR_X64_MUSL, YARN_SYSTEM_FETCH: `lazy`}});
      }));

      it(`should treat the packages downloaded for other systems like those that aren't`, makeTemporaryEnv({
        private: true,
        dependencies: {
          [`dep`]: `file:./dep`,
        },
      }, async ({path, run, source}) => {
        await xfs.mkdirPromise(ppath.join(path, `dep`));
        await xfs.writeFilePromise(ppath.join(path, `dep/index.js`), `module.exports = require('./package.json');`);
        await xfs.writeJsonPromise(ppath.join(path, `dep/package.json`), {
          name: `dep`,
          version: `1.0.0`,
          os: [`!foo`],
          scripts: {
            postinstall: `echo 'module.exports = 42;' > index.js`,
          },
        });

        // The default system set covers Linux x64, which the package is
        // meant for, so it gets downloaded; its build script mustn't lead
        // the PnP linker to extract it, since it's not for this system
        await run(`install`, {env: FOO_X64_GLIBC});

        await expect(source(`require('dep')`, {env: FOO_X64_GLIBC})).resolves.toMatchObject({
          name: `dep`,
          version: `1.0.0`,
        });
      }));

      it(`should only link the packages of the current system`, makeTemporaryEnv({
        dependencies: {
          [`optional-native`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          nodeLinker: `node-modules`,
          systemSet: SYSTEM_SET,
        });

        const recording = await startRegistryRecording(async () => {
          await run(`install`, {env: FOO_X64_GLIBC});
        });

        // Sanity check
        expect(getTarballRequests(recording)).toContain(`native-bar-x64`);

        expect(xfs.existsSync(ppath.join(path, Filename.nodeModules, `native-foo-x64`, Filename.manifest))).toEqual(true);
        expect(xfs.existsSync(ppath.join(path, Filename.nodeModules, `native-libc-glibc`, Filename.manifest))).toEqual(true);
        expect(xfs.existsSync(ppath.join(path, Filename.nodeModules, `native-bar-x64`, Filename.manifest))).toEqual(false);
        expect(xfs.existsSync(ppath.join(path, Filename.nodeModules, `native-libc-musl`, Filename.manifest))).toEqual(false);
      }));
    });
  });
});
