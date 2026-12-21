import {Filename, PortablePath, npath, ppath, xfs} from '@yarnpkg/fslib';
import {yarn}                                      from 'pkg-tests-core';

const WORKSPACES: Record<string, Record<string, string>> = {
  [`ws-a`]: {[`no-deps`]: `1.0.0`},
  [`ws-b`]: {[`no-deps`]: `2.0.0`},
  [`ws-c`]: {[`one-fixed-dep`]: `1.0.0`},
  [`ws-d`]: {[`one-range-dep`]: `1.0.0`},
  [`ws-e`]: {[`no-deps-bins`]: `1.0.0`},
  [`ws-f`]: {[`one-fixed-dep`]: `2.0.0`},
};

async function setupMonorepo(path: PortablePath, configuration: Record<string, any>) {
  await yarn.writeConfiguration(path, configuration);

  await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
    name: `root`,
    private: true,
    workspaces: [`packages/*`],
  });

  for (const [name, dependencies] of Object.entries(WORKSPACES)) {
    const workspacePath = ppath.join(path, `packages/${name}` as PortablePath);

    await xfs.mkdirpPromise(workspacePath);
    await xfs.writeJsonPromise(ppath.join(workspacePath, Filename.manifest), {
      name,
      dependencies,
      scripts: {
        // Prints when the project was last installed, then calls Yarn
        // again, which checks that the project is installed
        build: `node -e "console.log(require('fs').statSync('../../.yarn/ignore/install').mtimeMs)" && yarn node -e "require('${Object.keys(dependencies)[0]}')"`,
      },
    });
  }
}

const CONFIGURATIONS: Array<[string, Record<string, any>]> = [
  [`pnp`, {nodeLinker: `pnp`}],
  [`node-modules`, {nodeLinker: `node-modules`}],
  [`node-modules (focused)`, {nodeLinker: `node-modules`, lazyInstallMode: `focused`}],
];

describe(`Features`, () => {
  describe(`Concurrent installs`, () => {
    for (const [label, configuration] of CONFIGURATIONS) {
      test(
        `it should let concurrent commands install the project once (${label})`,
        makeTemporaryEnv({}, async ({path, run}) => {
          await setupMonorepo(path, configuration);

          // None of them finds the project installed; they mustn't all
          // install it at the same time
          await Promise.all(Object.entries(WORKSPACES).map(([name, dependencies]) => {
            return run(`node`, `-e`, `require('${Object.keys(dependencies)[0]}')`, {
              cwd: ppath.join(path, `packages/${name}` as PortablePath),
            });
          }));

          // And they must leave it in a state that doesn't need another one
          const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
          const stateBefore = await xfs.statPromise(installStatePath);

          await Promise.all(Object.keys(WORKSPACES).map(name => {
            return run(`run`, `build`, {
              cwd: ppath.join(path, `packages/${name}` as PortablePath),
            });
          }));

          const stateAfter = await xfs.statPromise(installStatePath);
          expect(stateAfter.mtimeMs).toEqual(stateBefore.mtimeMs);
        }),
      );
    }

    test(
      `it should let an explicit install run concurrently with lazy installs`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepo(path, {nodeLinker: `node-modules`});

        await Promise.all([
          run(`install`),
          ...Object.entries(WORKSPACES).map(([name, dependencies]) => {
            return run(`node`, `-e`, `require('${Object.keys(dependencies)[0]}')`, {
              cwd: ppath.join(path, `packages/${name}` as PortablePath),
            });
          }),
        ]);
      }),
    );

    test(
      `it shouldn't deadlock when a build script calls Yarn on a part of the project that isn't installed yet`,
      makeTemporaryEnv({}, async ({path, run}) => {
        await setupMonorepo(path, {nodeLinker: `node-modules`, lazyInstallMode: `focused`});

        // The install of ws-a builds this package while it holds the install
        // lock; its build calls Yarn on ws-b, which then needs to be installed
        const wsBPath = npath.fromPortablePath(ppath.join(path, `packages/ws-b` as PortablePath));

        await xfs.mkdirpPromise(ppath.join(path, `packages/ws-a/pkg` as PortablePath));
        await xfs.writeJsonPromise(ppath.join(path, `packages/ws-a/pkg/package.json` as PortablePath), {
          name: `pkg`,
          scripts: {
            postinstall: `cd ${JSON.stringify(wsBPath)} && yarn node -e "require('no-deps'); require('fs').writeFileSync('postinstall-ok', '')"`,
          },
        });

        const manifestPath = ppath.join(path, `packages/ws-a/package.json` as PortablePath);
        const manifest = await xfs.readJsonPromise(manifestPath);
        manifest.dependencies.pkg = `file:./pkg`;
        await xfs.writeJsonPromise(manifestPath, manifest);

        await run(`workspaces`, `focus`, `ws-a`, {
          cwd: ppath.join(path, `packages/ws-a` as PortablePath),
        });

        await expect(xfs.existsPromise(ppath.join(path, `packages/ws-b/postinstall-ok` as PortablePath))).resolves.toEqual(true);
      }),
    );

    test(
      `it should install the workspaces of all the tasks before running them in parallel (focused)`,
      makeTemporaryEnv({}, async ({path, run, runSwitch}) => {
        await setupMonorepo(path, {nodeLinker: `node-modules`, lazyInstallMode: `focused`});

        await xfs.writeFilePromise(ppath.join(path, `taskfile` as PortablePath), [
          `@defaultTask`,
          `build: *:build`,
          ``,
        ].join(`\n`));

        // Only install one of the workspaces; the tasks of the others would
        // each extend the install if the runner didn't install them first
        await run(`workspaces`, `focus`, `ws-a`, {
          cwd: ppath.join(path, `packages/ws-a` as PortablePath),
        });

        const installStatePath = ppath.join(path, `.yarn/ignore/install` as PortablePath);
        const stateBefore = await xfs.statPromise(installStatePath);

        // (from a workspace, since the root one depends on all the others)
        const {stdout} = await runSwitch(`tasks`, `run`, `--standalone`, `-A`, `build`, {
          cwd: ppath.join(path, `packages/ws-a` as PortablePath),
        });

        const stateAfter = await xfs.statPromise(installStatePath);
        expect(stateAfter.mtimeMs).not.toEqual(stateBefore.mtimeMs);

        // Every task found the project as the runner left it, and none of
        // them had to install it again
        // (lines look like `[ws-a:build]: <mtime>`, possibly colored)
        const installTimes = stdout.trim().split(`\n`)
          // eslint-disable-next-line no-control-regex
          .map(line => line.replace(/\u001b\[[0-9;]*m/g, ``).replace(/^\[[^\]]*\]: /, ``));
        expect(installTimes).toHaveLength(Object.keys(WORKSPACES).length);
        expect(new Set(installTimes)).toEqual(new Set([`${stateAfter.mtimeMs}`]));
      }),
    );
  });
});
