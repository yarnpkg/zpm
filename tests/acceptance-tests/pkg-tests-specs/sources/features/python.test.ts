import {Filename, PortablePath, ppath, xfs} from '@yarnpkg/fslib';
import {exec, tests, yarn}                  from 'pkg-tests-core';

const {PYPI_AUTH_TOKEN, testIf} = tests;

async function setupVenvProject(path: PortablePath, config: Record<string, any> = {}) {
  const registryUrl = await tests.startPackageServer();

  const configuration = {
    pypiRegistryServer: `${registryUrl}/simple/`,
    unstableIslands: {
      main: {workspaces: [`app`], linker: `venv`},
    },
    ...config,
  };

  await yarn.writeConfiguration(path, configuration);

  // The workspaces of the venv islands are those of Python
  for (const island of Object.values<any>(configuration.unstableIslands))
    if (island.linker === `venv`)
      await yarn.setWorkspaceEcosystem(path, island.workspaces, `pypi`);

  return registryUrl;
}

async function pythonEval(run: any, path: PortablePath, code: string) {
  const {stdout} = await run(`python`, `-c`, code, {cwd: ppath.join(path, `app` as PortablePath)});
  return stdout.trim();
}

describe(`Features`, () => {
  describe(`Python`, () => {
    test(`it should resolve through PEP 691, PEP 503, and without PEP 658 metadata`, makeTemporaryEnv({}, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();

      for (const flavor of [`simple`, `simple-html`, `simple-nometa`]) {
        await xfs.removePromise(ppath.join(path, `yarn.lock`));
        await xfs.removePromise(ppath.join(path, `.yarn`));

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          dependencies: {[`pypi-one-dep`]: `pypi:1.0.0`},
        });

        await yarn.writeConfiguration(path, {
          pypiRegistryServer: `${registryUrl}/${flavor}/`,
        });

        await run(`install`);

        const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
        expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.1.0`))).toEqual(true);
      }
    }));

    test(`it should reject artifacts whose sha256 doesn't match the index`, makeTemporaryEnv({}, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();

      // PEP 691 advertises the hash in `hashes`, PEP 503 in the URL fragment
      for (const flavor of [`simple`, `simple-html`]) {
        await xfs.removePromise(ppath.join(path, `yarn.lock`));
        await xfs.removePromise(ppath.join(path, `.yarn`));

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          dependencies: {[`pypi-bad-hash`]: `pypi:1.0.0`},
        });

        await yarn.writeConfiguration(path, {
          pypiRegistryServer: `${registryUrl}/${flavor}/`,
        });

        await expect(run(`install`)).rejects.toThrow(/Checksum mismatch/);
      }
    }));

    test(`it should not fetch packages with platform variants outside islands`, makeTemporaryEnv({
      // A regular workspace reaches a platform-only
      // package (pywin32) through the greedy resolution
      dependencies: {[`pypi-windows-dep`]: `pypi:1.0.0`},
    }, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();
      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `${registryUrl}/simple/`,
        supportedArchitectures: [{os: [`darwin`], cpu: [`arm64`, `x64`]}, {os: [`linux`], cpu: [`x64`, `arm64`], libc: [`glibc`]}, {os: [`win32`], cpu: [`x64`]}],
      });

      await run(`install`);

      const lockfile = await xfs.readFilePromise(ppath.join(path, `yarn.lock`), `utf8`);
      expect(lockfile).toContain(`pypi-windows-only`);
    }));

    test(`it should read dependencies from PEP 658 metadata without downloading wheels`, makeTemporaryEnv({
      dependencies: {[`pypi-one-dep`]: `pypi:1.0.0`},
    }, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();
      await yarn.writeConfiguration(path, {pypiRegistryServer: `${registryUrl}/simple/`});

      tests.pypiMetadataRequests.length = 0;
      await run(`install`);

      expect(tests.pypiMetadataRequests).toContain(`pypi_one_dep-1.0.0-py3-none-any.whl`);
    }));

    test(`it should authenticate against protected indexes`, makeTemporaryEnv({
      dependencies: {[`pypi-no-deps`]: `pypi:1.0.0`},
    }, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();

      await yarn.writeConfiguration(path, {pypiRegistryServer: `${registryUrl}/simple-auth/`});
      await expect(run(`install`)).rejects.toThrow();

      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `${registryUrl}/simple-auth/`,
        pypiAuthToken: `\${TEST_PYPI_TOKEN}`,
      });

      await run(`install`, {env: {TEST_PYPI_TOKEN: PYPI_AUTH_TOKEN}});

      const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
      expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.0.0`))).toEqual(true);
    }));

    test(`it should route packages to their index through packageRules`, makeTemporaryEnv({
      dependencies: {[`pypi-no-deps`]: `pypi:1.0.0`, [`pypi-entry-points`]: `pypi:1.0.0`},
    }, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();

      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `${registryUrl}/simple/`,
        packageRules: [{
          ecosystemFilter: `pypi`,
          packageFilter: `pypi-no-deps`,
          pypiRegistryServer: `${registryUrl}/simple-auth/`,
          pypiAuthToken: PYPI_AUTH_TOKEN,
        }],
      });

      await run(`install`);

      const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
      expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.0.0`))).toEqual(true);
      expect(cacheEntries.some(entry => entry.includes(`pypi-entry-points-pypi-1.0.0`))).toEqual(true);
    }));

    test(`it should authenticate through source rules with a registry filter written without the protocol`, makeTemporaryEnv({
      dependencies: {[`pypi-no-deps`]: `pypi:1.0.0`},
    }, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();

      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `${registryUrl}/simple-auth/`,
        sourceRules: [{
          registryFilter: `${registryUrl.replace(/^https?:/, ``)}/simple-auth`,
          pypiAuthToken: PYPI_AUTH_TOKEN,
        }],
      });

      await run(`install`);

      const cacheEntries = await xfs.readdirPromise(ppath.join(path, `.yarn/cache`));
      expect(cacheEntries.some(entry => entry.includes(`pypi-no-deps-pypi-1.0.0`))).toEqual(true);
    }));

    test(`it shouldn't apply source rules with a registry filter written without the protocol to other indexes`, makeTemporaryEnv({
      dependencies: {[`pypi-no-deps`]: `pypi:1.0.0`},
    }, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();

      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `${registryUrl}/simple-auth/`,
        sourceRules: [{
          registryFilter: `${registryUrl.replace(/^https?:/, ``)}/simple`,
          pypiAuthToken: PYPI_AUTH_TOKEN,
        }],
      });

      await expect(run(`install`)).rejects.toThrow(/401 Unauthorized/);
    }));

    testIf(`venvLinker`, `it should honor pypiMinimalAgeGate`, makeTemporaryMonorepoEnv({
      workspaces: [`app`],
    }, {
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-age-gated`]: `pypi:*`, [`pypi-yanked`]: `pypi:*`}},
    }, async ({path, run}) => {
      await setupVenvProject(path, {pypiMinimalAgeGate: `5d`});
      await run(`install`);

      await expect(pythonEval(run, path, `import pypi_age_gated, pypi_yanked; print(pypi_age_gated.VALUE, pypi_yanked.VALUE)`)).resolves.toEqual(`1.1.0 1.0.0`);
    }));

    testIf(`venvLinker`, `it should backtrack across PyPI versions`, makeTemporaryMonorepoEnv({
      workspaces: [`app`],
    }, {
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-conflict-a`]: `pypi:*`, [`pypi-no-deps`]: `pypi:<1.1`}},
    }, async ({path, run}) => {
      await setupVenvProject(path);
      await run(`install`);

      await expect(pythonEval(run, path, `import pypi_conflict_a, pypi_no_deps; print(pypi_conflict_a.VALUE, pypi_no_deps.VALUE)`)).resolves.toEqual(`1.0.0 1.0.0`);
    }));

    testIf(`venvLinker`, `it should apply the island's overrides to the requirements of local projects`, makeTemporaryMonorepoEnv({
      workspaces: [`app`, `lib`],
    }, {
      // A project overriding the range its path dependency declares
      // (uv's override-dependencies)
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`lib`]: `workspace:^`, [`pypi-no-deps`]: `pypi:==1.1.0`}, resolutions: {[`pypi-no-deps`]: `pypi:==1.1.0`}},
      [`lib`]: {name: `lib`, version: `1.0.0`, dependencies: {[`pypi-no-deps`]: `pypi:<1.1`}},
    }, async ({path, run}) => {
      await setupVenvProject(path);
      await run(`install`);

      await expect(pythonEval(run, path, `import pypi_no_deps; print(pypi_no_deps.VALUE)`)).resolves.toEqual(`1.1.0`);
    }));

    testIf(`venvLinker`, `it should use the local project when another dependency requires it by version`, makeTemporaryMonorepoEnv({
      workspaces: [`app`, `lib`, `plugin`],
    }, {
      // The plugin links the local lib (path
      // source), while app asks for it with a version range, which no
      // release on the index satisfies; uv uses the local project for both
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`plugin`]: `workspace:^`, [`pypi-local-lib`]: `pypi:>=9`}},
      [`plugin`]: {name: `plugin`, version: `1.0.0`, dependencies: {[`pypi-local-lib`]: `workspace:^`}},
      [`lib`]: {name: `pypi-local-lib`, version: `1.0.0`},
    }, async ({path, run}) => {
      await xfs.writeFilePromise(ppath.join(path, `lib/pyproject.toml` as PortablePath), `[project]\nname = "pypi-local-lib"\nversion = "1.0.0"\n`);
      await xfs.mkdirpPromise(ppath.join(path, `lib/pypi_local_lib` as PortablePath));
      await xfs.writeFilePromise(ppath.join(path, `lib/pypi_local_lib/__init__.py` as PortablePath), `VALUE = "local"\n`);

      await setupVenvProject(path, {
        unstableIslands: {
          main: {workspaces: [`app`], linker: `venv`},
        },
      });

      await run(`install`);

      await expect(pythonEval(run, path, `import pypi_local_lib; print(pypi_local_lib.VALUE)`)).resolves.toEqual(`local`);
    }));

    testIf(`venvLinker`, `it should solve the island again when a workspace of the project it depends on changes`, makeTemporaryMonorepoEnv({
      workspaces: [`app`, `lib`],
    }, {
      // The environment of the island holds what the workspaces of other
      // trees depend on as well
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`lib`]: `workspace:^`}},
      [`lib`]: {name: `lib`, version: `1.0.0`, dependencies: {[`pypi-no-deps`]: `pypi:==1.0.0`}},
    }, async ({path, run}) => {
      await setupVenvProject(path);
      await run(`install`);

      const hasLockedPackage = async () => {
        const lockfile = JSON.parse(await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`));
        return Object.keys(lockfile.islands.main).some(key => key.startsWith(`pypi-no-deps@`));
      };

      await expect(pythonEval(run, path, `import pypi_no_deps; print(pypi_no_deps.VALUE)`)).resolves.toEqual(`1.0.0`);
      await expect(hasLockedPackage()).resolves.toEqual(true);

      // Nothing the island locked tells it that the package isn't needed
      // anymore; the dependencies of the workspace are part of its inputs
      await xfs.writeJsonPromise(ppath.join(path, `lib/package.json` as PortablePath), {name: `lib`, version: `1.0.0`});
      await run(`install`);

      await expect(hasLockedPackage()).resolves.toEqual(false);
    }));

    testIf(`venvLinker`, `it should evaluate markers for the current platform`, makeTemporaryMonorepoEnv({
      workspaces: [`app`],
    }, {
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-marker-deps`]: `pypi:1.0.0`}},
    }, async ({path, run}) => {
      await setupVenvProject(path, {
        supportedArchitectures: [{os: [`darwin`], cpu: [`arm64`]}, {os: [`linux`], cpu: [`x64`], libc: [`glibc`]}],
      });

      await run(`install`);

      const lockfile = await xfs.readFilePromise(ppath.join(path, `yarn.lock`), `utf8`);
      expect(lockfile).toContain(`pypi-no-deps`);
      expect(lockfile).toContain(`pypi-entry-points`);
      expect(lockfile).not.toContain(`pypi-never`);
      expect(lockfile).not.toContain(`pypi-old-python`);

      const result = JSON.parse(await pythonEval(run, path, `import importlib.util, json; print(json.dumps([importlib.util.find_spec(m) is not None for m in ["pypi_no_deps", "pypi_entry_points"]]))`));
      expect(result).toEqual(process.platform === `darwin` ? [true, false] : [false, true]);
    }));

    testIf(`venvLinker`, `it should install a wheel shared by several platforms on each of them`, makeTemporaryMonorepoEnv({
      workspaces: [`app`],
    }, {
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-universal2`]: `pypi:1.0.0`}},
    }, async ({path, run}) => {
      // Both macOS architectures get the same universal2 wheel; whichever
      // the tests run on must find it
      await setupVenvProject(path, {
        supportedArchitectures: [{os: [`darwin`], cpu: [`arm64`, `x64`]}, {os: [`linux`], cpu: [`x64`, `arm64`], libc: [`glibc`]}, {os: [`win32`], cpu: [`x64`]}],
      });

      await run(`install`);

      await expect(pythonEval(run, path, `import pypi_universal2; print(pypi_universal2.VALUE)`)).resolves.toEqual(`1.0.0`);
    }));

    testIf(`venvLinker`, `it should skip packages without artifacts for the current platform when their markers exclude it`, makeTemporaryMonorepoEnv({
      workspaces: [`app`],
    }, {
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-windows-dep`]: `pypi:1.0.0`}},
    }, async ({path, run}) => {
      await setupVenvProject(path, {
        supportedArchitectures: [{os: [`darwin`], cpu: [`arm64`, `x64`]}, {os: [`linux`], cpu: [`x64`, `arm64`], libc: [`glibc`]}, {os: [`win32`], cpu: [`x64`]}],
      });

      await run(`install`);

      // Locked for Windows, never installed elsewhere
      const lockfile = await xfs.readFilePromise(ppath.join(path, `yarn.lock`), `utf8`);
      expect(lockfile).toContain(`pypi-windows-only`);

      const result = JSON.parse(await pythonEval(run, path, `import importlib.util, json; print(json.dumps([importlib.util.find_spec(m) is not None for m in ["pypi_windows_dep", "pypi_no_deps", "pypi_windows_only"]]))`));
      expect(result).toEqual([true, true, false]);
    }));

    testIf(`venvLinker`, `it should lock platform-specific wheels for every supported architecture but only fetch the current one`, makeTemporaryMonorepoEnv({
      workspaces: [`app`],
    }, {
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-platform-specific`]: `pypi:1.0.0`}},
    }, async ({path, run}) => {
      await setupVenvProject(path, {
        pythonVersion: `3.12`,
        supportedArchitectures: [{os: [`darwin`], cpu: [`arm64`, `x64`]}, {os: [`linux`], cpu: [`x64`, `arm64`], libc: [`glibc`]}],
      });

      // The link step would need a Python 3.12 interpreter, which isn't
      // needed to check what gets locked and fetched
      await run(`install`, `--mode=update-lockfile`, {env: {YARN_PYTHON_VERSION: `3.12`}});

      const lockfile = await xfs.readFilePromise(ppath.join(path, `yarn.lock`), `utf8`);
      for (const tag of [`macosx_11_0_arm64`, `macosx_10_12_x86_64`, `manylinux_2_17_x86_64`, `manylinux_2_17_aarch64`])
        expect(lockfile).toContain(`cp312-cp312-${tag}`);

      expect(lockfile).not.toContain(`cp311`);
      expect(lockfile).not.toContain(`cp313`);

      const allEntries = (await xfs.readdirPromise(ppath.join(path, `.yarn/cache`))).filter(entry => entry.startsWith(`pypi-platform-specific`));
      expect(allEntries).toHaveLength(4);

      // Same lockfile, but only the current architecture is supported: a
      // single artifact gets downloaded, and the lockfile doesn't change
      await xfs.removePromise(ppath.join(path, `.yarn/cache`));
      await yarn.writeConfiguration(path, {
        ...(await yarn.readConfiguration(path)),
        supportedArchitectures: undefined,
      });

      await run(`install`, `--mode=update-lockfile`, {env: {YARN_PYTHON_VERSION: `3.12`}});

      const currentEntries = (await xfs.readdirPromise(ppath.join(path, `.yarn/cache`))).filter(entry => entry.startsWith(`pypi-platform-specific`));
      expect(currentEntries).toHaveLength(1);
    }));

    testIf(`venvLinker`, `it should create a standard virtualenv`, makeTemporaryMonorepoEnv({
      workspaces: [`app`],
    }, {
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-entry-points`]: `pypi:1.0.0`, [`pypi-no-deps`]: `pypi:1.0.0`}},
    }, async ({path, run}) => {
      await setupVenvProject(path);
      await run(`install`);

      const venv = ppath.join(path, `app/.venv` as PortablePath);

      expect(await xfs.existsPromise(ppath.join(venv, `pyvenv.cfg`))).toEqual(true);
      expect(await xfs.existsPromise(ppath.join(venv, `bin/pypi-entry-points` as PortablePath))).toEqual(true);

      // The venv must work without going through Yarn
      const {stdout} = await exec.execFile(ppath.join(venv, `bin/python` as PortablePath), [`-c`, `import sys, pypi_no_deps; print(sys.prefix == sys.base_prefix, pypi_no_deps.VALUE)`], {cwd: path, env: {...process.env, PYTHONPATH: ``}} as any);
      expect(stdout.trim()).toEqual(`False 1.0.0`);

      const script = await exec.execFile(ppath.join(venv, `bin/pypi-entry-points` as PortablePath), [`hello`], {cwd: path} as any);
      expect(script.stdout.trim()).toEqual(`hello`);

      // A second install must not rebuild the venv
      const stat = await xfs.statPromise(ppath.join(venv, `pyvenv.cfg`));
      await run(`install`);
      expect((await xfs.statPromise(ppath.join(venv, `pyvenv.cfg`))).mtimeMs).toEqual(stat.mtimeMs);
    }));

    testIf(`venvLinker`, `it should build source distributions into wheels`, makeTemporaryMonorepoEnv({
      workspaces: [`app`],
    }, {
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-sdist-only`]: `pypi:1.0.0`}},
    }, async ({path, run}) => {
      await setupVenvProject(path);
      await run(`install`);

      // `_built.py` is generated by the fixture's build backend; the sdist
      // doesn't contain it. The dependency comes from the sdist's PKG-INFO.
      await expect(pythonEval(run, path, `import pypi_sdist_only, pypi_no_deps; print(pypi_sdist_only.VALUE, pypi_sdist_only.BUILT_BY, pypi_no_deps.VALUE)`)).resolves.toEqual(`1.0.0 yarn-test-backend 1.1.0`);

      const builtFolder = ppath.join(path, `.yarn/global/pypi-built` as PortablePath);
      const builtWheels = await xfs.readdirPromise(builtFolder);
      expect(builtWheels).toEqual([expect.stringMatching(/^pypi-sdist-only-.*\.whl$/)]);

      // The built wheel is cached machine-wide: recreating the venv reuses it
      const builtWheel = ppath.join(builtFolder, builtWheels[0]!);
      const stat = await xfs.statPromise(builtWheel);

      await xfs.removePromise(ppath.join(path, `app/.venv` as PortablePath));
      await run(`install`);

      expect((await xfs.statPromise(builtWheel)).mtimeMs).toEqual(stat.mtimeMs);
      await expect(pythonEval(run, path, `import pypi_sdist_only; print(pypi_sdist_only.BUILT_BY)`)).resolves.toEqual(`yarn-test-backend`);
    }));

    testIf(`venvLinker`, `it should install local workspaces as editable`, makeTemporaryMonorepoEnv({
      workspaces: [`app`, `lib`],
    }, {
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`lib`]: `workspace:^`}},
      [`lib`]: {name: `lib`, version: `1.0.0`, dependencies: {[`pypi-no-deps`]: `pypi:1.0.0`}},
    }, async ({path, run}) => {
      await setupVenvProject(path, {
        unstableIslands: {main: {workspaces: [`app`, `lib`], linker: `venv`}},
      });

      await xfs.mkdirpPromise(ppath.join(path, `lib/src/mylib` as PortablePath));
      await xfs.writeFilePromise(ppath.join(path, `lib/pyproject.toml` as PortablePath), `[project]\nname = "lib"\nversion = "1.0.0"\n\n[project.scripts]\nmylib-cli = "mylib:main"\n`);
      await xfs.writeFilePromise(ppath.join(path, `lib/src/mylib/__init__.py` as PortablePath), `import pypi_no_deps\nVALUE = "v1"\ndef main():\n    print("cli", VALUE)\n`);

      await run(`install`);

      await expect(pythonEval(run, path, `import mylib; print(mylib.VALUE)`)).resolves.toEqual(`v1`);

      // (different size, so the cached bytecode is invalidated even within the same second)
      await xfs.writeFilePromise(ppath.join(path, `lib/src/mylib/__init__.py` as PortablePath), `import pypi_no_deps\nVALUE = "v2"\n\ndef main():\n    print("cli", VALUE)\n`);
      await expect(pythonEval(run, path, `import mylib; print(mylib.VALUE)`)).resolves.toEqual(`v2`);

      const script = await exec.execFile(ppath.join(path, `app/.venv/bin/mylib-cli` as PortablePath), [], {cwd: path} as any);
      expect(script.stdout.trim()).toEqual(`cli v2`);
    }));
    testIf(`venvLinker`, `it should apply workspace resolutions as overrides in their island`, makeTemporaryMonorepoEnv({
      workspaces: [`app`],
    }, {
      [`app`]: {
        name: `app`,
        version: `1.0.0`,
        dependencies: {[`pypi-one-dep`]: `pypi:1.0.0`},
        resolutions: {[`pypi-no-deps`]: `pypi:==1.0.0`},
      },
    }, async ({path, run}) => {
      await setupVenvProject(path);
      await run(`install`);

      await expect(pythonEval(run, path, `import pypi_no_deps; print(pypi_no_deps.VALUE)`)).resolves.toEqual(`1.0.0`);
    }));

    testIf(`venvLinker`, `it should apply pypiConstraints without adding dependencies`, makeTemporaryMonorepoEnv({
      workspaces: [`app`],
    }, {
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-one-dep`]: `pypi:1.0.0`}},
    }, async ({path, run}) => {
      await setupVenvProject(path, {
        unstableIslands: {main: {workspaces: [`app`], linker: `venv`, pypiConstraints: [`pypi-no-deps<1.1`, `pypi-entry-points>=1`]}},
      });

      await run(`install`);

      await expect(pythonEval(run, path, `import importlib.util, pypi_no_deps; print(pypi_no_deps.VALUE, importlib.util.find_spec("pypi_entry_points") is None)`)).resolves.toEqual(`1.0.0 True`);
    }));
    testIf(`venvLinker`, `it should reuse locked islands without querying the index`, makeTemporaryMonorepoEnv({
      workspaces: [`app`],
    }, {
      [`app`]: {name: `app`, version: `1.0.0`, dependencies: {[`pypi-one-dep`]: `pypi:1.0.0`}},
    }, async ({path, run}) => {
      const registryUrl = await setupVenvProject(path);
      await run(`install`);

      await xfs.removePromise(ppath.join(path, `app/.venv` as PortablePath));

      // The index is unreachable; the install must rely on the lockfile,
      // the cache, and the persisted metadata only
      await yarn.writeConfiguration(path, {
        ...(await yarn.readConfiguration(path)),
        pypiRegistryServer: `${registryUrl}/simple/`,
        enableNetwork: false,
      });

      await run(`install`);
      await expect(pythonEval(run, path, `import pypi_no_deps; print(pypi_no_deps.VALUE)`)).resolves.toEqual(`1.1.0`);
    }));
    test(`it should keep islands correct when they resolve a package's dependencies differently`, makeTemporaryMonorepoEnv({
      workspaces: [`a`, `b`],
    }, {
      [`a`]: {name: `a`, version: `1.0.0`, dependencies: {[`pypi-python-dep`]: `pypi:1.0.0`}},
      [`b`]: {name: `b`, version: `1.0.0`, dependencies: {[`pypi-python-dep`]: `pypi:1.0.0`}},
    }, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();

      // pypi-python-dep only depends on pypi-no-deps on Python 3.13+, so the
      // two islands get different dependencies for the same locator
      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `${registryUrl}/simple/`,
        unstableIslands: {
          a: {workspaces: [`a`], linker: `venv`, pythonVersion: `3.12`},
          b: {workspaces: [`b`], linker: `venv`, pythonVersion: `3.13`},
        },
      });
      await yarn.setWorkspaceEcosystem(path, [`a`, `b`], `pypi`);

      await run(`install`, `--mode=update-lockfile`);

      // Each island stores the dependencies its packages have in it, so
      // both can be rebuilt from the lockfile
      const lockfileContent = await xfs.readFilePromise(ppath.join(path, `yarn.lock`), `utf8`);
      const lockfile = JSON.parse(lockfileContent);

      const islandHas = (lock: any, island: string, ident: string) => JSON.stringify(lock.islands[island]).includes(`"${ident}@`);
      expect(islandHas(lockfile, `b`, `pypi-no-deps`)).toEqual(true);
      expect(islandHas(lockfile, `a`, `pypi-no-deps`)).toEqual(false);

      expect(Object.keys(lockfile.__islandHashes ?? {})).toHaveLength(2);

      // Reinstalling reuses them as they are, without the index
      await yarn.writeConfiguration(path, {
        ...(await yarn.readConfiguration(path)),
        enableNetwork: false,
      });

      await run(`install`, `--mode=update-lockfile`);
      await expect(xfs.readFilePromise(ppath.join(path, `yarn.lock`), `utf8`)).resolves.toEqual(lockfileContent);
    }));

    test(`it should resolve platform wheels per island Python version`, makeTemporaryMonorepoEnv({
      workspaces: [`a`, `b`],
    }, {
      [`a`]: {name: `a`, version: `1.0.0`, dependencies: {[`pypi-platform-specific`]: `pypi:1.0.0`}},
      [`b`]: {name: `b`, version: `1.0.0`, dependencies: {[`pypi-platform-specific`]: `pypi:1.0.0`}},
    }, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();

      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `${registryUrl}/simple/`,
        supportedArchitectures: [{os: [`darwin`], cpu: [`arm64`]}, {os: [`linux`], cpu: [`x64`], libc: [`glibc`]}],
        unstableIslands: {
          a: {workspaces: [`a`], linker: `venv`, pythonVersion: `3.12`},
          b: {workspaces: [`b`], linker: `venv`, pythonVersion: `3.13`},
        },
      });
      await yarn.setWorkspaceEcosystem(path, [`a`, `b`], `pypi`);

      await run(`install`, `--mode=update-lockfile`);

      const lockfile = await xfs.readFilePromise(ppath.join(path, `yarn.lock`), `utf8`);
      expect(lockfile).toContain(`cp312-cp312-macosx_11_0_arm64`);
      expect(lockfile).toContain(`cp313-cp313-macosx_11_0_arm64`);
      expect(lockfile).toContain(`cp312-cp312-manylinux_2_17_x86_64`);
      expect(lockfile).toContain(`cp313-cp313-manylinux_2_17_x86_64`);

      // The locked islands are reused as-is
      await run(`install`, `--mode=update-lockfile`);
      expect(await xfs.readFilePromise(ppath.join(path, `yarn.lock`), `utf8`)).toEqual(lockfile);
    }));

    test(`it should keep the platform wheels of an island apart from those of the rest of the project`, makeTemporaryMonorepoEnv({
      workspaces: [`b`],
      dependencies: {[`pypi-platform-specific`]: `pypi:1.0.0`},
    }, {
      [`b`]: {name: `b`, version: `1.0.0`, dependencies: {[`pypi-platform-specific`]: `pypi:1.0.0`}},
    }, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();

      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `${registryUrl}/simple/`,
        supportedArchitectures: [{os: [`darwin`], cpu: [`arm64`]}, {os: [`linux`], cpu: [`x64`], libc: [`glibc`]}],
        unstableIslands: {
          b: {workspaces: [`b`], linker: `venv`, pythonVersion: `3.13`},
        },
      });
      await yarn.setWorkspaceEcosystem(path, [`b`], `pypi`);

      // The root workspace isn't part of the island, and resolves the same
      // release for another Python version
      const env = {YARN_PYTHON_VERSION: `3.12`};

      await run(`install`, `--mode=update-lockfile`, {env});

      const lockfileContent = await xfs.readFilePromise(ppath.join(path, `yarn.lock`), `utf8`);
      const lockfile = JSON.parse(lockfileContent);

      const getVariants = (section: any) => section[`pypi-platform-specific@pypi:1.0.0`].resolution.variants;

      expect(getVariants(lockfile.entries)).toEqual([
        `pypi-platform-specific@pypi:==1.0.0#platform=darwin-arm64-cp312`,
        `pypi-platform-specific@pypi:==1.0.0#platform=linux-x64-glibc-cp312`,
      ]);

      expect(getVariants(lockfile.islands.b)).toEqual([
        `pypi-platform-specific@pypi:==1.0.0#platform=darwin-arm64-cp313`,
        `pypi-platform-specific@pypi:==1.0.0#platform=linux-x64-glibc-cp313`,
      ]);

      // Both are rebuilt from the lockfile, without the index
      await yarn.writeConfiguration(path, {
        ...(await yarn.readConfiguration(path)),
        enableNetwork: false,
      });

      await run(`install`, `--mode=update-lockfile`, {env});
      await expect(xfs.readFilePromise(ppath.join(path, `yarn.lock`), `utf8`)).resolves.toEqual(lockfileContent);
    }));

    describe(`Ranges without a protocol`, () => {
      const lockfileOf = async (path: PortablePath) => JSON.parse(await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`));
      const manifestOf = async (path: PortablePath, workspace = `app`) => xfs.readJsonPromise(ppath.join(path, workspace as PortablePath, Filename.manifest));

      const inApp = (path: PortablePath) => ({cwd: ppath.join(path, `app` as PortablePath)});
      const UPDATE = `--mode=update-lockfile`;

      const expectReusedLockfile = async (path: PortablePath, run: any) => {
        const lockfile = await lockfileOf(path);

        await run(`install`, UPDATE, {env: {YARN_ENABLE_NETWORK: `false`}});
        await expect(lockfileOf(path)).resolves.toEqual(lockfile);
      };

      const makeAppEnv = (app: Record<string, any>, cb: Parameters<typeof makeTemporaryMonorepoEnv>[2]) => makeTemporaryMonorepoEnv({
        workspaces: [`app`, `web`],
      }, {
        [`app`]: {name: `app`, version: `1.0.0`, ...app},
        [`web`]: {name: `web`, version: `1.0.0`, dependencies: {[`no-deps`]: `^1.0.0`}},
      }, cb);

      test(`it should follow the ecosystem of the workspace`, makeAppEnv({
        dependencies: {[`pypi-no-deps`]: `>=1.0.0,<1.1`},
        devDependencies: {[`pypi-one-dep`]: `*`},
      }, async ({path, run}) => {
        await setupVenvProject(path);
        await run(`install`, UPDATE);

        const lockfile = await lockfileOf(path);

        const islandKeys = Object.keys(lockfile.islands.main).flatMap(key => key.split(`, `));
        expect(islandKeys).toContain(`pypi-no-deps@pypi:>=1.0.0`);
        expect(islandKeys).toContain(`<1.1`);
        expect(islandKeys).toContain(`pypi-one-dep@pypi:*`);

        expect(Object.keys(lockfile.entries)).toContain(`no-deps@npm:^1.0.0`);

        await expectReusedLockfile(path, run);
      }));

      testIf(`venvLinker`, `it should install them`, makeAppEnv({
        dependencies: {[`pypi-no-deps`]: `==1.0.0`},
      }, async ({path, run}) => {
        await setupVenvProject(path);
        await run(`install`);

        await expect(pythonEval(run, path, `import pypi_no_deps; print(pypi_no_deps.VALUE)`)).resolves.toEqual(`1.0.0`);
      }));

      test(`it should keep the packages of npm those of npm`, makeAppEnv({
        dependencies: {[`one-fixed-dep`]: `npm:1.0.0`},
      }, async ({path, run}) => {
        await setupVenvProject(path);
        await run(`install`, UPDATE);

        // The package is in a Python environment, but what it depends on
        // is for its own registry to tell
        const lockfile = await lockfileOf(path);
        expect(Object.keys(lockfile.islands.main).some(key => key.includes(`no-deps@npm:1.0.0`))).toEqual(true);
      }));

      test(`it should apply to the catalogs and the overrides according to who uses them`, makeAppEnv({
        dependencies: {[`pypi-one-dep`]: `catalog:`},
        resolutions: {[`pypi-no-deps`]: `1.0.0`},
      }, async ({path, run}) => {
        await setupVenvProject(path, {catalog: {[`pypi-one-dep`]: `==1.0.0`}});
        await run(`install`, UPDATE);

        const islandKeys = Object.keys((await lockfileOf(path)).islands.main).flatMap(key => key.split(`, `));
        expect(islandKeys).toContain(`pypi-one-dep@pypi:==1.0.0`);
        expect(islandKeys).toContain(`pypi-no-deps@pypi:1.0.0`);

        await expectReusedLockfile(path, run);
      }));

      test(`it should explain why a range isn't one`, makeAppEnv({
        dependencies: {[`pypi-no-deps`]: `^1.0.0`},
      }, async ({path, run}) => {
        await setupVenvProject(path);

        await expect(run(`install`, UPDATE)).rejects.toMatchObject({
          stdout: expect.stringContaining(`isn't a range of the PyPI packages`),
        });
      }));

      test(`it should only report the workspaces that changed`, makeAppEnv({
        dependencies: {[`pypi-no-deps`]: `>=1.0.0`},
      }, async ({path, run}) => {
        await setupVenvProject(path);
        await run(`install`, UPDATE);

        await xfs.writeFilePromise(ppath.join(path, `.gitignore` as PortablePath), `.yarn\n.pnp.*\n`);
        await exec.execGitInit({cwd: path});
        await exec.execFile(`git`, [`add`, `.`], {cwd: path});
        await exec.execFile(`git`, [`commit`, `-m`, `First commit`], {cwd: path});

        await xfs.writeJsonPromise(ppath.join(path, `web/package.json` as PortablePath), {name: `web`, version: `1.0.0`});
        await run(`install`, UPDATE);

        const {stdout} = await run(`debug`, `print-changed-workspaces`, `--since`, `HEAD`);
        expect(stdout.trim().split(`\n`)).toEqual([`web`]);
      }));

      describe(`yarn add`, () => {
        test(`it should look for the packages on PyPI`, makeAppEnv({}, async ({path, run}) => {
          await setupVenvProject(path);
          await run(`add`, `Pypi_No_Deps`, `pypi-one-dep@>=1`, UPDATE, inApp(path));

          await expect(manifestOf(path)).resolves.toMatchObject({
            dependencies: {[`pypi-no-deps`]: `pypi:>=1.1.0`, [`pypi-one-dep`]: `pypi:>=1`},
          });
        }));

        test(`it should write the way the dependency was declared`, makeAppEnv({
          dependencies: {[`pypi-no-deps`]: `>=1.0.0`},
        }, async ({path, run}) => {
          await setupVenvProject(path);
          await run(`add`, `-E`, `pypi-no-deps`, UPDATE, inApp(path));

          await expect(manifestOf(path)).resolves.toMatchObject({dependencies: {[`pypi-no-deps`]: `==1.1.0`}});
        }));

        test(`it should keep the protocol of the npm packages`, makeAppEnv({}, async ({path, run}) => {
          await setupVenvProject(path);
          await run(`add`, `no-deps@npm:^1.0.0`, UPDATE, inApp(path));

          await expect(manifestOf(path)).resolves.toMatchObject({dependencies: {[`no-deps`]: `npm:^1.0.0`}});
        }));
      });

      describe(`yarn up`, () => {
        for (const [declared, args, expected] of [
          [`pypi:>=1.0.0`, [], `pypi:>=1.1.0`],
          [`pypi:==1.0.0`, [], `pypi:>=1.1.0`],
          [`pypi:>=1.0.0`, [`-E`], `pypi:==1.1.0`],
          [`pypi:>=1.0.0`, [`-T`], `pypi:~=1.1.0`],
          [`pypi:latest`, [], `pypi:>=1.1.0`],
          [`>=1.0.0`, [], `>=1.1.0`],
          [`==1.0.0`, [`-T`], `~=1.1.0`],
        ] as Array<[string, Array<string>, string]>) {
          test(`it should upgrade ${declared} to ${expected} (${args.join(` `) || `by default`})`, makeAppEnv({
            dependencies: {[`pypi-no-deps`]: declared},
          }, async ({path, run}) => {
            await setupVenvProject(path);
            await run(`install`, UPDATE);
            await run(`up`, ...args, `pypi-no-deps`, UPDATE, inApp(path));

            await expect(manifestOf(path)).resolves.toMatchObject({dependencies: {[`pypi-no-deps`]: expected}});

            const islandKeys = Object.keys((await lockfileOf(path)).islands.main).flatMap(key => key.split(`, `));
            expect(islandKeys).toContain(`pypi-no-deps@pypi:${expected.replace(/^pypi:/, ``)}`);
          }));
        }

        test(`it should accept the ranges of Python`, makeAppEnv({
          dependencies: {[`pypi-no-deps`]: `pypi:==1.1.0`},
        }, async ({path, run}) => {
          await setupVenvProject(path);
          await run(`up`, `pypi-no-deps@~=1.0.0`, UPDATE, inApp(path));

          await expect(manifestOf(path)).resolves.toMatchObject({dependencies: {[`pypi-no-deps`]: `pypi:~=1.0.0`}});

          await expect(run(`up`, `pypi-no-deps@^1.0.0`, UPDATE, inApp(path))).rejects.toMatchObject({
            stdout: expect.stringContaining(`isn't a range of the PyPI packages`),
          });
        }));

        test(`it should keep the aliases, the extras, and the markers`, makeAppEnv({
          dependencies: {
            [`renamed`]: `pypi:pypi-no-deps@==1.0.0`,
            [`pypi-extra-provider`]: `pypi:*#extras=feature`,
          },
        }, async ({path, run}) => {
          await setupVenvProject(path);
          await run(`up`, `*`, UPDATE, inApp(path));

          await expect(manifestOf(path)).resolves.toMatchObject({
            dependencies: {
              [`renamed`]: `pypi:pypi-no-deps@>=1.1.0`,
              [`pypi-extra-provider`]: `pypi:>=1.0.0#extras=feature`,
            },
          });
        }));

        test(`it should keep the npm packages of the Python workspaces on npm`, makeAppEnv({
          dependencies: {[`no-deps`]: `npm:^1.0.0`},
        }, async ({path, run}) => {
          await setupVenvProject(path);
          await run(`up`, `no-deps`, UPDATE, inApp(path));

          await expect(manifestOf(path)).resolves.toMatchObject({dependencies: {[`no-deps`]: `npm:^2.0.0`}});

          await run(`up`, `no-deps@^1.0.0`, UPDATE, inApp(path));

          await expect(manifestOf(path)).resolves.toMatchObject({dependencies: {[`no-deps`]: `npm:^1.0.0`}});
        }));

        test(`it should upgrade the entries of the catalogs according to who uses them`, makeAppEnv({
          dependencies: {[`pypi-no-deps`]: `catalog:`},
        }, async ({path, run}) => {
          await setupVenvProject(path, {catalog: {[`pypi-no-deps`]: `>=1.0.0`}});
          await run(`up`, `--catalog`, `pypi-no-deps`, UPDATE, inApp(path));

          await expect(yarn.readConfiguration(path)).resolves.toMatchObject({catalog: {[`pypi-no-deps`]: `>=1.1.0`}});
        }));

        test(`it should only go to the versions that the island can use`, makeTemporaryMonorepoEnv({
          workspaces: [`a`, `b`],
        }, {
          [`a`]: {name: `a`, version: `1.0.0`, dependencies: {[`pypi-no-deps`]: `pypi:*`}},
          [`b`]: {name: `b`, version: `1.0.0`, dependencies: {[`pypi-no-deps`]: `pypi:*`}},
        }, async ({path, run}) => {
          await setupVenvProject(path, {
            unstableIslands: {
              a: {workspaces: [`a`], linker: `venv`, pypiConstraints: [`pypi-no-deps<1.1`]},
              b: {workspaces: [`b`], linker: `venv`},
            },
          });

          await run(`up`, `-e`, `py`, `pypi-no-deps`, UPDATE);

          await expect(manifestOf(path, `a`)).resolves.toMatchObject({dependencies: {[`pypi-no-deps`]: `pypi:>=1.0.0`}});
          await expect(manifestOf(path, `b`)).resolves.toMatchObject({dependencies: {[`pypi-no-deps`]: `pypi:>=1.1.0`}});
        }));
      });

      testIf(`venvLinker`, `it should apply the commands to one ecosystem at a time`, makeAppEnv({
        dependencies: {[`pypi-no-deps`]: `>=1.0.0`},
      }, async ({path, run}) => {
        await setupVenvProject(path);
        await run(`install`, UPDATE);

        const list = async (...args: Array<any>) => (await run(`workspaces`, `list`, `--json`, ...args)).stdout.trim().split(`\n`).map((line: string) => JSON.parse(line).location);

        await expect(list()).resolves.toEqual([`.`, `web`]);
        await expect(list(inApp(path))).resolves.toEqual([`app`]);
        await expect(list(`-e`, `py`)).resolves.toEqual([`app`]);
        await expect(list(`-e`, `py`, `-e`, `js`)).resolves.toEqual([`.`, `app`, `web`]);

        await expect(run(`workspaces`, `foreach`, `-A`, `-e`, `py`, `exec`, `pwd`)).resolves.toMatchObject({
          stdout: expect.stringMatching(/^[^\n]*\/app\n/),
        });

        await expect(run(`up`, `pypi-no-deps`, UPDATE)).rejects.toMatchObject({
          stdout: expect.stringContaining(`use the -e,--ecosystem option`),
        });

        await expect(run(`up`, `-e`, `js`, `pypi-no-deps`, UPDATE)).rejects.toMatchObject({
          stdout: expect.stringContaining(`use the -e,--ecosystem option`),
        });

        // What doesn't match anything is reported first
        await expect(run(`up`, `pypi-no-deps`, `no-such-package`, UPDATE)).rejects.toMatchObject({
          stdout: expect.stringMatching(/no-such-package[^\n]*doesn't match any dependency/),
        });

        await expect(run(`workspaces`, `list`, `-e`, `rust`)).rejects.toThrow(/Invalid ecosystem \(rust\); expected one of js, py, rs/);

        await run(`up`, `-e`, `py`, `pypi-no-deps`, UPDATE);

        await expect(manifestOf(path)).resolves.toMatchObject({dependencies: {[`pypi-no-deps`]: `>=1.1.0`}});
      }));
    });
  });
});
