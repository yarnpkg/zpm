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

async function writeVersionFiles(path: PortablePath, versions: {node?: string, python?: string}) {
  if (typeof versions.node !== `undefined`)
    await xfs.writeFilePromise(ppath.join(path, `.node-version`), `${versions.node}\n`);

  if (typeof versions.python !== `undefined`) {
    await xfs.writeFilePromise(ppath.join(path, `.python-version`), `${versions.python}\n`);
  }
}

describe(`Features`, () => {
  describe(`Version files`, () => {
    test(
      `it should add the Node.js engine to the dependencies of the root workspace`,
      makeTemporaryEnv({
      }, async ({path, run, source}) => {
        await writeVersionFiles(path, {node: `^21.0.0`});

        await run(`install`, {env: linuxSystem});

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);
        expect(lockfile).toContain(`@yarnpkg/node@builtin:^21.0.0`);
        expect(lockfile).toContain(`@yarnpkg/node-linux-x64@builtin:21.0.0`);

        // The engines affect the dependencies of the root workspace without
        // its manifest saying so, so the lockfile records them
        const lockfileData = JSON.parse(lockfile);
        expect(lockfileData.project.engines).toEqual({node: `^21.0.0`});
      }),
    );

    test(
      `it should run the scripts of the root workspace with the Node.js engine`,
      makeTemporaryEnv({
        scripts: {
          [`check-version`]: `node --version`,
        },
      }, async ({path, run, source}) => {
        await writeVersionFiles(path, {node: `^21.0.0`});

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
      }, async ({path, run, source}) => {
        await writeVersionFiles(path, {node: `^21.0.0`});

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
      }, async ({path, run, source}) => {
        await writeVersionFiles(path, {node: `^21.0.0`});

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
      }, async ({path, run, source}) => {
        await writeVersionFiles(path, {node: `^21.0.0`});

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
        scripts: {
          [`check-version`]: `node --version`,
        },
      }, async ({path, run, source}) => {
        await writeVersionFiles(path, {node: `^21.0.0`});

        await run(`install`, {env: linuxSystem});

        await expect(run(`check-version`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v20.0.0-linux-x64\n`,
        });
      }),
    );

    test(
      `it should keep the lockfile fresh across installs`,
      makeTemporaryEnv({
      }, async ({path, run, source}) => {
        await writeVersionFiles(path, {node: `^21.0.0`});

        await run(`install`, {env: linuxSystem});

        await expect(run(`install`, `--immutable`, {env: linuxSystem})).resolves.toMatchObject({
          code: 0,
        });
      }),
    );

    test(
      `it should update the lockfile when the engine changes`,
      makeTemporaryEnv({
      }, async ({path, run, source}) => {
        await writeVersionFiles(path, {node: `^21.0.0`});

        await run(`install`, {env: linuxSystem});

        await writeVersionFiles(path, {node: `^20.0.0`});

        await run(`install`, {env: linuxSystem});

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);
        expect(lockfile).toContain(`@yarnpkg/node@builtin:^20.0.0`);
        expect(lockfile).not.toContain(`@yarnpkg/node@builtin:^21.0.0`);
      }),
    );

    test(
      `it should install again when a version file changes`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await writeVersionFiles(path, {node: `^21.0.0`});
        await run(`install`, {env: linuxSystem});

        // No manifest changed, but the install before running the command
        // notices the new version
        await writeVersionFiles(path, {node: `^20.0.0`});

        await expect(run(`node`, `--version`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `node-v20.0.0-linux-x64\n`,
        });
      }),
    );

    test(
      `it should ignore the versions it can't install`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        await writeVersionFiles(path, {node: `lts/*`});

        const {stdout} = await run(`install`, {env: linuxSystem});
        expect(stdout).toContain(`.node-version: lts/* isn't a version Yarn can install; the file is ignored`);

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);
        expect(lockfile).not.toContain(`@yarnpkg/node`);
      }),
    );

    test(
      `it should add the Python engine to the dependencies of the root workspace`,
      makeTemporaryEnv({
      }, async ({path, run, source}) => {
        await writeVersionFiles(path, {python: `^3.11.0`});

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
      }, async ({path, run, source}) => {
        await writeVersionFiles(path, {python: `~3.11.0`});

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
        scripts: {
          [`check-python`]: `python --version`,
        },
      }, async ({path, run, source}) => {
        await writeVersionFiles(path, {python: `3.12.1-20240101`});

        await run(`install`, {env: linuxSystem});

        await expect(run(`check-python`, {env: linuxSystem})).resolves.toMatchObject({
          stdout: `cpython-3.12.1-x86_64-unknown-linux-gnu\n`,
        });
      }),
    );

    test(
      `it should support both engines at once`,
      makeTemporaryEnv({
        scripts: {
          [`check-versions`]: `node --version && python --version`,
        },
      }, async ({path, run, source}) => {
        await writeVersionFiles(path, {node: `^21.0.0`, python: `^3.12.0`});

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
        }, async ({path, run}) => {
          await writeVersionFiles(path, {node: `^21.0.0`});

          await xfs.mkdirpPromise(ppath.join(path, `packages/foo`));
          await xfs.writeJsonPromise(ppath.join(path, `packages/foo/package.json`), {
            name: `foo`,
            scripts: {
              [`check-version`]: `node --version`,
            },
          });

          await run(`install`, {env: linuxSystem});

          // The build gets downloaded when the engine gets added, for the
          // lockfile to record its checksum
          await expect(isCached(path, `@yarnpkg-node-linux-x64-builtin-21.0.0`)).resolves.toEqual(true);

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
          dependenciesMeta: {
            [`@yarnpkg/node`]: {
              lazy: false,
            },
          },
        }, async ({path, run}) => {
          await writeVersionFiles(path, {node: `^21.0.0`});

          await run(`install`, {env: linuxSystem});

          await simulateFreshClone(path);
          await run(`install`, {env: linuxSystem});

          await expect(isCached(path, `@yarnpkg-node-linux-x64-builtin-21.0.0`)).resolves.toEqual(true);
        }),
      );

      test(
        `it should only download the Python engine of a fresh clone when it's called`,
        makeTemporaryEnv({
          scripts: {
            [`check-python`]: `python --version`,
          },
        }, async ({path, run}) => {
          await writeVersionFiles(path, {python: `~3.11.0`});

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
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, ecosystem: `pypi`},
        }, async ({path, run}) => {
          await writeVersionFiles(path, {python: `~3.11.0`});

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

        await yarn.setWorkspaceEcosystem(path, island.workspaces ?? [`app`], `pypi`);
      };

      const islandHas = async (path: PortablePath, ident: string) => {
        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));
        return JSON.stringify(lockfile.islands.main).includes(`"${ident}@`);
      };

      test(
        `it should resolve the PyPI packages of the islands for the Python engine`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-python-dep`]: `pypi:1.0.0`}},
        }, async ({path, run}) => {
          await writeVersionFiles(path, {python: `~3.12.0`});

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
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-python-dep`]: `pypi:1.0.0`}},
        }, async ({path, run}) => {
          await writeVersionFiles(path, {python: `~3.12.0`});

          await configureIsland(path, {pythonVersion: `3.13`});

          await run(`install`, `--mode=update-lockfile`, {env: linuxSystem});

          await expect(islandHas(path, `pypi-no-deps`)).resolves.toEqual(true);
        }),
      );

      test(
        `it should resolve the islands again when the Python engine changes`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-python-dep`]: `pypi:1.0.0`}},
        }, async ({path, run}) => {
          await writeVersionFiles(path, {python: `~3.12.0`});

          await configureIsland(path);

          await run(`install`, `--mode=update-lockfile`, {env: {...linuxSystem, YARN_PYTHON_VERSION: `3.12`}});
          await expect(islandHas(path, `pypi-no-deps`)).resolves.toEqual(false);

          await writeVersionFiles(path, {python: `3.13.1-20240201`});

          await run(`install`, `--mode=update-lockfile`, {env: {...linuxSystem, YARN_PYTHON_VERSION: `3.12`}});
          await expect(islandHas(path, `pypi-no-deps`)).resolves.toEqual(true);
        }),
      );

      testIf(
        `venvLinker`,
        `it should create the venvs of the islands with the Python engine`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-no-deps`]: `pypi:1.0.0`}},
        }, async ({path, run}) => {
          await writeVersionFiles(path, {python: `~3.11.0`});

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

    describe(`island version files`, () => {
      const configureIsland = async (path: PortablePath, island: Record<string, any>) => {
        const registryUrl = await tests.startPackageServer();

        await yarn.writeConfiguration(path, {
          pypiRegistryServer: `${registryUrl}/simple/`,
          unstableIslands: {
            main: island,
          },
        });

        if (island.linker === `venv`) {
          await yarn.setWorkspaceEcosystem(path, island.workspaces, `pypi`);
        }
      };

      const islandHas = async (path: PortablePath, ident: string) => {
        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));
        return JSON.stringify(lockfile.islands.main).includes(`"${ident}@`);
      };

      test(
        `it should run the scripts of an island with the Node.js version of its own .node-version`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`, `other`],
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, scripts: {[`check-version`]: `node --version`}},
          [`other`]: {name: `other`, version: `1.0.0`, scripts: {[`check-version`]: `node --version`}},
        }, async ({path, run}) => {
          await writeVersionFiles(path, {node: `^21.0.0`});
          await writeVersionFiles(ppath.join(path, `app`), {node: `^20.0.0`});

          await configureIsland(path, {workspaces: [`app`], linker: `node-modules`});

          await run(`install`, {env: linuxSystem});

          await expect(islandHas(path, `@yarnpkg/node`)).resolves.toEqual(true);

          await expect(run(`check-version`, {cwd: ppath.join(path, `app`), env: linuxSystem})).resolves.toMatchObject({
            stdout: `node-v20.0.0-linux-x64\n`,
          });

          // The workspaces outside of the island keep the engine of the project
          await expect(run(`check-version`, {cwd: ppath.join(path, `other`), env: linuxSystem})).resolves.toMatchObject({
            stdout: `node-v21.0.0-linux-x64\n`,
          });
        }),
      );

      test(
        `it should resolve the PyPI packages of an island for the Python version of its own .python-version`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-python-dep`]: `pypi:1.0.0`}},
        }, async ({path, run}) => {
          await writeVersionFiles(path, {python: `~3.12.0`});
          await writeVersionFiles(ppath.join(path, `app`), {python: `3.13.1-20240201`});

          await configureIsland(path, {workspaces: [`app`], linker: `venv`});

          // pypi-python-dep only depends on pypi-no-deps on Python 3.13+
          await run(`install`, `--mode=update-lockfile`, {env: linuxSystem});

          await expect(islandHas(path, `@yarnpkg/python`)).resolves.toEqual(true);
          await expect(islandHas(path, `pypi-no-deps`)).resolves.toEqual(true);
        }),
      );

      test(
        `it should use the Python version of the project for the islands without a .python-version`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-python-dep`]: `pypi:1.0.0`}},
        }, async ({path, run}) => {
          await writeVersionFiles(path, {python: `~3.12.0`});
          await writeVersionFiles(ppath.join(path, `app`), {node: `^20.0.0`});

          await configureIsland(path, {workspaces: [`app`], linker: `venv`});

          await run(`install`, `--mode=update-lockfile`, {env: {...linuxSystem, YARN_PYTHON_VERSION: `3.13`}});

          await expect(islandHas(path, `@yarnpkg/python`)).resolves.toEqual(false);
          await expect(islandHas(path, `pypi-no-deps`)).resolves.toEqual(false);
        }),
      );

      test(
        `it should let the pythonVersion of an island take precedence over its .python-version`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-python-dep`]: `pypi:1.0.0`}},
        }, async ({path, run}) => {
          await writeVersionFiles(ppath.join(path, `app`), {python: `~3.12.0`});

          await configureIsland(path, {workspaces: [`app`], linker: `venv`, pythonVersion: `3.13`});

          await run(`install`, `--mode=update-lockfile`, {env: linuxSystem});

          await expect(islandHas(path, `pypi-no-deps`)).resolves.toEqual(true);
        }),
      );

      test(
        `it should reject islands whose workspaces declare different versions`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`, `lib`],
        }, {
          [`app`]: {name: `app`, version: `1.0.0`},
          [`lib`]: {name: `lib`, version: `1.0.0`},
        }, async ({path, run}) => {
          await writeVersionFiles(ppath.join(path, `app`), {node: `^20.0.0`});
          await writeVersionFiles(ppath.join(path, `lib`), {node: `^21.0.0`});

          await configureIsland(path, {workspaces: [`app`, `lib`], linker: `node-modules`});

          await expect(run(`install`, {env: linuxSystem})).rejects.toMatchObject({
            stdout: expect.stringContaining(`The workspaces of the main island disagree on the version to use`),
          });
        }),
      );

      test(
        `it should warn about the island version files Yarn can't use`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
        }, {
          [`app`]: {name: `app`, version: `1.0.0`},
        }, async ({path, run}) => {
          await writeVersionFiles(ppath.join(path, `app`), {node: `lts/*`});

          await configureIsland(path, {workspaces: [`app`], linker: `node-modules`});

          const {stdout} = await run(`install`, {env: linuxSystem});
          expect(stdout).toContain(`app/.node-version: lts/* isn't a version Yarn can install; the file is ignored`);
        }),
      );

      testIf(
        `venvLinker`,
        `it should create the venvs of an island with the Python version of its own .python-version`,
        makeTemporaryMonorepoEnv({
          workspaces: [`app`],
        }, {
          [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-no-deps`]: `pypi:1.0.0`}, scripts: {[`check-versions`]: `node --version && python --version`}},
        }, async ({path, run}) => {
          await writeVersionFiles(path, {python: `~3.11.0`});
          await writeVersionFiles(ppath.join(path, `app`), {node: `^20.0.0`, python: `~3.12.0`});

          await configureIsland(path, {workspaces: [`app`], linker: `venv`});

          await run(`install`, {env: linuxSystem});

          const pyvenvCfg = await xfs.readFilePromise(ppath.join(path, `app/.venv/pyvenv.cfg`), `utf8`);

          expect(pyvenvCfg).toContain(`version = 3.12.2\n`);
          expect(pyvenvCfg).toMatch(/^executable = .*python-linux-x64.*\/bin\/python3\.12$/m);

          // The engines aren't Python modules; they stay out of the venv
          expect(xfs.existsSync(ppath.join(path, `app/.venv/lib/python3.12/site-packages/pypi_no_deps`))).toEqual(true);
          expect(xfs.existsSync(ppath.join(path, `app/.venv/lib/python3.12/site-packages/@yarnpkg`))).toEqual(false);

          await expect(run(`check-versions`, {cwd: ppath.join(path, `app`), env: linuxSystem})).resolves.toMatchObject({
            stdout: `node-v20.0.0-linux-x64\ncpython-3.12.2-x86_64-unknown-linux-gnu\n`,
          });
        }),
      );
    });
  });
});
