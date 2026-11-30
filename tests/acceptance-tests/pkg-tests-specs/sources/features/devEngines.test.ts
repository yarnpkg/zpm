import {Filename, PortablePath, ppath, xfs} from '@yarnpkg/fslib';

const linuxSystem = {
  YARN_CPU_OVERRIDE: `x64`,
  YARN_OS_OVERRIDE: `linux`,
  YARN_LIBC_OVERRIDE: `glibc`,
};

describe(`Features`, () => {
  describe(`devEngines`, () => {
    test(
      `it should add the Node.js engine to the dependencies of the root workspace`,
      makeTemporaryEnv({
        devEngines: {
          node: `^21.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, {env: linuxSystem});

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);
        expect(lockfile).toContain(`@yarnpkg/node@builtin:^21.0.0`);
        expect(lockfile).toContain(`@yarnpkg/node-linux-x64@builtin:21.0.0`);
      }),
    );

    test(
      `it should run the scripts of the root workspace with the Node.js engine`,
      makeTemporaryEnv({
        devEngines: {
          node: `^21.0.0`,
        },
        scripts: {
          [`check-version`]: `node --version`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, {env: linuxSystem});

        await expect(run(`check-version`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v21.0.0-linux-x64\n`,
        });

        await expect(run(`node`, `--version`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v21.0.0-linux-x64\n`,
        });
      }),
    );

    test(
      `it should run the scripts of the other workspaces with the Node.js engine, without making it one of their dependencies`,
      makeTemporaryEnv({
        private: true,
        workspaces: [`packages/*`],
        devEngines: {
          node: `^21.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.mkdirpPromise(ppath.join(path, `packages/foo`));
        await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json`), {
          name: `foo`,
          scripts: {
            [`check-version`]: `node --version`,
          },
        });

        await run(`install`, {env: linuxSystem});

        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));

        expect(lockfile.entries[`root-workspace@workspace:^`].resolution.dependencies).toEqual({
          [`@yarnpkg/node`]: `builtin:^21.0.0`,
        });

        expect(lockfile.entries[`foo@workspace:^`].resolution.dependencies).toBeUndefined();

        await expect(run(`check-version`, {cwd: ppath.join(path, `packages/foo`), env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v21.0.0-linux-x64\n`,
        });
      }),
    );

    test(
      `it should run the build scripts of the dependencies with the Node.js engine`,
      makeTemporaryEnv({
        dependencies: {
          [`dep`]: `file:./dep`,
        },
        devEngines: {
          node: `^21.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.mkdirpPromise(ppath.join(path, `dep`));
        await xfs.writeJsonPromise(ppath.join(path, `dep/package.json`), {
          name: `dep`,
          version: `1.0.0`,
          scripts: {
            postinstall: `node --version > "$PROJECT_CWD/node-version.txt"`,
          },
        });

        await run(`install`, {env: linuxSystem});

        await expect(xfs.readFilePromise(ppath.join(path, `node-version.txt`), `utf8`)).resolves.toEqual(`node-v21.0.0-linux-x64\n`);
      }),
    );

    test(
      `it should let the dependencies of a package take precedence over the engines`,
      makeTemporaryEnv({
        private: true,
        workspaces: [`packages/*`],
        devEngines: {
          node: `^21.0.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.mkdirpPromise(ppath.join(path, `packages/foo`));
        await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json`), {
          name: `foo`,
          dependencies: {
            [`@yarnpkg/node`]: `builtin:^20.0.0`,
          },
          scripts: {
            [`check-version`]: `node --version`,
          },
        });

        await run(`install`, {env: linuxSystem});

        await expect(run(`check-version`, {cwd: ppath.join(path, `packages/foo`), env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v20.0.0-linux-x64\n`,
        });
      }),
    );

    test(
      `it should let the root workspace declare the engine package itself`,
      makeTemporaryEnv({
        devDependencies: {
          [`@yarnpkg/node`]: `builtin:^20.0.0`,
        },
        devEngines: {
          node: `^21.0.0`,
        },
        scripts: {
          [`check-version`]: `node --version`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, {env: linuxSystem});

        await expect(run(`check-version`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v20.0.0-linux-x64\n`,
        });
      }),
    );

    test(
      `it should keep the lockfile fresh across installs`,
      makeTemporaryEnv({
        devEngines: {
          node: `^21.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, {env: linuxSystem});

        await expect(run(`install`, `--immutable`, {env: linuxSystem})).resolves.toMatchObject({
          code: 0,
        });
      }),
    );

    test(
      `it should update the lockfile when the engine changes`,
      makeTemporaryEnv({
        devEngines: {
          node: `^21.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, {env: linuxSystem});

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          devEngines: {
            node: `^20.0.0`,
          },
        });

        await run(`install`, {env: linuxSystem});

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);
        expect(lockfile).toContain(`@yarnpkg/node@builtin:^20.0.0`);
        expect(lockfile).not.toContain(`@yarnpkg/node@builtin:^21.0.0`);
      }),
    );

    test(
      `it should ignore the devEngines entries it doesn't know about`,
      makeTemporaryEnv({
        devEngines: {
          runtime: {
            name: `node`,
            version: `>=20`,
          },
          node: {
            version: `^21.0.0`,
          },
        },
      }, async ({path, run, source}) => {
        await run(`install`, {env: linuxSystem});

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);
        expect(lockfile).not.toContain(`@yarnpkg/node`);
      }),
    );

    test(
      `it should add the Python engine to the dependencies of the root workspace`,
      makeTemporaryEnv({
        devEngines: {
          python: `^3.11.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, {env: linuxSystem});

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);

        // The release the build comes from is part of the locator
        expect(lockfile).toContain(`@yarnpkg/python@builtin:3.12.2-20240301`);
        expect(lockfile).toContain(`@yarnpkg/python-linux-x64@builtin:3.12.2-20240301`);
      }),
    );

    test(
      `it should run the scripts with the Python engine`,
      makeTemporaryEnv({
        private: true,
        workspaces: [`packages/*`],
        devEngines: {
          python: `~3.11.0`,
        },
      }, async ({path, run, source}) => {
        await xfs.mkdirpPromise(ppath.join(path, `packages/foo`));
        await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json`), {
          name: `foo`,
          scripts: {
            [`check-python`]: `python --version && python3 --version`,
          },
        });

        await run(`install`, {env: linuxSystem});

        await expect(run(`check-python`, {cwd: ppath.join(path, `packages/foo`), env: linuxSystem})).resolves.toMatchObject({
          stdout: `cpython-3.11.9-x86_64-unknown-linux-gnu\ncpython-3.11.9-x86_64-unknown-linux-gnu\n`,
        });

        // The whole distribution is installed, not just the binary
        const {stdout} = await run(`bin`, `python`, {env: linuxSystem});
        const pythonLib = ppath.join(ppath.dirname(ppath.dirname(stdout.trim() as PortablePath)), `lib/python3.11/os.py`);
        await expect(xfs.readFilePromise(pythonLib, `utf8`)).resolves.toEqual(`# cpython-3.11.9-x86_64-unknown-linux-gnu\n`);
      }),
    );

    test(
      `it should install the Python build pinned by the lockfile`,
      makeTemporaryEnv({
        devEngines: {
          python: `3.12.1-20240101`,
        },
        scripts: {
          [`check-python`]: `python --version`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, {env: linuxSystem});

        await expect(run(`check-python`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `cpython-3.12.1-x86_64-unknown-linux-gnu\n`,
        });
      }),
    );

    test(
      `it should support both engines at once`,
      makeTemporaryEnv({
        devEngines: {
          node: `^21.0.0`,
          python: `^3.12.0`,
        },
        scripts: {
          [`check-versions`]: `node --version && python --version`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, {env: linuxSystem});

        await expect(run(`check-versions`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v21.0.0-linux-x64\ncpython-3.12.2-x86_64-unknown-linux-gnu\n`,
        });
      }),
    );
  });
});
