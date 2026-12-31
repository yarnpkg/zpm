import {ppath, xfs, PortablePath} from '@yarnpkg/fslib';
import {yarn}                     from 'pkg-tests-core';

describe(`transparent workspace selection`, () => {
  test.each([`-A`, `-R`])(
    `builds a semver workspace dependency before its consumer with %s`,
    selection => makeTemporaryMonorepoEnv({
      name: `root`, private: true, workspaces: [`packages/*`],
    }, {
      [`packages/a-app`]: {name: `a-app`, version: `1.0.0`, dependencies: {[`z-lib`]: `^1.0.0`}, scripts: {build: `node build.js`}},
      [`packages/z-lib`]: {name: `z-lib`, version: `1.0.0`, main: `dist.js`, scripts: {build: `node build.js`}},
    }, async ({path, run}) => {
      await xfs.writeFilePromise(ppath.join(path, `packages/a-app/build.js` as PortablePath), `require('z-lib'); console.log('app built');`);
      await xfs.writeFilePromise(ppath.join(path, `packages/z-lib/build.js` as PortablePath), `require('fs').writeFileSync('dist.js', 'module.exports = 42'); console.log('lib built');`);
      await run(`install`);

      const args = selection === `-A` ? [`-A`] : [`-R`, `--from`, `a-app`];
      const {stdout} = await run(`workspaces`, `foreach`, ...args, `-t`, `run`, `build`);
      expect(stdout).toMatch(/lib built[\s\S]*app built/);
    })(),
  );

  test.each([
    [`a mismatched version`, `2.0.0`, true],
    [`transparent workspaces disabled`, `1.0.0`, false],
  ])(`does not follow %s`, (_label, version, transparent) => makeTemporaryMonorepoEnv({
    name: `root`, private: true, workspaces: [`packages/*`],
  }, {
    [`packages/a-app`]: {name: `a-app`, dependencies: {[`no-deps`]: `^1.0.0`}},
    [`packages/no-deps`]: {name: `no-deps`, version},
  }, async ({path, run}) => {
    if (!transparent)
      await xfs.writeFilePromise(ppath.join(path, `.yarnrc.yml` as PortablePath), `enableTransparentWorkspaces: false\n`);
    await run(`install`);

    const {stdout} = await run(`workspaces`, `foreach`, `-R`, `--from`, `a-app`, `exec`, `node`, `-p`, `require('./package.json').name`);
    expect(stdout.trim()).toBe(`a-app`);
  })());

  test.each([
    [`2.0.0`, `1.0.0`, [`a-app`]],
    [`1.0.0`, `2.0.0`, [`a-app`, `no-deps`]],
  ])(`follows the installed resolution when resolutions selects %s`, (override, range, expected) => makeTemporaryMonorepoEnv({
    name: `root`, private: true, workspaces: [`packages/*`], resolutions: {[`no-deps`]: override},
  }, {
    [`packages/a-app`]: {name: `a-app`, dependencies: {[`no-deps`]: range}},
    [`packages/no-deps`]: {name: `no-deps`, version: `1.0.0`},
  }, async ({path, run}) => {
    await run(`install`);
    const installed = await run(`exec`, `node`, `-p`, `require('no-deps/package.json').version`, {cwd: ppath.join(path, `packages/a-app` as PortablePath)});
    expect(installed.stdout.trim()).toBe(override);

    const {stdout} = await run(`workspaces`, `foreach`, `-R`, `--from`, `a-app`, `exec`, `node`, `-p`, `require('./package.json').name`);
    expect(stdout.trim().split(`\n`).sort()).toEqual(expected);
  })());

  test(
    `respects dependency kinds when following a semver workspace`,
    makeTemporaryMonorepoEnv({name: `root`, private: true, workspaces: [`packages/*`]}, {
      [`packages/a-app`]: {name: `a-app`, devDependencies: {[`z-lib`]: `^1.0.0`}},
      [`packages/z-lib`]: {name: `z-lib`, version: `1.0.0`},
    }, async ({run}) => {
      await run(`install`);
      const names = async (kind: string) => (await run(`workspaces`, `foreach`, `-R`, `--from`, `a-app`, `--followed-dependencies`, kind, `exec`, `node`, `-p`, `require('./package.json').name`)).stdout.trim().split(`\n`).sort();
      expect(await names(`prod`)).toEqual([`a-app`]);
      expect(await names(`dev`)).toEqual([`a-app`, `z-lib`]);
    }),
  );

  test(
    `does not follow a regular dependency replaced by a workspace profile`,
    makeTemporaryMonorepoEnv({name: `root`, private: true, workspaces: [`packages/*`]}, {
      [`packages/a-app`]: {name: `a-app`, dependencies: {[`no-deps`]: `^1.0.0`}},
      [`packages/no-deps`]: {name: `no-deps`, version: `1.0.0`},
    }, async ({path, run}) => {
      await xfs.writeFilePromise(ppath.join(path, `.yarnrc.yml` as PortablePath), `workspaceProfiles:\n  default:\n    devDependencies:\n      no-deps: 2.0.0\n`);
      await run(`install`);
      const installed = await run(`exec`, `node`, `-p`, `require('no-deps/package.json').version`, {cwd: ppath.join(path, `packages/a-app` as PortablePath)});
      expect(installed.stdout.trim()).toBe(`2.0.0`);

      const {stdout} = await run(`workspaces`, `foreach`, `-R`, `--from`, `a-app`, `--followed-dependencies`, `prod`, `exec`, `node`, `-p`, `require('./package.json').name`);
      expect(stdout.trim()).toBe(`a-app`);
    }),
  );

  test(
    `does not follow registry dependencies solved by an island`,
    makeTemporaryMonorepoEnv({name: `root`, private: true, workspaces: [`packages/*`]}, {
      [`packages/a-app`]: {name: `a-app`, dependencies: {[`no-deps`]: `1.0.0`}},
      [`packages/no-deps`]: {name: `no-deps`, version: `1.0.0`},
    }, async ({path, run}) => {
      await yarn.writeConfiguration(path, {unstableIslands: {main: {workspaces: [`a-app`], linker: `node-modules`}}});
      await run(`install`);
      const installed = await run(`exec`, `node`, `-p`, `require.resolve('no-deps/package.json')`, {cwd: ppath.join(path, `packages/a-app` as PortablePath)});
      expect(installed.stdout).not.toContain(`/packages/no-deps/`);

      const {stdout} = await run(`workspaces`, `foreach`, `-R`, `--from`, `a-app`, `exec`, `node`, `-p`, `require('./package.json').name`);
      expect(stdout.trim()).toBe(`a-app`);
    }),
  );
});
