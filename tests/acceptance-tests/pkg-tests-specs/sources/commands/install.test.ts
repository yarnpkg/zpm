import {Filename, PortablePath, xfs, ppath, npath} from '@yarnpkg/fslib';
import {exec, tests, misc}                         from 'pkg-tests-core';

const {getPackageArchivePath} = tests;

describe(`Commands`, () => {
  describe(`install`, () => {
    test(
      `it should preserve the linked tree's archives during a lockfile-only update`,
      makeTemporaryEnv({dependencies: {[`no-deps`]: `1.0.0`}}, async ({path, run}) => {
        await run(`install`);
        const pnpPath = ppath.join(path, Filename.pnpCjs);
        const previousPnp = await xfs.readFilePromise(pnpPath);
        const cachePath = ppath.join(path, `.yarn/cache`);
        const previousCache = await xfs.readdirPromise(cachePath);

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          dependencies: {[`no-deps`]: `1.1.0`},
        });
        await run(`install`, `--mode=update-lockfile`);

        expect(await xfs.readFilePromise(pnpPath)).toEqual(previousPnp);
        expect(await xfs.readdirPromise(cachePath)).toEqual(expect.arrayContaining(previousCache));
        await expect(exec.execFile(process.execPath, [
          `--require`, npath.fromPortablePath(pnpPath), `-p`, `require('no-deps').version`,
        ], {cwd: path, env: {...process.env, NODE_OPTIONS: ``}})).resolves.toMatchObject({stdout: `1.0.0\n`});

        await run(`install`);
        expect(await xfs.readdirPromise(cachePath)).not.toEqual(expect.arrayContaining(previousCache));
      }),
    );

    test(
      `it should print regular messages as JSON items when using --json`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        const {stdout} = await run(`install`, `--json`);

        expect(misc.parseJsonStream(stdout)).toEqual([{
          data: expect.stringMatching(/^Yarn \d+\.\d+\.\d+/),
          displayName: null,
          indent: `· `,
          name: null,
          type: `info`,
        }]);
      }),
    );

    test(
      `it should print the logs to the standard output when using --inline-builds`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps-scripted`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        const {stdout} = await run(`install`, `--inline-builds`);

        expect(stdout).toContain(`no-deps-scripted@npm:1.0.0 must be built because it never has been before`);
        expect(stdout).toContain(`preinstall out`);
      }),
    );

    test(
      `it should skip build scripts when using --mode=skip-build`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps-scripted`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        const {stdout} = await run(`install`, `--inline-builds`, `--mode=skip-build`);

        expect(stdout).not.toContain(`no-deps-scripted@npm:1.0.0 must be built because it never has been before`);
        expect(stdout).not.toContain(`STDOUT preinstall out`);
      }),
    );

    test(
      `it shouldn't impact how artifacts are generated when using --mode=skip-build`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps-scripted`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        const pnpPath = ppath.join(path, Filename.pnpCjs);

        await run(`install`);
        const pnpFileWithBuilds = await xfs.readFilePromise(pnpPath);

        await xfs.removePromise(pnpPath);

        await run(`install`, `--mode=skip-build`);
        const pnpFileWithoutBuilds = await xfs.readFilePromise(pnpPath);

        expect(pnpFileWithBuilds).toEqual(pnpFileWithoutBuilds);
      }),
    );

    tests.testIf(
      () => process.platform !== `win32`,
      `it should install from zips that are symlinks`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const allFiles = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
        const zipFiles = allFiles.filter(file => file.endsWith(`.zip`));

        await xfs.mkdirPromise(ppath.join(path, `store`));
        for (const filename of zipFiles) {
          const zipFile = ppath.join(path, `.yarn/cache`, filename);
          const storePath = ppath.join(path, `store`, filename);
          await xfs.movePromise(zipFile, storePath);
          await xfs.symlinkPromise(storePath, zipFile);
        }

        await xfs.removePromise(ppath.join(path, Filename.pnpCjs));

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should write a stable lockfile with a final newline`,
      makeTemporaryEnv({}, async ({path, run}) => {
        const lockfilePath = ppath.join(path, Filename.lockfile);

        await run(`install`);
        const lockfileContent = await xfs.readFilePromise(lockfilePath, `utf8`);
        expect(lockfileContent).toMatch(/[^\n]\n$/);

        await run(`install`, `--force`);
        await run(`install`, `--immutable`);
        expect(await xfs.readFilePromise(lockfilePath, `utf8`)).toEqual(lockfileContent);

        const unterminatedContent = lockfileContent.slice(0, -1);
        await xfs.writeFilePromise(lockfilePath, unterminatedContent);

        await expect(run(`install`, `--immutable`)).rejects.toThrow(/The lockfile would have been modified by this install/);
        expect(await xfs.readFilePromise(lockfilePath, `utf8`)).toEqual(unterminatedContent);

        await run(`install`);
        expect(await xfs.readFilePromise(lockfilePath, `utf8`)).toEqual(lockfileContent);
      }),
    );

    test(
      `it should refuse to create a lockfile when using --immutable`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await expect(run(`install`, `--immutable`)).rejects.toThrow(/The lockfile would have been created by this install/);
      }),
    );

    test(
      `it should print a diff when refusing to change the lockfile when using --immutable`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await run(`install`);

        await xfs.writeJsonPromise(ppath.join(path, `yarn.lock`), {
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        });

        await expect(run(`install`, `--immutable`, {
          env: {
            FORCE_COLOR: `1`,
          },
        })).rejects.toMatchObject({
          stdout: expect.stringMatching(/Lockfile changes/),
        });
      }),
    );

    test(
      `it should refuse to create a lockfile when using --frozen-lockfile`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await expect(run(`install`, `--frozen-lockfile`)).rejects.toThrow(/The lockfile would have been created by this install/);
      }),
    );

    test(
      `it should refuse to change the lockfile when using --immutable`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await run(`install`);

        await xfs.writeJsonPromise(ppath.join(path, `yarn.lock`), {
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        });

        await expect(run(`install`, `--immutable`)).rejects.toThrow(/The lockfile would have been modified by this install/);
      }),
    );

    test(
      `it should leave the project alone when refusing to create a lockfile when using --immutable`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await expect(run(`install`, `--immutable`)).rejects.toThrow(/The lockfile would have been created by this install/);

        await expect(xfs.existsPromise(ppath.join(path, Filename.pnpCjs))).resolves.toEqual(false);
        await expect(xfs.existsPromise(ppath.join(path, `.yarn/ignore/install` as PortablePath))).resolves.toEqual(false);
      }),
    );

    for (const nodeLinker of [`pnp`, `node-modules`, `pnpm`]) {
      test(
        `it should leave the project alone when refusing to change the lockfile when using --immutable (${nodeLinker})`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        }, {
          nodeLinker,
        }, async ({path, run, source}) => {
          await run(`install`);

          // Nothing would change, so nothing is refused
          await run(`install`, `--immutable`, `--force`);

          const linkerOutputPath = ppath.join(path, nodeLinker === `pnp` ? Filename.pnpCjs : `node_modules` as PortablePath);
          const getLinkerOutput = async () => nodeLinker === `pnp`
            ? await xfs.readFilePromise(linkerOutputPath, `utf8`)
            : (await xfs.readdirPromise(linkerOutputPath)).filter(name => !name.startsWith(`.`));

          const linkerOutput = await getLinkerOutput();

          const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
          const installState = await xfs.readFilePromise(installStatePath);

          const manifestPath = ppath.join(path, Filename.manifest);
          const manifest = await xfs.readJsonPromise(manifestPath);
          manifest.dependencies[`one-fixed-dep`] = `1.0.0`;
          await xfs.writeJsonPromise(manifestPath, manifest);

          await expect(run(`install`, `--immutable`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringMatching(/The lockfile would have been modified by this install[^]*Lockfile changes[^]*\+ +"one-fixed-dep@npm:1\.0\.0": \{/),
          });

          await expect(getLinkerOutput()).resolves.toEqual(linkerOutput);
          await expect(xfs.readFilePromise(installStatePath)).resolves.toEqual(installState);
        }),
      );
    }

    test(
      `it should sort the dependencies of the manifests`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        const manifestPath = ppath.join(path, Filename.manifest);

        await xfs.writeFilePromise(manifestPath, [
          `{\n`,
          `  "dependencies": {\n`,
          `    "one-fixed-dep": "1.0.0",\n`,
          `    "no-deps": "1.0.0"\n`,
          `  }\n`,
          `}\n`,
        ].join(``));

        await run(`install`);

        await expect(xfs.readFilePromise(manifestPath, `utf8`)).resolves.toEqual([
          `{\n`,
          `  "dependencies": {\n`,
          `    "no-deps": "1.0.0",\n`,
          `    "one-fixed-dep": "1.0.0"\n`,
          `  }\n`,
          `}\n`,
        ].join(``));
      }),
    );

    test(
      `it should explain which manifests it can't sort when using --immutable`,
      makeTemporaryEnv({
        private: true,
        workspaces: [`packages/*`],
        dependencies: {
          [`no-deps`]: `1.0.0`,
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.mkdirpPromise(ppath.join(path, `packages/foo` as PortablePath));
        await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json` as PortablePath), {
          name: `foo`,
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
          devDependencies: {
            [`no-deps-bins`]: `1.0.0`,
            [`one-fixed-dep`]: `1.0.0`,
          },
          peerDependencies: {
            [`no-deps`]: `*`,
          },
        });

        await run(`install`);

        // The same dependencies in another order: the lockfile is unaffected
        const unsortedManifests = {
          [Filename.manifest]: {
            private: true,
            workspaces: [`packages/*`],
            dependencies: {
              [`one-fixed-dep`]: `1.0.0`,
              [`no-deps`]: `1.0.0`,
            },
          },
          [`packages/foo/package.json`]: {
            name: `foo`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
            devDependencies: {
              [`one-fixed-dep`]: `1.0.0`,
              [`no-deps-bins`]: `1.0.0`,
            },
            peerDependencies: {
              [`no-deps`]: `*`,
            },
          },
        };

        for (const [manifestPath, manifest] of Object.entries(unsortedManifests))
          await xfs.writeJsonPromise(ppath.join(path, manifestPath as PortablePath), manifest);

        // Lazy installs never sort the manifests (so they have nothing to
        // refuse either); this one leaves an up-to-date project behind it
        await run(`node`, `-e`, ``, {enableImmutableInstalls: true});

        // It must keep failing for as long as the manifests are what they are
        for (let t = 0; t < 2; ++t) {
          const {code, stdout} = await run(`install`, `--immutable`).then(() => {
            throw new Error(`Expected the install to fail`);
          }, error => error);

          expect(code).toEqual(1);

          // Which manifests, which fields
          expect(stdout).toMatch(/[^/]package\.json \(dependencies\)/);
          expect(stdout).toMatch(/packages\/foo\/package\.json \(devDependencies\)/);
          expect(stdout).not.toContain(`peerDependencies`);

          // How to fix it
          expect(stdout).toContain(`sorted alphabetically`);
          expect(stdout).toContain(`yarn install`);
        }

        // The manifests are left as they were
        for (const [manifestPath, manifest] of Object.entries(unsortedManifests))
          await expect(xfs.readFilePromise(ppath.join(path, manifestPath as PortablePath), `utf8`)).resolves.toEqual(`${JSON.stringify(manifest, null, 2)}\n`);

        // The fix we suggest must work
        await run(`install`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest)).then(manifest => Object.keys(manifest.dependencies))).resolves.toEqual([`no-deps`, `one-fixed-dep`]);
        await expect(xfs.readJsonPromise(ppath.join(path, `packages/foo/package.json` as PortablePath)).then(manifest => Object.keys(manifest.devDependencies))).resolves.toEqual([`no-deps-bins`, `one-fixed-dep`]);

        await run(`install`, `--immutable`, `--force`);
      }),
    );

    test(
      `it should report the lockfile rather than the manifest when a dependency added by hand breaks both when using --immutable`,
      makeTemporaryEnv({
        dependencies: {
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const manifestPath = ppath.join(path, Filename.manifest);
        const manifest = await xfs.readJsonPromise(manifestPath);
        manifest.dependencies[`no-deps-bins`] = `1.0.0`;
        await xfs.writeJsonPromise(manifestPath, manifest);

        const {code, stdout} = await run(`install`, `--immutable`).then(() => {
          throw new Error(`Expected the install to fail`);
        }, error => error);

        expect(code).toEqual(1);

        expect(stdout).toContain(`The lockfile would have been modified by this install`);
        expect(stdout).toMatch(/\+ +"no-deps-bins@npm:1\.0\.0": \{/);

        // Running an install fixes both, no need to mention the other one
        expect(stdout).not.toContain(`sorted alphabetically`);
      }),
    );

    for (const nodeLinker of [`pnp`, `node-modules`, `pnpm`]) {
      test(
        `it should leave the project alone when refusing to sort the manifests when using --immutable (${nodeLinker})`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps`]: `1.0.0`,
            [`one-fixed-dep`]: `1.0.0`,
          },
        }, {
          nodeLinker,
        }, async ({path, run, source}) => {
          await run(`install`);

          const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
          const installState = await xfs.readFilePromise(installStatePath);

          // Any install that gets to the link step puts it back
          const linkerOutputPath = ppath.join(path, nodeLinker === `pnp` ? Filename.pnpCjs : `node_modules` as PortablePath);
          await xfs.removePromise(linkerOutputPath);

          const manifestPath = ppath.join(path, Filename.manifest);
          await xfs.writeJsonPromise(manifestPath, {
            dependencies: {
              [`one-fixed-dep`]: `1.0.0`,
              [`no-deps`]: `1.0.0`,
            },
          });

          await expect(run(`install`, `--immutable`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(`sorted alphabetically`),
          });

          await expect(xfs.existsPromise(linkerOutputPath)).resolves.toEqual(false);
          await expect(xfs.readFilePromise(installStatePath)).resolves.toEqual(installState);
        }),
      );
    }

    test(
      `it should sort the manifests left unsorted by a lazy install`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const manifestPath = ppath.join(path, Filename.manifest);
        await xfs.writeJsonPromise(manifestPath, {
          dependencies: {
            [`one-fixed-dep`]: `1.0.0`,
            [`no-deps`]: `1.0.0`,
          },
        });

        // Lazy installs don't sort the manifests, but they do install
        // what they describe
        await run(`node`, `-e`, `require('no-deps')`);

        const {stdout} = await run(`install`);
        expect(stdout).not.toContain(`All dependencies are up-to-date`);

        await expect(xfs.readJsonPromise(manifestPath).then(manifest => Object.keys(manifest.dependencies))).resolves.toEqual([`no-deps`, `one-fixed-dep`]);
      }),
    );

    test(
      `it should update the lockfile when using --refresh-lockfile`,
      makeTemporaryEnv({
        dependencies: {
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        // Sanity check
        await expect(source(`require('one-fixed-dep')`)).resolves.toMatchObject({
          name: `one-fixed-dep`,
          version: `1.0.0`,
          dependencies: {
            [`no-deps`]: {
              name: `no-deps`,
              version: `1.0.0`,
            },
          },
        });

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const lockfileContent = await xfs.readFilePromise(lockfilePath, `utf8`);
        const modifiedLockfile = lockfileContent.replace(/"no-deps": "1\.0\.0"/, `"no-deps": "2.0.0"`);
        await xfs.writeFilePromise(lockfilePath, modifiedLockfile);

        await run(`install`);

        // Sanity check
        await expect(source(`require('one-fixed-dep')`)).resolves.toMatchObject({
          name: `one-fixed-dep`,
          version: `1.0.0`,
          dependencies: {
            [`no-deps`]: {
              name: `no-deps`,
              version: `2.0.0`,
            },
          },
        });

        await run(`install`, `--refresh-lockfile`);

        // Actual test
        await expect(source(`require('one-fixed-dep')`)).resolves.toMatchObject({
          name: `one-fixed-dep`,
          version: `1.0.0`,
          dependencies: {
            [`no-deps`]: {
              name: `no-deps`,
              version: `1.0.0`,
            },
          },
        });
      }),
    );

    test(
      `it should block invalid lockfiles when using --refresh-lockfile with --immutable`,
      makeTemporaryEnv({
        dependencies: {
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const lockfileContent = await xfs.readFilePromise(lockfilePath, `utf8`);
        const modifiedLockfile = lockfileContent.replace(/"no-deps": "1\.0\.0"/, `"no-deps": "2.0.0"`);
        await xfs.writeFilePromise(lockfilePath, modifiedLockfile);

        await run(`install`);

        await expect(run(`install`, `--immutable`, `--refresh-lockfile`)).rejects.toThrow(/The lockfile would have been modified by this install/);
      }),
    );

    test(
      `it should enable --immutable by default on CI`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run}) => {
        await expect(run(`install`, {
          env: {
            CI: `true`,
          },
        })).rejects.toThrow(/The lockfile would have been created by this install/);

        await run(`install`);

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          dependencies: {
            [`no-deps`]: `2.0.0`,
          },
        });

        await expect(run(`install`, {
          env: {
            CI: `true`,
          },
        })).rejects.toThrow(/The lockfile would have been modified by this install/);

        await expect(run(`install`, {
          env: {
            GITHUB_ACTIONS: `true`,
          },
        })).rejects.toThrow(/The lockfile would have been modified by this install/);
      }),
    );

    test(
      `it should not enable --immutable when CI is false or 0`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run}) => {
        await run(`install`, {
          env: {
            CI: `false`,
          },
        });

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          dependencies: {
            [`no-deps`]: `2.0.0`,
          },
        });

        await run(`install`, {
          env: {
            CI: `0`,
          },
        });
      }),
    );

    test(
      `it should allow opting out of CI --immutable via --no-immutable, yarnrc, or YARN_ENABLE_IMMUTABLE_INSTALLS`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run}) => {
        await run(`install`, `--no-immutable`, {
          env: {
            CI: `true`,
          },
        });

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          dependencies: {
            [`no-deps`]: `2.0.0`,
          },
        });

        await run(`install`, {
          env: {
            CI: `true`,
            YARN_ENABLE_IMMUTABLE_INSTALLS: `0`,
          },
        });

        await xfs.writeFilePromise(ppath.join(path, Filename.rc), `enableImmutableInstalls: false\n`);

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        });

        await run(`install`, {
          env: {
            CI: `true`,
          },
        });
      }),
    );

    test(
      `it should enable --refresh-lockfile --immutable by default in public PR CIs`,
      makeTemporaryEnv({
        dependencies: {
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const lockfileContent = await xfs.readFilePromise(lockfilePath, `utf8`);
        const modifiedLockfile = lockfileContent.replace(/"no-deps": "1\.0\.0"/, `"no-deps": "2.0.0"`);
        await xfs.writeFilePromise(lockfilePath, modifiedLockfile);

        const eventPath = ppath.join(path, `github-event-file.json`);
        await xfs.writeJsonPromise(eventPath, {
          repository: {
            private: false,
          },
        });

        await run(`install`);

        await expect(run(`install`, {
          env: {
            GITHUB_ACTIONS: `true`,
            GITHUB_EVENT_NAME: `pull_request`,
            GITHUB_EVENT_PATH: npath.fromPortablePath(eventPath),
          },
        })).rejects.toThrow(/The lockfile would have been modified by this install/);
      }),
    );

    test(
      `it should not enable --refresh-lockfile --immutable in private PR CIs`,
      makeTemporaryEnv({
        dependencies: {
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const lockfileContent = await xfs.readFilePromise(lockfilePath, `utf8`);
        const modifiedLockfile = lockfileContent.replace(/"no-deps": "1\.0\.0"/, `"no-deps": "2.0.0"`);
        await xfs.writeFilePromise(lockfilePath, modifiedLockfile);

        const eventPath = ppath.join(path, `github-event-file.json`);
        await xfs.writeJsonPromise(eventPath, {
          repository: {
            private: true,
          },
        });

        await run(`install`);

        await run(`install`, {
          env: {
            GITHUB_ACTIONS: `true`,
            GITHUB_EVENT_NAME: `pull_request`,
            GITHUB_EVENT_PATH: npath.fromPortablePath(eventPath),
          },
        });
      }),
    );

    test(
      `it should not enable --refresh-lockfile --immutable if the GH environment file is missing`,
      makeTemporaryEnv({
        dependencies: {
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const lockfileContent = await xfs.readFilePromise(lockfilePath, `utf8`);
        const modifiedLockfile = lockfileContent.replace(/"no-deps": "1\.0\.0"/, `"no-deps": "2.0.0"`);
        await xfs.writeFilePromise(lockfilePath, modifiedLockfile);

        const eventPath = ppath.join(path, `github-event-file.json`);

        await run(`install`);

        await run(`install`, {
          env: {
            GITHUB_ACTIONS: `true`,
            GITHUB_EVENT_NAME: `pull_request`,
            GITHUB_EVENT_PATH: npath.fromPortablePath(eventPath),
          },
        });
      }),
    );

    test(
      `it should let --immutable=false opt out of the public-PR-CI auto-flip`,
      makeTemporaryEnv({
        dependencies: {
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const lockfileContent = await xfs.readFilePromise(lockfilePath, `utf8`);
        const modifiedLockfile = lockfileContent.replace(/"no-deps": "1\.0\.0"/, `"no-deps": "2.0.0"`);
        await xfs.writeFilePromise(lockfilePath, modifiedLockfile);

        const eventPath = ppath.join(path, `github-event-file.json`);
        await xfs.writeJsonPromise(eventPath, {
          repository: {
            private: false,
          },
        });

        // Without --no-immutable this would auto-flip to immutable
        // and fail. The explicit opt-out should bypass that,
        // even under the public-PR-CI heuristic.
        await run(`install`, `--no-immutable`, {
          env: {
            GITHUB_ACTIONS: `true`,
            GITHUB_EVENT_NAME: `pull_request`,
            GITHUB_EVENT_PATH: npath.fromPortablePath(eventPath),
          },
        });
      }),
    );

    test(
      `it should not enable --refresh-lockfile --immutable if the GH environment file is weird`,
      makeTemporaryEnv({
        dependencies: {
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const lockfileContent = await xfs.readFilePromise(lockfilePath, `utf8`);
        const modifiedLockfile = lockfileContent.replace(/"no-deps": "1\.0\.0"/, `"no-deps": "2.0.0"`);
        await xfs.writeFilePromise(lockfilePath, modifiedLockfile);

        const eventPath = ppath.join(path, `github-event-file.json`);
        await xfs.writeJsonPromise(eventPath, {
          hello: `world`,
        });

        await run(`install`);

        await run(`install`, {
          env: {
            GITHUB_ACTIONS: `true`,
            GITHUB_EVENT_NAME: `pull_request`,
            GITHUB_EVENT_PATH: npath.fromPortablePath(eventPath),
          },
        });
      }),
    );

    test(
      `it should accept to add files to the cache when using --immutable without --immutable-cache`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        await xfs.removePromise(ppath.join(path, `.yarn/cache`));

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should refuse to create a cache when using --immutable-cache`,
      makeTemporaryEnv({
        dependencies: {},
      }, async ({path, run, source}) => {
        await expect(run(`install`, `--immutable-cache`)).rejects.toThrowError(/Cache path does not exist/);
      }),
    );

    test(
      `it should refuse to add files to the cache when using --immutable-cache`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        // Ensure the cache directory exists
        await xfs.mkdirPromise(ppath.join(path, `.yarn/cache`), {recursive: true});
        await expect(run(`install`, `--immutable-cache`)).rejects.toThrow(/Cache entry required but missing|cache is immutable/);
      }),
    );

    test(
      `it should refuse to add files to the cache when using --immutable-cache, even when the lockfile is good`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        // Empty, rather than remove the cache
        await xfs.removePromise(ppath.join(path, `.yarn/cache`));
        await xfs.mkdirPromise(ppath.join(path, `.yarn/cache`), {recursive: true});

        await expect(run(`install`, `--immutable-cache`)).rejects.toThrow(/Cache entry required but missing|cache is immutable/);
      }),
    );

    test(
      `it should refuse to remove files from the cache when using --immutable-cache`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          dependencies: {},
        });

        await expect(run(`install`, `--immutable-cache`)).rejects.toThrow(/Cache entry required but missing|cache is immutable/);
      }),
    );

    test(
      `it should refetch the cache files from the remote source when using --check-cache`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const requests = await tests.startRegistryRecording(async () => {
          await run(`install`, `--check-cache`);
        });

        expect(requests).toEqual(expect.arrayContaining([expect.objectContaining({
          type: tests.RequestType.PackageTarball,
          localName: `no-deps`,
          version: `1.0.0`,
        })]));
      }),
    );

    test(
      `reports warning if published binary field is a path but no package name is set`,
      makeTemporaryEnv(
        {
          bin: `./bin/cli.js`,
        },
        async ({path, run, source}) => {
          const {stdout} = await run(`install`);

          expect(stdout).toContain(`root-workspace-0b6124: String bin field, but no attached package name`);
        },
      ),
    );

    test(
      `displays validation issues of nested workspaces`,
      makeTemporaryEnv(
        {
          workspaces: [`packages`],
        },
        async ({path, run, source}) => {
          await xfs.mkdirPromise(ppath.join(path, `packages`), {recursive: true});
          await xfs.mkdirPromise(ppath.join(path, `packages/package-a`), {recursive: true});

          await xfs.writeJsonPromise(ppath.join(path, `packages`, Filename.manifest), {
            workspaces: [`package-a`],
          });

          await xfs.writeJsonPromise(ppath.join(path, `packages/package-a`, Filename.manifest), {
            bin: `./bin/cli.js`,
          });

          await expect(run(`install`)).resolves.toMatchObject({
            stdout: expect.stringContaining(`package-a-ddd35d: String bin field, but no attached package name`),
          });
        },
      ),
    );

    test(
      `should not build virtual workspaces`,
      makeTemporaryEnv(
        {
          workspaces: [`workspace`],
          dependencies: {
            foo: `workspace:*`,
            'no-deps': `*`,
          },
        },
        async ({path, run, source}) => {
          await xfs.mkdirPromise(ppath.join(path, `workspace`));

          await xfs.writeJsonPromise(ppath.join(path, `workspace`, Filename.manifest), {
            name: `foo`,
            scripts: {
              postinstall: `echo "foo"`,
            },
            peerDependencies: {
              'no-deps': `*`,
            },
          });

          const {stdout} = await run(`install`);

          expect(stdout).toContain(`foo@workspace:foo must be built`);
          expect(stdout).not.toMatch(/foo@virtual:.* must be built/);
          // Should only build once even though the workspace is virtualized
          // through its peer dependency on no-deps.
          expect(stdout.match(/foo@workspace:foo must be built/g)?.length ?? 0).toEqual(1);
        },
      ),
    );

    test(
      `should only print one error message for failed builds`,
      makeTemporaryEnv(
        {
          scripts: {
            postinstall: `exit 1`,
          },
        },
        async ({path, run, source}) => {
          let code;
          let stdout;

          try {
            ({code, stdout} = await run(`install`));
          } catch (error) {
            ({code, stdout} = error);
          }

          expect(code).toEqual(1);
          expect(stdout.match(/couldn't be built successfully/g).length).toEqual(1);
        },
      ),
    );

    test(
      `should not continue running build scripts if one of them fails`,
      makeTemporaryEnv(
        {
          scripts: {
            preinstall: `exit 1`,
            postinstall: `echo 'foo'`,
          },
        },
        async ({path, run, source}) => {
          await expect(run(`install`, `--inline-builds`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.not.stringContaining(`foo`),
          });
        },
      ),
    );

    test(
      `should not mark package as built if any of its scripts fails`,
      makeTemporaryEnv(
        {
          scripts: {
            preinstall: `echo 'foo'`,
            postinstall: `exit 1`,
          },
        },
        async ({path, run, source}) => {
          await expect(run(`install`, `--inline-builds`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(`foo`),
          });

          await expect(run(`install`, `--inline-builds`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(`foo`),
          });
        },
      ),
    );

    test(
      `should not duplicate the build log output on --inline-builds when a build fails`,
      makeTemporaryEnv(
        {
          scripts: {
            postinstall: `echo MARKER_FROM_FAILED_BUILD && exit 1`,
          },
        },
        async ({path, run, source}) => {
          let stdout = ``;
          try {
            await run(`install`, `--inline-builds`);
          } catch (error: any) {
            stdout = error.stdout;
          }

          // Before the fix, both `emit_success_log` and
          // `ChildProcessFailedWithLog` would attach the build log to
          // the install summary, so the report's end-of-run section
          // would dump *two* log files for the same failure (each one
          // containing its own `=== STDOUT ===` header). After the fix
          // only `ChildProcessFailedWithLog`'s log survives.
          const occurrences = (stdout.match(/=== STDOUT ===/g) ?? []).length;
          expect(occurrences).toEqual(1);
        },
      ),
    );

    test(
      `should wait for direct dependencies to finish building`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          'packages/foo': {
            name: `foo`,
            dependencies: {
              bar: `workspace:*`,
            },
            scripts: {
              postinstall: `node -e "require('bar')"`,
            },
          },
          'packages/bar': {
            name: `bar`,
            scripts: {
              postinstall: `sleep 5 && node -e "fs.writeFileSync('index.js', '')"`,
            },
          },
        },
        async ({path, run, source}) => {
          await expect(run(`install`, `--inline-builds`)).resolves.toMatchObject({
            code: 0,
          });
        },
      ),
    );

    test(
      `should wait for indirect dependencies to finish building`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          'packages/foo': {
            name: `foo`,
            dependencies: {
              bar: `workspace:*`,
            },
            scripts: {
              postinstall: `node -e "require('bar')"`,
            },
          },
          'packages/bar': {
            name: `bar`,
            dependencies: {
              baz: `workspace:*`,
            },
          },
          'packages/baz': {
            name: `baz`,
            scripts: {
              postinstall: `sleep 5 && node -e "fs.writeFileSync('index.js', '')"`,
            },
          },
        },
        async ({path, run, source}) => {
          await xfs.writeFilePromise(ppath.join(path, `packages/bar/index.js`), `require('baz')`);
          await expect(run(`install`, `--inline-builds`)).resolves.toMatchObject({
            code: 0,
          });
        },
      ),
    );

    test(
      `should wait for virtual workspace dependencies to finish building`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          'packages/foo': {
            name: `foo`,
            dependencies: {
              bar: `workspace:*`,
            },
            scripts: {
              postinstall: `node -e "require('bar')"`,
            },
          },
          'packages/bar': {
            name: `bar`,
            peerDependencies: {
              'no-deps': `*`,
            },
            scripts: {
              postinstall: `sleep 5 && node -e "fs.writeFileSync('index.js', '')"`,
            },
          },
        },
        async ({path, run, source}) => {
          await expect(run(`install`, `--inline-builds`)).resolves.toMatchObject({
            code: 0,
          });
        },
      ),
    );

    test(
      `should support a self-referencing build dependency`,
      makeTemporaryEnv(
        {
          name: `foo`,
          dependencies: {
            'no-deps': `1.0.0`,
          },
          scripts: {
            postinstall: `echo foo`,
          },
        },
        async ({path, run, source}) => {
          await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
            packageExtensions: {
              'no-deps@*': {
                dependencies: {
                  foo: `workspace:*`,
                },
              },
            },
          });

          await expect(run(`install`, `--inline-builds`)).resolves.toMatchObject({
            code: 0,
          });
        },
      ),
    );

    test(
      `should support a self-referencing virtual workspace build dependency`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
        },
        {
          'packages/foo': {
            name: `foo`,
            peerDependencies: {
              'no-deps': `1.0.0`,
            },
            dependencies: {
              bar: `workspace:*`,
            },
            scripts: {
              postinstall: `echo foo`,
            },
          },
          'packages/bar': {
            name: `bar`,
            dependencies: {
              foo: `workspace:*`,
            },
          },
        },
        async ({path, run, source}) => {
          await expect(run(`install`, `--inline-builds`)).resolves.toMatchObject({
            code: 0,
          });
        },
      ),
    );

    test(
      `it should print a warning when using \`enableScripts: false\``,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps-scripted`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          enableScripts: false,
        });

        const {stdout} = await run(`install`, `--inline-builds`, {
          env: {
            YARN_ENABLE_SCRIPTS: `false`,
          },
        });
        expect(stdout).toContain(`┌ Building packages`);
        expect(stdout).toMatch(/lists build scripts, but its build has been explicitly disabled/g);
      }),
    );

    test(
      `it should print a warning when \`dependenciesMeta[].built: false\`, even when using using \`enableScripts: false\``,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps-scripted`]: `1.0.0`,
        },
        dependenciesMeta: {
          'no-deps-scripted': {
            built: false,
          },
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          enableScripts: false,
        });

        const {stdout} = await run(`install`, `--inline-builds`, {
          env: {
            YARN_ENABLE_SCRIPTS: `false`,
          },
        });

        expect(stdout).toContain(`┌ Building packages`);
        expect(stdout).toMatch(/lists build scripts, but its build has been explicitly disabled/g);
      }),
    );

    test(
      `it should not repeat disabled build warnings until the package is rebuilt`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps-scripted`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          enableScripts: false,
        });

        let {stdout} = await run(`install`, `--inline-builds`, {
          env: {
            YARN_ENABLE_SCRIPTS: `false`,
          },
        });

        expect(stdout).toMatch(/lists build scripts, but its build has been explicitly disabled/g);

        ({stdout} = await run(`install`, `--inline-builds`, {
          env: {
            YARN_ENABLE_SCRIPTS: `false`,
          },
        }));

        expect(stdout).not.toMatch(/lists build scripts, but its build has been explicitly disabled/g);

        ({stdout} = await run(`rebuild`, {
          env: {
            YARN_ENABLE_SCRIPTS: `false`,
          },
        }));

        expect(stdout).toMatch(/lists build scripts, but its build has been explicitly disabled/g);
      }),
    );

    test(
      `it should throw a proper error if not find any locator`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await xfs.mkdirPromise(ppath.join(path, `non-workspace`));

        await xfs.writeJsonPromise(ppath.join(path, `non-workspace`, Filename.manifest), {
          name: `non-workspace`,
        });

        await expect(run(`install`, {cwd: ppath.join(path, `non-workspace`)})).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringMatching(/The nearest package directory \(.+\) doesn't seem to be part of the project declared in .+\./g),
        });
      }),
    );

    test(
      `it should fetch only required packages when using \`--mode=update-lockfile\``,
      makeTemporaryEnv({
        dependencies: {
          [`one-fixed-dep`]: `1.0.0`,
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          dependencies: {
            [`one-fixed-dep`]: `1.0.0`,
            [`no-deps`]: `2.0.0`,
          },
        });

        await xfs.removePromise(ppath.join(path, `.yarn/cache`));
        await xfs.mkdirPromise(ppath.join(path, `.yarn/cache`), {recursive: true});

        await expect(tests.startRegistryRecording(async () => {
          await run(`install`, `--mode=update-lockfile`);
        })).resolves.toEqual([
          {
            type: tests.RequestType.PackageInfo,
            scope: undefined,
            localName: `no-deps`,
          },
          {
            type: tests.RequestType.PackageTarball,
            scope: undefined,
            localName: `no-deps`,
            version: `2.0.0`,
          },
        ]);

        const cacheAfter = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
        expect(cacheAfter.find(entry => entry.includes(`no-deps-npm-2.0.0`))).toBeDefined();
      }),
    );

    test(
      `it should disable immutable installs when using \`--mode=update-lockfile\``,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run}) => {
        await xfs.writeJsonPromise(ppath.join(path, Filename.rc), {
          enableImmutableInstalls: true,
        });

        const {stdout} = await run(`install`, `--mode=update-lockfile`);
        expect(stdout).not.toMatch(/The lockfile would have been created by this install/g);
      }),
    );

    test(
      `it should throw when \`--immutable\` or \`--immutable-cache\` is specified with \`--mode=update-lockfile\``,
      makeTemporaryEnv({}, async ({path, run}) => {
        await expect(run(`install`, `--mode=update-lockfile`, `--immutable`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringMatching(/--immutable and --immutable-cache cannot be used with --mode=update-lockfile/g),
        });
        await expect(run(`install`, `--mode=update-lockfile`, `--immutable-cache`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringMatching(/--immutable and --immutable-cache cannot be used with --mode=update-lockfile/g),
        });
        await expect(run(`install`, `--mode=update-lockfile`, `--immutable`, `--immutable-cache`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringMatching(/--immutable and --immutable-cache cannot be used with --mode=update-lockfile/g),
        });
      }),
    );

    test(
      `it should support registries that return escaped JSON`,
      makeTemporaryEnv({
        dependencies: {
          [`one-range-dep-escaped`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);
      }),
    );

    describe(`up-to-date fast path`, () => {
      it(
        `it should restore a pnpm workspace's node_modules without re-extracting unchanged packages`,
        makeTemporaryEnv({
          private: true,
          workspaces: [`ws`],
        }, {
          nodeLinker: `pnpm`,
        }, async ({path, run, source}) => {
          await xfs.mkdirPromise(ppath.join(path, `ws`));
          await xfs.writeJsonPromise(ppath.join(path, `ws/package.json`), {
            name: `ws`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          });
          await run(`install`, `--no-force`);

          const packagePath = await xfs.realpathPromise(ppath.join(path, `ws/node_modules/no-deps`));
          const marker = ppath.join(packagePath, `marker`);
          await xfs.writeFilePromise(marker, ``);
          await xfs.removePromise(ppath.join(path, `ws/node_modules`));

          await run(`install`, `--no-force`);

          await expect(source(`require('./ws/node_modules/no-deps')`)).resolves.toEqual({name: `no-deps`, version: `1.0.0`});
          await expect(xfs.existsPromise(marker)).resolves.toEqual(true);
        }),
      );

      test(
        `it should skip the install when nothing changed since the previous one`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`);

          // The fast path doesn't validate artifact contents; a
          // corrupted artifact surviving the second install proves the
          // install was skipped.
          const pnpPath = ppath.join(path, Filename.pnpCjs);
          await xfs.writeFilePromise(pnpPath, `corrupted`);

          const {stdout} = await run(`install`);

          // The `--force` part of the message is colorized, so only
          // assert the stable prefix.
          expect(stdout).toContain(`All dependencies are up-to-date, nothing to do.`);
          await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.toEqual(`corrupted`);
        }),
      );

      test(
        `it should run a full install when --force is set`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`);

          const pnpPath = ppath.join(path, Filename.pnpCjs);
          await xfs.writeFilePromise(pnpPath, `corrupted`);

          await run(`install`, `--force`);

          await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.not.toEqual(`corrupted`);
          await expect(source(`require('no-deps')`)).resolves.toEqual({name: `no-deps`, version: `1.0.0`});
        }),
      );

      test(
        `it should run a full install when the lockfile was modified out-of-band`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`);

          const pnpPath = ppath.join(path, Filename.pnpCjs);
          await xfs.writeFilePromise(pnpPath, `corrupted`);

          // Only bump the lockfile mtime; its content is already correct.
          const lockfilePath = ppath.join(path, Filename.lockfile);
          const newTime = new Date(Date.now() + 5000);
          await xfs.utimesPromise(lockfilePath, newTime, newTime);

          await run(`install`);

          await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.not.toEqual(`corrupted`);
        }),
      );

      test(
        `it should run a full install when a workspace manifest changed`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`);

          const pnpPath = ppath.join(path, Filename.pnpCjs);
          await xfs.writeFilePromise(pnpPath, `corrupted`);

          const manifestPath = ppath.join(path, Filename.manifest);
          const newTime = new Date(Date.now() + 5000);
          await xfs.utimesPromise(manifestPath, newTime, newTime);

          await run(`install`);

          await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.not.toEqual(`corrupted`);
        }),
      );

      test(
        `it should run a full install when the linker artifacts are missing`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`);

          const pnpPath = ppath.join(path, Filename.pnpCjs);
          await xfs.removePromise(pnpPath);

          await run(`install`);

          await expect(xfs.existsPromise(pnpPath)).resolves.toEqual(true);
          await expect(source(`require('no-deps')`)).resolves.toEqual({name: `no-deps`, version: `1.0.0`});
        }),
      );

      test(
        `it should run a full install when node_modules was removed`,
        makeTemporaryEnv(
          {
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          },
          {
            nodeLinker: `node-modules`,
          },
          async ({path, run, source}) => {
            await run(`install`);

            await xfs.removePromise(ppath.join(path, Filename.nodeModules));

            await run(`install`);

            await expect(source(`require('no-deps')`)).resolves.toEqual({name: `no-deps`, version: `1.0.0`});
          },
        ),
      );

      test(
        `it should take the fast path when dependencies use registry aliases`,
        makeTemporaryEnv({
          dependencies: {
            [`aliased`]: `npm:no-deps@1.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`);

          // Registry aliases are immutable; they must not disable the
          // fast path. A corrupted artifact surviving the second
          // install proves it was skipped.
          const pnpPath = ppath.join(path, Filename.pnpCjs);
          await xfs.writeFilePromise(pnpPath, `corrupted`);

          await run(`install`);

          await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.toEqual(`corrupted`);
        }),
      );

      test(
        `it should take the fast path with file: tarballs until they change`,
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

          const pnpPath = ppath.join(path, Filename.pnpCjs);
          await xfs.writeFilePromise(pnpPath, `corrupted`);

          // The tarball didn't change: fast path.
          await run(`install`);
          await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.toEqual(`corrupted`);

          // The tarball changed: full install.
          await xfs.copyPromise(destination, noDeps2);
          await run(`install`);

          await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.not.toEqual(`corrupted`);
          await expect(source(`require('pkg/package.json')`)).resolves.toMatchObject({
            version: `2.0.0`,
          });
        }),
      );

      test(
        `it should take the fast path with file: folders until their content changes`,
        makeTemporaryEnv({
          dependencies: {
            [`local-pkg`]: `file:./local-pkg`,
          },
        }, async ({path, run, source}) => {
          await xfs.mkdirPromise(ppath.join(path, `local-pkg`));
          await xfs.writeJsonPromise(ppath.join(path, `local-pkg/package.json`), {name: `local-pkg`, version: `1.0.0`});
          await xfs.writeFilePromise(ppath.join(path, `local-pkg/index.js`), `module.exports = 1;\n`);

          await run(`install`);

          const pnpPath = ppath.join(path, Filename.pnpCjs);
          await xfs.writeFilePromise(pnpPath, `corrupted`);

          // The folder didn't change: fast path.
          await run(`install`);
          await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.toEqual(`corrupted`);

          // The folder content changed: full install.
          await xfs.writeFilePromise(ppath.join(path, `local-pkg/index.js`), `module.exports = 2;\n`);
          await run(`install`);

          await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.not.toEqual(`corrupted`);
          await expect(source(`require('local-pkg')`)).resolves.toEqual(2);
        }),
      );

      test(
        `it should re-run the install when a portal target's manifest changes`,
        makeTemporaryEnv({
          dependencies: {
            [`portaled`]: `portal:./portaled`,
          },
        }, async ({path, run, source}) => {
          await xfs.mkdirPromise(ppath.join(path, `portaled`));
          await xfs.writeJsonPromise(ppath.join(path, `portaled/package.json`), {name: `portaled`, version: `1.0.0`});

          await run(`install`);

          const pnpPath = ppath.join(path, Filename.pnpCjs);
          await xfs.writeFilePromise(pnpPath, `corrupted`);

          // Nothing changed: fast path.
          await run(`install`);
          await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.toEqual(`corrupted`);

          // The portal target's manifest changed: full install.
          await xfs.writeJsonPromise(ppath.join(path, `portaled/package.json`), {
            name: `portaled`,
            version: `1.0.0`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          });

          await run(`install`);

          await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.not.toEqual(`corrupted`);
        }),
      );

      test(
        `it should not take the fast path while builds are pending after --mode=skip-build`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps-scripted`]: `1.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`, `--mode=skip-build`);

          // The skipped builds are still pending; a plain install must
          // run them rather than declare the project up-to-date.
          const {stdout} = await run(`install`, `--inline-builds`);

          expect(stdout).toContain(`no-deps-scripted@npm:1.0.0 must be built because it never has been before`);

          // Once the builds went through, the fast path resumes.
          const {stdout: secondStdout} = await run(`install`);

          expect(secondStdout).toContain(`All dependencies are up-to-date, nothing to do.`);
        }),
      );

      test(
        `it should run a full install when a workspace's node_modules was removed`,
        makeTemporaryEnv(
          {
            private: true,
            workspaces: [`ws`],
            dependencies: {
              [`no-deps`]: `2.0.0`,
            },
          },
          {
            nodeLinker: `node-modules`,
          },
          async ({path, run, source}) => {
            await xfs.mkdirPromise(ppath.join(path, `ws`));
            await xfs.writeJsonPromise(ppath.join(path, `ws/package.json`), {
              name: `ws`,
              dependencies: {
                [`no-deps`]: `1.0.0`,
              },
            });

            await run(`install`);

            // The conflicting version nests inside the workspace's own
            // node_modules; wiping that folder must not be masked by
            // the fast path.
            await expect(xfs.existsPromise(ppath.join(path, `ws/node_modules/no-deps` as PortablePath))).resolves.toEqual(true);

            await xfs.removePromise(ppath.join(path, `ws/node_modules` as PortablePath));

            await run(`install`);

            await expect(xfs.existsPromise(ppath.join(path, `ws/node_modules/no-deps` as PortablePath))).resolves.toEqual(true);
          },
        ),
      );

      test(
        `it should run a full install when the configuration changed`,
        makeTemporaryEnv({
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        }, async ({path, run, source}) => {
          await run(`install`);

          const pnpPath = ppath.join(path, Filename.pnpCjs);
          await xfs.writeFilePromise(pnpPath, `corrupted`);

          await run(`install`, {
            env: {
              YARN_PNP_FALLBACK_MODE: `all`,
            },
          });

          await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.not.toEqual(`corrupted`);
        }),
      );

      // Installs that leave part of the project out
      const partialInstalls: Record<string, (run: tests.Run, path: PortablePath) => Promise<void>> = {
        [`a focused install`]: async run => {
          await run(`workspaces`, `focus`, `foo`);
        },
        [`a production install of every workspace`]: async run => {
          await run(`workspaces`, `focus`, `--all`, `--production`);
        },
        [`a lazy install that follows a production focused install`]: async (run, path) => {
          await run(`workspaces`, `focus`, `foo`, `--production`);

          // By default lazy installs cover every workspace, but they keep
          // the development dependencies out after a production install
          await run(`node`, `-e`, `require('no-deps')`, {
            cwd: ppath.join(path, `packages/foo` as PortablePath),
          });
        },
      };

      for (const [name, runPartialInstall] of Object.entries(partialInstalls)) {
        test(
          `it should run a full install after ${name}`,
          makeTemporaryEnv({
            private: true,
            workspaces: [`packages/*`],
          }, async ({path, run, source}) => {
            await xfs.mkdirpPromise(ppath.join(path, `packages/foo` as PortablePath));
            await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json` as PortablePath), {
              name: `foo`,
              dependencies: {
                [`no-deps`]: `1.0.0`,
              },
              devDependencies: {
                [`one-fixed-dep`]: `1.0.0`,
              },
            });

            await xfs.mkdirpPromise(ppath.join(path, `packages/bar` as PortablePath));
            await xfs.writeJsonPromise(ppath.join(path, `packages/bar/package.json` as PortablePath), {
              name: `bar`,
              dependencies: {
                [`no-deps`]: `2.0.0`,
              },
            });

            await run(`install`);
            await runPartialInstall(run, path);

            const {stdout} = await run(`install`);
            expect(stdout).not.toContain(`All dependencies are up-to-date`);

            // We look at what the linker generated rather than going through
            // `yarn node`, which would run a lazy install of its own
            const pnp = await xfs.readFilePromise(ppath.join(path, Filename.pnpCjs), `utf8`);
            expect(pnp).toContain(`one-fixed-dep`);
            expect(pnp).toContain(`no-deps-npm-2.0.0-`);

            // Now that everything is installed, there's nothing left to do
            await expect(run(`install`)).resolves.toMatchObject({
              stdout: expect.stringContaining(`All dependencies are up-to-date`),
            });
          }),
        );
      }
    });

    for (const nodeLinker of [`pnp`, `node-modules`, `pnpm`]) {
      tests.testIf(
        () => process.platform !== `win32`,
        `it should install deep dependency chains regardless of the main thread stack size (${nodeLinker})`,
        makeTemporaryEnv({
          private: true,
          workspaces: [`packages/*`],
          dependencies: {
            [`pkg-0`]: `workspace:*`,
          },
        }, {
          nodeLinker,
        }, async ({path, run, source}) => {
          // Peer dependency resolution walks the dependency tree recursively
          // (up to 1000 levels deep, like Berry)
          const depth = 900;

          for (let t = 0; t < depth; ++t) {
            await xfs.mkdirPromise(ppath.join(path, `packages/pkg-${t}` as PortablePath), {recursive: true});
            await xfs.writeJsonPromise(ppath.join(path, `packages/pkg-${t}/package.json` as PortablePath), {
              name: `pkg-${t}`,
              version: `1.0.0`,
              dependencies: t + 1 < depth ? {
                [`pkg-${t + 1}`]: `workspace:*`,
              } : {},
            });
          }

          // Run Yarn with a main thread stack smaller than the 1 MiB Windows
          // gives it; the install shouldn't depend on it
          const originalTestBinary = process.env.TEST_BINARY;
          const yarnBinary = originalTestBinary
            ?? require.resolve(`${__dirname}/../../../../../target/release/yarn-bin`);

          const wrapperPath = ppath.join(await xfs.mktempPromise(), `yarn-small-stack` as Filename);
          await xfs.writeFilePromise(wrapperPath, `#!/bin/sh\nulimit -s 512 || exit 1\nexec ${JSON.stringify(yarnBinary)} "$@"\n`, {mode: 0o755});

          process.env.TEST_BINARY = npath.fromPortablePath(wrapperPath);
          try {
            await run(`install`);
          } finally {
            if (typeof originalTestBinary === `undefined`) {
              delete process.env.TEST_BINARY;
            } else {
              process.env.TEST_BINARY = originalTestBinary;
            }
          }

          // The bottom of the chain must have been linked too
          await expect(run(`node`, `-p`, `require.resolve('pkg-${depth - 1}/package.json')`, {
            cwd: ppath.join(path, `packages/pkg-${depth - 2}` as PortablePath),
          })).resolves.toMatchObject({
            stdout: expect.stringContaining(`pkg-${depth - 1}`),
          });
        }),
      );
    }

    // Peer dependency resolution goes up to 1000 levels deep (like Berry)
    const peerResolutionDepthLimit = 1000;

    const writeWorkspaceChain = async (path: PortablePath, depth: number) => {
      for (let t = 0; t < depth; ++t) {
        await xfs.mkdirPromise(ppath.join(path, `packages/pkg-${t}` as PortablePath), {recursive: true});
        await xfs.writeJsonPromise(ppath.join(path, `packages/pkg-${t}/package.json` as PortablePath), {
          name: `pkg-${t}`,
          version: `1.0.0`,
          dependencies: t + 1 < depth ? {
            [`pkg-${t + 1}`]: `workspace:*`,
          } : {},
        });
      }
    };

    test(
      `it should install dependency chains just under the peer dependency resolution limit`,
      makeTemporaryEnv({
        private: true,
        workspaces: [`packages/*`],
        dependencies: {
          [`pkg-0`]: `workspace:*`,
        },
      }, async ({path, run, source}) => {
        await writeWorkspaceChain(path, peerResolutionDepthLimit);

        await run(`install`);

        await expect(run(`node`, `-p`, `require.resolve('pkg-${peerResolutionDepthLimit - 1}/package.json')`, {
          cwd: ppath.join(path, `packages/pkg-${peerResolutionDepthLimit - 2}` as PortablePath),
        })).resolves.toMatchObject({
          stdout: expect.stringContaining(`pkg-${peerResolutionDepthLimit - 1}`),
        });
      }),
    );

    for (const nodeLinker of [`pnp`, `node-modules`, `pnpm`]) {
      test(
        `it should report an error when the dependency chain is deeper than the peer dependency resolution limit (${nodeLinker})`,
        makeTemporaryEnv({
          private: true,
          workspaces: [`packages/*`],
          dependencies: {
            [`pkg-0`]: `workspace:*`,
          },
        }, {
          nodeLinker,
        }, async ({path, run, source}) => {
          await writeWorkspaceChain(path, peerResolutionDepthLimit + 100);

          await expect(run(`install`)).rejects.toThrow(/Encountered a stack overflow when resolving peer dependencies: the dependency tree is more than 1000 levels deep \(… → (pkg-\d+@workspace:pkg-\d+ → ){4}pkg-\d+@workspace:pkg-\d+\)\. This is usually caused by a dependency cycle through peer dependencies, or by an extremely deep dependency chain\./);
        }),
      );
    }

    test(
      `it should install dependency cycles going through peer dependencies`,
      makeTemporaryEnv({
        private: true,
        workspaces: [`packages/*`],
        dependencies: {
          [`pkg-a`]: `workspace:*`,
          [`pkg-c`]: `workspace:*`,
        },
      }, async ({path, run, source}) => {
        // pkg-a -> pkg-b -> pkg-a -> ..., both of them requesting pkg-c
        // as a peer dependency
        for (const [name, next] of [[`pkg-a`, `pkg-b`], [`pkg-b`, `pkg-a`]] as const) {
          await xfs.mkdirPromise(ppath.join(path, `packages/${name}` as PortablePath), {recursive: true});
          await xfs.writeJsonPromise(ppath.join(path, `packages/${name}/package.json` as PortablePath), {
            name,
            version: `1.0.0`,
            dependencies: {
              [next]: `workspace:*`,
            },
            peerDependencies: {
              [`pkg-c`]: `*`,
            },
          });
        }

        await xfs.writeFilePromise(ppath.join(path, `packages/pkg-a/index.js` as PortablePath), `module.exports = require('pkg-b/peer');\n`);
        await xfs.writeFilePromise(ppath.join(path, `packages/pkg-b/peer.js` as PortablePath), `module.exports = require('pkg-c');\n`);

        await xfs.mkdirPromise(ppath.join(path, `packages/pkg-c` as PortablePath), {recursive: true});
        await xfs.writeJsonPromise(ppath.join(path, `packages/pkg-c/package.json` as PortablePath), {
          name: `pkg-c`,
          version: `1.0.0`,
        });
        await xfs.writeFilePromise(ppath.join(path, `packages/pkg-c/index.js` as PortablePath), `module.exports = 42;\n`);

        await run(`install`);

        // pkg-b gets pkg-c through pkg-a, which gets it from the root
        await expect(source(`require('pkg-a')`)).resolves.toEqual(42);
      }),
    );
  });
});
