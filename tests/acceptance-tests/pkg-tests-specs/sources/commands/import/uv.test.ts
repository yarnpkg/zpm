import {PortablePath, ppath, xfs} from '@yarnpkg/fslib';
import {tests, yarn}              from 'pkg-tests-core';

const {testIf} = tests;

async function writeProject(path: PortablePath, folder: string, pyproject: string, extra: Record<string, string> = {}) {
  const dir = ppath.join(path, folder as PortablePath);
  await xfs.mkdirpPromise(dir);
  await xfs.writeFilePromise(ppath.join(dir, `pyproject.toml` as PortablePath), pyproject);

  for (const [name, content] of Object.entries(extra)) {
    await xfs.mkdirpPromise(ppath.dirname(ppath.join(dir, name as PortablePath)));
    await xfs.writeFilePromise(ppath.join(dir, name as PortablePath), content);
  }
}

describe(`Commands`, () => {
  describe(`import uv`, () => {
    testIf(`venvLinker`, `it should install the project's own extras with --all-extras, at the versions uv locked`, makeTemporaryEnv({
      name: `root`,
      private: true,
    }, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();

      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `${registryUrl}/simple/`,
      });

      // uv locked pypi-no-deps 1.0.0, although 1.1.0 is available; it's only
      // reached through an extra of the project
      await writeProject(path, `app`, [
        `[project]`,
        `name = "app"`,
        `dependencies = ["pypi-entry-points"]`,
        ``,
        `[project.optional-dependencies]`,
        `feature = ["pypi-no-deps"]`,
      ].join(`\n`), {
        [`uv.lock`]: `version = 1\n\n[[package]]\nname = "pypi-no-deps"\nversion = "1.0.0"\nsource = { registry = "x" }\n`,
      });

      // A first import and install without the extras writes a lockfile...
      await run(`import`, `uv`, `app`);
      await run(`install`);

      // ...then the extras are requested: importing again brings the
      // versions of the packages the lockfile doesn't know yet
      await xfs.removePromise(ppath.join(path, `app/package.json` as PortablePath));
      await run(`import`, `uv`, `app`, `--all-extras`);

      const app = await xfs.readJsonPromise(ppath.join(path, `app/package.json` as PortablePath));
      expect(app.devDependencies).toHaveProperty([`pypi-no-deps`]);

      // The installs only read our lockfile
      await xfs.removePromise(ppath.join(path, `app/uv.lock` as PortablePath));
      await run(`install`);

      const {stdout} = await run(`python`, `-c`, `import pypi_no_deps; print(pypi_no_deps.VALUE)`, {cwd: ppath.join(path, `app` as PortablePath)});
      expect(stdout.trim()).toEqual(`1.0.0`);
    }));

    test(`it should give uv workspace members the sources of their workspace root`, makeTemporaryEnv({
      name: `root`,
      private: true,
    }, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();

      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `${registryUrl}/simple/`,
      });

      // Like crucible: the root maps a package to a local path; the member
      // only lists the requirement
      await writeProject(path, `suite`, [
        `[project]`,
        `name = "suite"`,
        ``,
        `[tool.uv.workspace]`,
        `members = ["apps/*"]`,
        ``,
        `[tool.uv.sources]`,
        `shared-lib = { path = "../libs/shared", editable = true }`,
      ].join(`\n`));

      await writeProject(path, `suite/apps/worker`, [
        `[project]`,
        `name = "worker"`,
        `dependencies = ["shared-lib"]`,
      ].join(`\n`));

      await writeProject(path, `libs/shared`, [
        `[project]`,
        `name = "shared-lib"`,
      ].join(`\n`));

      await run(`import`, `uv`, `suite`, `--recursive`);

      const worker = await xfs.readJsonPromise(ppath.join(path, `suite/apps/worker/package.json` as PortablePath));
      expect(worker.dependencies).toMatchObject({[`shared-lib`]: `workspace:^`});
    }));

    testIf(`venvLinker`, `it should import uv projects and their local dependencies`, makeTemporaryEnv({
      name: `root`,
      private: true,
    }, async ({path, run}) => {
      const registryUrl = await tests.startPackageServer();

      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `${registryUrl}/simple/`,
      });

      await writeProject(path, `services/app`, [
        `[project]`,
        `name = "App_Service"`,
        `requires-python = ">=3.10"`,
        `dependencies = ["pypi-one-dep>=1.0", "shared-lib", "pypi-marker-deps; sys_platform == 'win32'"]`,
        ``,
        `[dependency-groups]`,
        `dev = ["pypi-entry-points", "app-service[extra]"]`,
        `docs = ["pypi-yanked"]`,
        ``,
        `[project.optional-dependencies]`,
        `extra = ["pypi-age-gated"]`,
        ``,
        `[tool.uv]`,
        `override-dependencies = ["pypi-no-deps==1.0.0"]`,
        `constraint-dependencies = ["pypi-conflict-a<2"]`,
        ``,
        `[tool.uv.sources]`,
        `shared-lib = { path = "../../libs/shared", editable = true }`,
      ].join(`\n`), {
        [`uv.lock`]: `version = 1\n\n[[package]]\nname = "pypi-no-deps"\nversion = "1.0.0"\nsource = { registry = "x" }\n`,
      });

      await writeProject(path, `libs/shared`, [
        `[project]`,
        `name = "shared-lib"`,
        `dependencies = ["pypi-no-deps"]`,
      ].join(`\n`), {
        [`shared_lib/__init__.py`]: `VALUE = "shared"\n`,
      });

      await run(`import`, `uv`, `services/app`, `--recursive`);

      const app = await xfs.readJsonPromise(ppath.join(path, `services/app/package.json` as PortablePath));
      expect(app).toEqual({
        name: `app-service`,
        private: true,
        ecosystem: `pypi`,
        dependencies: {
          [`pypi-one-dep`]: `pypi:>=1.0`,
          [`shared-lib`]: `workspace:^`,
          [`pypi-marker-deps`]: `pypi:*#marker=sys_platform%20%3D%3D%20%27win32%27`,
        },
        devDependencies: {
          [`pypi-entry-points`]: `pypi:*`,
          [`pypi-age-gated`]: `pypi:*`,
        },
        resolutions: {
          [`pypi-no-deps`]: `pypi:==1.0.0`,
        },
      });

      const root = await xfs.readJsonPromise(ppath.join(path, `package.json` as PortablePath));
      expect(root.workspaces.sort()).toEqual([`libs/shared`, `services/app`]);

      const config = await yarn.readConfiguration(path);
      expect(config.unstableIslands[`app-service`]).toMatchObject({
        workspaces: [`app-service`],
        linker: `venv`,
        pypiConstraints: [`pypi-conflict-a<2`],
      });

      expect(config.unstableIslands[`app-service`]).not.toHaveProperty(`pypiSeedLockfile`);

      // The import brings the versions uv locked to our lockfile
      const lockfile = await xfs.readFilePromise(ppath.join(path, `yarn.lock` as PortablePath), `utf8`);
      expect(lockfile).toContain(`pypi-no-deps@pypi:1.0.0`);

      // requires-python >=3.10 allows 3.12, the preferred version
      if (config.unstableIslands[`app-service`].pythonVersion !== undefined)
        expect(config.unstableIslands[`app-service`].pythonVersion).toEqual(`3.12`);

      // The test environment provides another local Python version
      delete config.unstableIslands[`app-service`].pythonVersion;
      await yarn.writeConfiguration(path, config);

      await run(`install`);

      const {stdout} = await run(`python`, `-c`, `import shared_lib, pypi_no_deps, pypi_entry_points; print(shared_lib.VALUE, pypi_no_deps.VALUE)`, {cwd: ppath.join(path, `services/app` as PortablePath)});
      expect(stdout.trim()).toEqual(`shared 1.0.0`);
    }));

    test(`it should translate exclude-newer durations to pypiMinimalAgeGate`, makeTemporaryEnv({
      name: `root`,
      private: true,
    }, async ({path, run}) => {
      await writeProject(path, `app`, `[project]\nname = "app"\n\n[tool.uv]\nexclude-newer = "1 week"\n`);

      await run(`import`, `uv`, `app`);

      const config = await yarn.readConfiguration(path);
      expect(config.pypiMinimalAgeGate).toEqual(`7d`);
    }));

    test(`it should translate ISO 8601 exclude-newer durations`, makeTemporaryEnv({
      name: `root`,
      private: true,
    }, async ({path, run}) => {
      await writeProject(path, `app`, `[project]\nname = "app"\n\n[tool.uv]\nexclude-newer = "PT36H"\n`);

      await run(`import`, `uv`, `app`);

      const config = await yarn.readConfiguration(path);
      expect(config.pypiMinimalAgeGate).toEqual(`36h`);
    }));

    test(`it should warn about absolute exclude-newer dates`, makeTemporaryEnv({
      name: `root`,
      private: true,
    }, async ({path, run}) => {
      await writeProject(path, `app`, `[project]\nname = "app"\n\n[tool.uv]\nexclude-newer = "2024-03-25T00:00:00Z"\n`);

      const {stdout} = await run(`import`, `uv`, `app`);
      expect(stdout).toContain(`exclude-newer = "2024-03-25T00:00:00Z" is an absolute date`);

      const config = await yarn.readConfiguration(path);
      expect(config.pypiMinimalAgeGate).toBeUndefined();
    }));

    test(`it should use the default uv index as pypiRegistryServer`, makeTemporaryEnv({
      name: `root`,
      private: true,
    }, async ({path, run}) => {
      await writeProject(path, `app`, [
        `[project]`,
        `name = "app"`,
        ``,
        `[[tool.uv.index]]`,
        `name = "internal"`,
        `url = "https://pypi.example.com/internal/simple"`,
        `explicit = true`,
        ``,
        `[[tool.uv.index]]`,
        `name = "mirror"`,
        `url = "https://mirror.example.com/simple"`,
        `default = true`,
      ].join(`\n`));

      const {stdout} = await run(`import`, `uv`, `app`);
      expect(stdout).toContain(`default index set to https://mirror.example.com/simple`);

      const config = await yarn.readConfiguration(path);
      expect(config.pypiRegistryServer).toEqual(`https://mirror.example.com/simple`);
    }));

    test(`it should use the legacy index-url as pypiRegistryServer`, makeTemporaryEnv({
      name: `root`,
      private: true,
    }, async ({path, run}) => {
      await writeProject(path, `app`, `[project]\nname = "app"\n\n[tool.uv]\nindex-url = "https://mirror.example.com/simple/"\n`);

      await run(`import`, `uv`, `app`);

      const config = await yarn.readConfiguration(path);
      expect(config.pypiRegistryServer).toEqual(`https://mirror.example.com/simple/`);
    }));

    test(`it should keep the first value when the imported projects disagree on global settings`, makeTemporaryEnv({
      name: `root`,
      private: true,
    }, async ({path, run}) => {
      await writeProject(path, `a`, `[project]\nname = "a"\n\n[tool.uv]\nexclude-newer = "2 days"\n`);
      await writeProject(path, `b`, `[project]\nname = "b"\n\n[tool.uv]\nexclude-newer = "3 days"\n`);

      const {stdout} = await run(`import`, `uv`, `b`, `a`);
      expect(stdout).toContain(`b: pypiMinimalAgeGate would be 3d, but a sets it to 2d; keeping 2d`);

      const config = await yarn.readConfiguration(path);
      expect(config.pypiMinimalAgeGate).toEqual(`2d`);
    }));

    test(`it should refuse to override the global settings the project already sets`, makeTemporaryEnv({
      name: `root`,
      private: true,
    }, async ({path, run}) => {
      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `https://registry.example.com/simple/`,
      });

      await writeProject(path, `app`, `[project]\nname = "app"\n\n[tool.uv]\nindex-url = "https://mirror.example.com/simple/"\nexclude-newer = "2 days"\n`);

      await expect(run(`import`, `uv`, `app`)).rejects.toMatchObject({
        code: 1,
        stdout: expect.stringContaining(`.yarnrc.yml sets pypiRegistryServer to https://registry.example.com/simple/, but app would set it to https://mirror.example.com/simple/; remove the pypiRegistryServer line from .yarnrc.yml and run the import again`),
      });

      // Nothing got written
      const config = await yarn.readConfiguration(path);
      expect(config.pypiRegistryServer).toEqual(`https://registry.example.com/simple/`);
      expect(config.pypiMinimalAgeGate).toBeUndefined();
      expect(await xfs.existsPromise(ppath.join(path, `app/package.json` as PortablePath))).toEqual(false);
    }));

    test(`it should accept the global settings the project already sets to the same value`, makeTemporaryEnv({
      name: `root`,
      private: true,
    }, async ({path, run}) => {
      await yarn.writeConfiguration(path, {
        pypiRegistryServer: `https://mirror.example.com/simple/`,
      });

      await writeProject(path, `app`, `[project]\nname = "app"\n\n[tool.uv]\nindex-url = "https://mirror.example.com/simple/"\nexclude-newer = "2 days"\n`);

      await run(`import`, `uv`, `app`);

      const config = await yarn.readConfiguration(path);
      expect(config.pypiRegistryServer).toEqual(`https://mirror.example.com/simple/`);
      expect(config.pypiMinimalAgeGate).toEqual(`2d`);
    }));

    test(`it should support --dry-run`, makeTemporaryEnv({
      name: `root`,
      private: true,
    }, async ({path, run}) => {
      await writeProject(path, `app`, `[project]\nname = "app"\ndependencies = ["pypi-no-deps"]\n`);

      const {stdout} = await run(`import`, `uv`, `app`, `--dry-run`);
      expect(stdout).toContain(`"pypi-no-deps": "pypi:*"`);
      expect(await xfs.existsPromise(ppath.join(path, `app/package.json` as PortablePath))).toEqual(false);
    }));
  });
});
