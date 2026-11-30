import {Filename, PortablePath, ppath, xfs} from '@yarnpkg/fslib';
import {tests, yarn}                        from 'pkg-tests-core';

const {testIf} = tests;

const linuxSystem = {
  YARN_CPU_OVERRIDE: `x64`,
  YARN_OS_OVERRIDE: `linux`,
  YARN_LIBC_OVERRIDE: `glibc`,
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

        // Only the root workspace depends on the engine
        const {stdout: why} = await run(`why`, `@yarnpkg/node`, {env: linuxSystem});
        expect(why).toContain(`root-workspace@workspace:`);
        expect(why).not.toContain(`foo@workspace:`);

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

    describe(`laziness`, () => {
      test(
        `it should only download the Node.js engine of a fresh clone when it's called`,
        makeTemporaryEnv({
          private: true,
          workspaces: [`packages/*`],
          devEngines: {
            node: `^21.0.0`,
          },
        }, async ({path, run}) => {
          await xfs.mkdirpPromise(ppath.join(path, `packages/foo`));
          await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json`), {
            name: `foo`,
            scripts: {
              [`check-version`]: `node --version`,
            },
          });

          await run(`install`, {env: linuxSystem});

          // The Node.js builds are platform-specific, so they aren't even
          // downloaded when the engine gets added
          await expect(isCached(path, `@yarnpkg-node-linux-x64-builtin-21.0.0`)).resolves.toEqual(false);

          await simulateFreshClone(path);
          await run(`install`, {env: linuxSystem});

          await expect(isCached(path, `@yarnpkg-node-linux-x64-builtin-21.0.0`)).resolves.toEqual(false);

          // The scripts of the other workspaces download it through their PATH
          await expect(run(`check-version`, {cwd: ppath.join(path, `packages/foo`), env: linuxSystem})).resolves.toMatchObject({
            stdout: `node-v21.0.0-linux-x64\n`,
          });

          await expect(isCached(path, `@yarnpkg-node-linux-x64-builtin-21.0.0`)).resolves.toEqual(true);
        }),
      );

      test(
        `it should let dependenciesMeta disable the laziness of the engines`,
        makeTemporaryEnv({
          devEngines: {
            node: `^21.0.0`,
          },
          dependenciesMeta: {
            [`@yarnpkg/node`]: {
              lazy: false,
            },
          },
        }, async ({path, run}) => {
          await run(`install`, {env: linuxSystem});

          await simulateFreshClone(path);
          await run(`install`, {env: linuxSystem});

          await expect(isCached(path, `@yarnpkg-node-linux-x64-builtin-21.0.0`)).resolves.toEqual(true);
        }),
      );

      test(
        `it should only download the Python engine of a fresh clone when it's called`,
        makeTemporaryEnv({
          devEngines: {
            python: `~3.11.0`,
          },
          scripts: {
            [`check-python`]: `python --version`,
          },
        }, async ({path, run}) => {
          await run(`install`, {env: linuxSystem});

          await simulateFreshClone(path);
          await run(`install`, {env: linuxSystem});

          await expect(isCached(path, `@yarnpkg-python-linux-x64-builtin-3.11.9-20240301`)).resolves.toEqual(false);

          await expect(run(`check-python`, {env: linuxSystem})).resolves.toMatchObject({
            stdout: `cpython-3.11.9-x86_64-unknown-linux-gnu\n`,
          });

          await expect(isCached(path, `@yarnpkg-python-linux-x64-builtin-3.11.9-20240301`)).resolves.toEqual(true);
        }),
      );

      test(
        `it should always download the Python engine when venv islands use it`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
          devEngines: {
            python: `~3.11.0`,
          },
        }, {
          [`app`]: {name: `app`, version: `1.0.0`},
        }, async ({path, run}) => {
          await yarn.writeConfiguration(path, {
            unstableIslands: {
              main: {workspaces: [`app`], linker: `venv`},
            },
          });

          await run(`install`, {env: linuxSystem});

          await simulateFreshClone(path);
          await run(`install`, {env: linuxSystem});

          await expect(isCached(path, `@yarnpkg-python-linux-x64-builtin-3.11.9-20240301`)).resolves.toEqual(true);
        }),
      );
    });

    describe(`venv islands`, () => {
      const configureIsland = async (path: PortablePath, island: Record<string, any> = {}) => {
        const registryUrl = await tests.startPackageServer();

        await yarn.writeConfiguration(path, {
          pypiRegistryServer: `${registryUrl}/simple/`,
          unstableIslands: {
            main: {workspaces: [`app`], linker: `venv`, ...island},
          },
        });
      };

      const islandHas = async (path: PortablePath, ident: string) => {
        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));
        return JSON.stringify(lockfile.islands.main).includes(`"${ident}@`);
      };

      test(
        `it should resolve the PyPI packages of the islands for the Python engine`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
          devEngines: {
            python: `~3.12.0`,
          },
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-python-dep`]: `pypi:1.0.0`}},
        }, async ({path, run}) => {
          await configureIsland(path);

          // pypi-python-dep only depends on pypi-no-deps on Python 3.13+; the
          // engine takes precedence over the pythonVersion setting
          await run(`install`, `--mode=update-lockfile`, {env: {...linuxSystem, YARN_PYTHON_VERSION: `3.13`}});

          await expect(islandHas(path, `pypi-python-dep`)).resolves.toEqual(true);
          await expect(islandHas(path, `pypi-no-deps`)).resolves.toEqual(false);
        }),
      );

      test(
        `it should let the islands override the Python engine with their own pythonVersion`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
          devEngines: {
            python: `~3.12.0`,
          },
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-python-dep`]: `pypi:1.0.0`}},
        }, async ({path, run}) => {
          await configureIsland(path, {pythonVersion: `3.13`});

          await run(`install`, `--mode=update-lockfile`, {env: linuxSystem});

          await expect(islandHas(path, `pypi-no-deps`)).resolves.toEqual(true);
        }),
      );

      test(
        `it should resolve the islands again when the Python engine changes`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
          devEngines: {
            python: `~3.12.0`,
          },
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-python-dep`]: `pypi:1.0.0`}},
        }, async ({path, run}) => {
          await configureIsland(path);

          await run(`install`, `--mode=update-lockfile`, {env: {...linuxSystem, YARN_PYTHON_VERSION: `3.12`}});
          await expect(islandHas(path, `pypi-no-deps`)).resolves.toEqual(false);

          const manifest = await xfs.readJsonPromise(ppath.join(path, Filename.manifest));
          await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {...manifest, devEngines: {python: `3.13.1-20240201`}});

          await run(`install`, `--mode=update-lockfile`, {env: {...linuxSystem, YARN_PYTHON_VERSION: `3.12`}});
          await expect(islandHas(path, `pypi-no-deps`)).resolves.toEqual(true);
        }),
      );

      testIf(
        `venvLinker`,
        `it should create the venvs of the islands with the Python engine`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
          devEngines: {
            python: `~3.11.0`,
          },
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-no-deps`]: `pypi:1.0.0`}},
        }, async ({path, run}) => {
          await configureIsland(path);

          await run(`install`, {env: linuxSystem});

          const pyvenvCfg = await xfs.readFilePromise(ppath.join(path, `app/.venv/pyvenv.cfg`), `utf8`);

          expect(pyvenvCfg).toContain(`version = 3.11.9\n`);
          expect(pyvenvCfg).toMatch(/^home = .*@yarnpkg\/python-linux-x64\/bin$/m);
          expect(pyvenvCfg).toMatch(/^executable = .*@yarnpkg\/python-linux-x64\/bin\/python3\.11$/m);

          expect(xfs.existsSync(ppath.join(path, `app/.venv/lib/python3.11/site-packages/pypi_no_deps`))).toEqual(true);
        }),
      );
    });
  });
});
