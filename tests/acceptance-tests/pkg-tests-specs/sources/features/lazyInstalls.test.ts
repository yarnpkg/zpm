import {Filename, PortablePath, ppath, xfs} from '@yarnpkg/fslib';
import {yarn}                               from 'pkg-tests-core';

async function getCacheContent(cacheFolder: PortablePath) {
  const cacheContent = (await xfs.readdirPromise(cacheFolder))
    .filter(file => !file.startsWith(`.`));

  cacheContent.sort();

  return cacheContent;
}

async function setupMonorepo(path: PortablePath, configureFocusedMode = true) {
  if (configureFocusedMode) {
    await yarn.writeConfiguration(path, {
      lazyInstallMode: `focused`,
    });
  }

  const pkg = async (name: string, manifest: Record<string, any>) => {
    await xfs.mkdirpPromise(ppath.join(path, `packages/${name}` as PortablePath));
    await xfs.writeJsonPromise(ppath.join(path, `packages/${name}/package.json` as PortablePath), {name, ...manifest});
  };

  await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
    private: true,
    workspaces: [`packages/*`],
  });

  await pkg(`foo`, {
    dependencies: {
      [`no-deps`]: `1.0.0`,
    },
  });

  await pkg(`bar`, {
    dependencies: {
      [`no-deps`]: `2.0.0`,
    },
  });

  await pkg(`baz`, {
    dependencies: {
      [`one-fixed-dep`]: `1.0.0`,
    },
  });
}

/**
 * Same shape as `setupMonorepo`, except that `bar` depends on the `foo`
 * workspace through a registry range rather than a `workspace:` one (which
 * `enableTransparentWorkspaces` resolves to the workspace itself).
 */
async function setupMonorepoWithTransparentWorkspace(path: PortablePath, range: string) {
  await setupMonorepo(path);

  await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json` as PortablePath), {
    name: `foo`,
    version: `1.0.0`,
    dependencies: {
      [`no-deps`]: `1.0.0`,
    },
  });

  await xfs.writeJsonPromise(ppath.join(path, `packages/bar/package.json` as PortablePath), {
    name: `bar`,
    dependencies: {
      [`foo`]: range,
      [`no-deps`]: `2.0.0`,
    },
  });
}

describe(`Features`, () => {
  describe(`Lazy installs`, () => {
    test(
      `it should not run install when running a command twice in a row`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        // Wait a tiny bit to ensure different timestamps would be detectable
        await new Promise(resolve => setTimeout(resolve, 10));

        await run(`node`, `-e`, `console.log('hello')`);

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toEqual(stateBefore.mtimeMs);
      }),
    );

    test(
      `it should run install when package.json is modified`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        // Wait a tiny bit to ensure different timestamps
        await new Promise(resolve => setTimeout(resolve, 10));

        const manifestPath = ppath.join(path, Filename.manifest);
        const manifest = await xfs.readJsonPromise(manifestPath);
        manifest.dependencies[`one-fixed-dep`] = `1.0.0`;
        await xfs.writeJsonPromise(manifestPath, manifest);

        await run(`node`, `-e`, `console.log('hello')`);

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toBeGreaterThan(stateBefore.mtimeMs);

        await expect(source(`require('one-fixed-dep')`)).resolves.toMatchObject({
          name: `one-fixed-dep`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it should run install when project configuration is modified`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        await new Promise(resolve => setTimeout(resolve, 10));

        await yarn.writeConfiguration(path, {
          preferInteractive: true,
        });

        await run(`node`, `-e`, `console.log('hello')`);

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toBeGreaterThan(stateBefore.mtimeMs);
      }),
    );

    test(
      `it should run install when user configuration is modified`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        // Wait a tiny bit to ensure different timestamps
        await new Promise(resolve => setTimeout(resolve, 10));

        const userConfigPath = ppath.join(path, `..` as PortablePath);
        await yarn.writeConfiguration(userConfigPath, {
          preferInteractive: true,
        });

        await run(`node`, `-e`, `console.log('hello')`);

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toBeGreaterThan(stateBefore.mtimeMs);
      }),
    );

    test(
      `it should leave the project alone when the install isn't allowed to change the lockfile`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        await yarn.writeConfiguration(path, {
          enableImmutableInstalls: true,
        });

        // The configuration changed, but the install it triggers changes nothing
        await run(`node`, `-e`, `require('no-deps')`);

        const pnpPath = ppath.join(path, Filename.pnpCjs);
        const pnp = await xfs.readFilePromise(pnpPath, `utf8`);

        const manifestPath = ppath.join(path, Filename.manifest);
        const manifest = await xfs.readJsonPromise(manifestPath);
        manifest.dependencies[`one-fixed-dep`] = `1.0.0`;
        await xfs.writeJsonPromise(manifestPath, manifest);

        await expect(run(`node`, `-e`, `require('one-fixed-dep')`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`The lockfile would have been modified by this install`),
        });

        await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.toEqual(pnp);
      }),
    );

    test(
      `it should run install when the lockfile alone is modified`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const originalLockfile = await xfs.readFilePromise(lockfilePath, `utf8`);

        // Gives us a second lockfile for the same manifest
        await run(`set`, `resolution`, `no-deps@npm:^1.0.0`, `npm:1.0.0`);

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.0.0`,
        });

        // What pulling changes or switching branches often comes down to
        await xfs.writeFilePromise(lockfilePath, originalLockfile);

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.1.0`,
        });
      }),
    );

    test(
      `it should run install only once when the lockfile is touched`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const newTime = new Date(Date.now() + 5000);
        await xfs.utimesPromise(lockfilePath, newTime, newTime);

        await run(`node`, `-e`, `console.log('hello')`);

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toBeGreaterThan(stateBefore.mtimeMs);

        await new Promise(resolve => setTimeout(resolve, 10));

        await run(`node`, `-e`, `console.log('hello')`);

        const stateEventually = await xfs.statPromise(installStatePath);
        expect(stateEventually.mtimeMs).toEqual(stateAfter.mtimeMs);
      }),
    );

    test(
      `it should run install when the lockfile is modified while builds are pending`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^1.0.0`,
          [`no-deps-scripted`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const originalLockfile = await xfs.readFilePromise(lockfilePath, `utf8`);

        await run(`set`, `resolution`, `no-deps@npm:^1.0.0`, `npm:1.0.0`);
        await run(`install`, `--mode=skip-build`, `--force`);

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        await new Promise(resolve => setTimeout(resolve, 10));

        // The pending builds are left to the next `yarn install`; they
        // don't make every command reinstall the project
        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.0.0`,
        });

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toEqual(stateBefore.mtimeMs);

        await xfs.writeFilePromise(lockfilePath, originalLockfile);

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.1.0`,
        });
      }),
    );

    test(
      `it should keep a focused install focused when the lockfile alone is modified`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await setupMonorepo(path);

        await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json` as PortablePath), {
          name: `foo`,
          dependencies: {
            [`no-deps`]: `^1.0.0`,
          },
        });

        await run(`install`);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const originalLockfile = await xfs.readFilePromise(lockfilePath, `utf8`);

        await run(`set`, `resolution`, `no-deps@npm:^1.0.0`, `npm:1.0.0`);

        const cacheFolder = ppath.join(path, `.yarn/cache` as PortablePath);
        await xfs.removePromise(cacheFolder);

        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        await expect(getCacheContent(cacheFolder)).resolves.toEqual([
          expect.stringContaining(`no-deps-npm-1.0.0-`),
        ]);

        await xfs.writeFilePromise(lockfilePath, originalLockfile);

        await expect(source(`require('no-deps')`, {
          cwd: ppath.join(path, `packages/foo` as PortablePath),
        })).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.1.0`,
        });

        // The other workspaces are still left out
        const cacheContent = await getCacheContent(cacheFolder);
        expect(cacheContent).toContainEqual(expect.stringContaining(`no-deps-npm-1.1.0-`));
        expect(cacheContent).not.toContainEqual(expect.stringContaining(`no-deps-npm-2.0.0-`));
        expect(cacheContent).not.toContainEqual(expect.stringContaining(`one-fixed-dep-npm-1.0.0-`));
      }),
    );

    test(
      `it should keep devDependencies out when the lockfile alone is modified after a production focused install`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await setupMonorepo(path, false);

        await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json` as PortablePath), {
          name: `foo`,
          dependencies: {
            [`no-deps`]: `^1.0.0`,
          },
          devDependencies: {
            [`no-deps-bins`]: `1.0.0`,
          },
        });

        await run(`install`);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const originalLockfile = await xfs.readFilePromise(lockfilePath, `utf8`);

        await run(`set`, `resolution`, `no-deps@npm:^1.0.0`, `npm:1.0.0`);
        await run(`workspaces`, `focus`, `foo`, `--production`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        await xfs.writeFilePromise(lockfilePath, originalLockfile);

        // By default the lazy install covers the whole project ...
        await expect(source(`require('no-deps')`, {
          cwd: ppath.join(path, `packages/foo` as PortablePath),
        })).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.1.0`,
        });

        const pnpPath = ppath.join(path, Filename.pnpCjs);
        await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.toContain(`one-fixed-dep-npm-1.0.0-`);

        // ... but not what the production install left out on purpose
        await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.not.toContain(`no-deps-bins`);

        // Which only an explicit install brings back
        const {stdout} = await run(`install`);
        expect(stdout).not.toContain(`All dependencies are up-to-date`);

        await expect(xfs.readFilePromise(pnpPath, `utf8`)).resolves.toContain(`no-deps-bins-npm-1.0.0-`);
        await expect(xfs.readFilePromise(lockfilePath, `utf8`)).resolves.toEqual(originalLockfile);
      }),
    );

    test(
      `it should not run install when the project still has no lockfile after a focused install`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepo(path);

        // Focused installs don't write the lockfile
        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});
        await expect(xfs.existsPromise(ppath.join(path, Filename.lockfile))).resolves.toEqual(false);

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        await new Promise(resolve => setTimeout(resolve, 10));

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/foo` as PortablePath),
        });

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toEqual(stateBefore.mtimeMs);
      }),
    );

    test(
      `it should not run install when the active workspace is covered by a focused install`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepo(path);
        await run(`install`);
        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        await new Promise(resolve => setTimeout(resolve, 10));

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/foo` as PortablePath),
        });

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toEqual(stateBefore.mtimeMs);
      }),
    );

    test(
      `it should not run install after a production focused install`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepo(path);

        // A devDependency on another workspace: production installs leave it out
        await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json` as PortablePath), {
          name: `foo`,
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
          devDependencies: {
            [`bar`]: `workspace:*`,
          },
        });

        await run(`install`);
        await run(`workspaces`, `focus`, `foo`, `--production`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        await new Promise(resolve => setTimeout(resolve, 10));

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/foo` as PortablePath),
        });

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toEqual(stateBefore.mtimeMs);
      }),
    );

    test(
      `it should not run install after an immutable install`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepo(path);
        await run(`install`);
        await run(`install`, `--immutable`);

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        await new Promise(resolve => setTimeout(resolve, 10));

        // --immutable only validates the install, so it mustn't make the
        // configuration look different to the next command
        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/foo` as PortablePath),
        });

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toEqual(stateBefore.mtimeMs);
      }),
    );

    test(
      `it should keep devDependencies out when a production focused install gets extended`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepo(path);

        await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json` as PortablePath), {
          name: `foo`,
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
          devDependencies: {
            [`one-fixed-dep`]: `1.0.0`,
          },
        });

        await run(`install`);
        await run(`workspaces`, `focus`, `foo`, `--production`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        // A command from another workspace extends the focused install
        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/bar` as PortablePath),
        });

        const pnp = await xfs.readFilePromise(ppath.join(path, `.pnp.cjs` as PortablePath), `utf8`);
        expect(pnp).not.toContain(`one-fixed-dep`);
      }),
    );

    test(
      `it should extend a focused install when the active workspace is missing and the lockfile is fresh`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await setupMonorepo(path);
        await run(`install`);

        const cacheFolder = ppath.join(path, `.yarn/cache` as PortablePath);
        await xfs.removePromise(cacheFolder);

        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/bar` as PortablePath),
        });

        await expect(source(`require('no-deps')`, {
          cwd: ppath.join(path, `packages/foo` as PortablePath),
        })).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.0.0`,
        });

        await expect(source(`require('no-deps')`, {
          cwd: ppath.join(path, `packages/bar` as PortablePath),
        })).resolves.toMatchObject({
          name: `no-deps`,
          version: `2.0.0`,
        });

        await expect(getCacheContent(cacheFolder)).resolves.toEqual([
          expect.stringContaining(`no-deps-npm-1.0.0-`),
          expect.stringContaining(`no-deps-npm-2.0.0-`),
        ]);
      }),
    );

    test(
      `it should extend a focused install when a workspace is reached through a semver range`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepoWithTransparentWorkspace(path, `^1.0.0`);
        await run(`install`);

        const cacheFolder = ppath.join(path, `.yarn/cache` as PortablePath);
        await xfs.removePromise(cacheFolder);

        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/bar` as PortablePath),
        });

        // A full install would have fetched baz's dependencies as well
        await expect(getCacheContent(cacheFolder)).resolves.toEqual([
          expect.stringContaining(`no-deps-npm-1.0.0-`),
          expect.stringContaining(`no-deps-npm-2.0.0-`),
        ]);
      }),
    );

    test(
      `it should extend a focused install when a workspace is reached through a tag`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepoWithTransparentWorkspace(path, `latest`);
        await run(`install`);

        const cacheFolder = ppath.join(path, `.yarn/cache` as PortablePath);
        await xfs.removePromise(cacheFolder);

        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/bar` as PortablePath),
        });

        await expect(getCacheContent(cacheFolder)).resolves.toEqual([
          expect.stringContaining(`no-deps-npm-1.0.0-`),
          expect.stringContaining(`no-deps-npm-2.0.0-`),
        ]);
      }),
    );

    test(
      `it should consider the lockfile fresh regardless of the rules that aren't used by the project`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepo(path);

        // The lockfile only stores the rules that are used; should the freshness check
        // disagree with the install about which ones they are, we'd get a full install.
        await yarn.writeConfiguration(path, {
          lazyInstallMode: `focused`,
          catalog: {
            [`left-pad`]: `1.0.0`,
          },
          packageExtensions: {
            [`left-pad@*`]: {
              dependencies: {[`no-deps`]: `1.0.0`},
            },
            [`no-deps@*`]: {
              peerDependenciesMeta: {[`left-pad`]: {optional: true}},
            },
          },
        });

        await run(`install`);

        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));
        expect(Object.keys(lockfile.project.packageExtensions)).toEqual([`no-deps@*`]);

        const cacheFolder = ppath.join(path, `.yarn/cache` as PortablePath);
        await xfs.removePromise(cacheFolder);

        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/bar` as PortablePath),
        });

        await expect(getCacheContent(cacheFolder)).resolves.toEqual([
          expect.stringContaining(`no-deps-npm-1.0.0-`),
          expect.stringContaining(`no-deps-npm-2.0.0-`),
        ]);
      }),
    );

    test(
      `it should run a full lazy install by default`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepo(path, false);

        await run(`install`);

        const cacheFolder = ppath.join(path, `.yarn/cache` as PortablePath);
        await xfs.removePromise(cacheFolder);

        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/bar` as PortablePath),
        });

        await expect(getCacheContent(cacheFolder)).resolves.toEqual([
          expect.stringContaining(`no-deps-npm-1.0.0-`),
          expect.stringContaining(`no-deps-npm-2.0.0-`),
          expect.stringContaining(`one-fixed-dep-npm-1.0.0-`),
        ]);
      }),
    );

    test(
      `it should fall back to a full lazy install when the project configuration changes`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepo(path);
        await run(`install`);

        const cacheFolder = ppath.join(path, `.yarn/cache` as PortablePath);
        await xfs.removePromise(cacheFolder);

        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        await yarn.writeConfiguration(path, {
          lazyInstallMode: `focused`,
          preferInteractive: true,
        });

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/bar` as PortablePath),
        });

        await expect(getCacheContent(cacheFolder)).resolves.toEqual([
          expect.stringContaining(`no-deps-npm-1.0.0-`),
          expect.stringContaining(`no-deps-npm-2.0.0-`),
          expect.stringContaining(`one-fixed-dep-npm-1.0.0-`),
        ]);
      }),
    );

    test(
      `it should treat transitive workspace dependencies as covered by focused installs`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await yarn.writeConfiguration(path, {
          lazyInstallMode: `focused`,
        });

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          private: true,
          workspaces: [`packages/*`],
        });

        await xfs.mkdirpPromise(ppath.join(path, `packages/app` as PortablePath));
        await xfs.writeJsonPromise(ppath.join(path, `packages/app/package.json` as PortablePath), {
          name: `app`,
          dependencies: {
            lib: `workspace:*`,
          },
        });

        await xfs.mkdirpPromise(ppath.join(path, `packages/lib` as PortablePath));
        await xfs.writeJsonPromise(ppath.join(path, `packages/lib/package.json` as PortablePath), {
          name: `lib`,
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        });

        await run(`install`);
        await run(`workspaces`, `focus`, `app`, {cwd: path});

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        await new Promise(resolve => setTimeout(resolve, 10));

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/lib` as PortablePath),
        });

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toEqual(stateBefore.mtimeMs);
      }),
    );

    test(
      `it should include optional workspace dependencies in focused install coverage`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await yarn.writeConfiguration(path, {
          lazyInstallMode: `focused`,
        });

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          private: true,
          workspaces: [`packages/*`],
        });

        await xfs.mkdirpPromise(ppath.join(path, `packages/app` as PortablePath));
        await xfs.writeJsonPromise(ppath.join(path, `packages/app/package.json` as PortablePath), {
          name: `app`,
          optionalDependencies: {
            lib: `workspace:*`,
          },
        });

        await xfs.mkdirpPromise(ppath.join(path, `packages/lib` as PortablePath));
        await xfs.writeJsonPromise(ppath.join(path, `packages/lib/package.json` as PortablePath), {
          name: `lib`,
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        });

        await run(`install`);
        await run(`workspaces`, `focus`, `app`, {cwd: path});

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        await new Promise(resolve => setTimeout(resolve, 10));

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/lib` as PortablePath),
        });

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toEqual(stateBefore.mtimeMs);
      }),
    );

    test(
      `it should fall back to a full install when a fresh focused install has an incomplete stale lockfile`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await setupMonorepo(path);
        await run(`install`);

        const cacheFolder = ppath.join(path, `.yarn/cache` as PortablePath);
        await xfs.removePromise(cacheFolder);

        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        const lockfilePath = ppath.join(path, `yarn.lock` as PortablePath);
        const lockfile = await xfs.readJsonPromise(lockfilePath);
        delete lockfile.entries[`one-fixed-dep@npm:1.0.0`];
        await xfs.writeJsonPromise(lockfilePath, lockfile);

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/bar` as PortablePath),
        });

        await expect(source(`require('one-fixed-dep')`, {
          cwd: ppath.join(path, `packages/baz` as PortablePath),
        })).resolves.toMatchObject({
          name: `one-fixed-dep`,
          version: `1.0.0`,
        });

        await expect(getCacheContent(cacheFolder)).resolves.toEqual([
          expect.stringContaining(`no-deps-npm-1.0.0-`),
          expect.stringContaining(`no-deps-npm-2.0.0-`),
          expect.stringContaining(`one-fixed-dep-npm-1.0.0-`),
        ]);
      }),
    );

    test(
      `it should use a focused reinstall when a focused install is stale but the lockfile is fresh`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepo(path);
        await run(`install`);

        const cacheFolder = ppath.join(path, `.yarn/cache` as PortablePath);
        await xfs.removePromise(cacheFolder);

        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        const fooManifestPath = ppath.join(path, `packages/foo/package.json` as PortablePath);
        await xfs.writeJsonPromise(fooManifestPath, await xfs.readJsonPromise(fooManifestPath));

        await run(`node`, `-e`, `require('no-deps')`, {
          cwd: ppath.join(path, `packages/bar` as PortablePath),
        });

        await expect(getCacheContent(cacheFolder)).resolves.toEqual([
          expect.stringContaining(`no-deps-npm-1.0.0-`),
          expect.stringContaining(`no-deps-npm-2.0.0-`),
        ]);
      }),
    );

    test(
      `it should fall back to a full install when a focused install is stale and the lockfile is stale`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await setupMonorepo(path);
        await run(`install`);
        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        const barManifestPath = ppath.join(path, `packages/bar/package.json` as PortablePath);
        const barManifest = await xfs.readJsonPromise(barManifestPath);
        barManifest.dependencies[`one-fixed-dep`] = `1.0.0`;
        await xfs.writeJsonPromise(barManifestPath, barManifest);

        await run(`node`, `-e`, `require('one-fixed-dep')`, {
          cwd: ppath.join(path, `packages/bar` as PortablePath),
        });

        await expect(source(`require('one-fixed-dep')`, {
          cwd: ppath.join(path, `packages/baz` as PortablePath),
        })).resolves.toMatchObject({
          name: `one-fixed-dep`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it should not write install state in update-lockfile mode`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepo(path);
        await run(`install`);
        await run(`workspaces`, `focus`, `foo`, {cwd: ppath.join(path, `packages/foo` as PortablePath)});

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        await new Promise(resolve => setTimeout(resolve, 10));

        await run(`install`, `--mode=update-lockfile`);

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).toEqual(stateBefore.mtimeMs);
      }),
    );
  });
});
