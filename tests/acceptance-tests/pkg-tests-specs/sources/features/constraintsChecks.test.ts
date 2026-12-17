import {Filename, ppath, xfs} from '@yarnpkg/fslib';

describe(`Features`, () => {
  describe(`Constraints Checks`, () => {
    test(
      `should detect constraints errors on install when enableConstraintsChecks is set to true`,
      makeTemporaryEnv({}, {
        enableConstraintsChecks: true,
      }, async ({path, run}) => {
        await xfs.writeFilePromise(ppath.join(path, `yarn.config.cjs`), [
          `exports.constraints = ({ Yarn }) => {\n`,
          `  for (const workspace of Yarn.workspaces()) {\n`,
          `    workspace.set('foo', 'bar')\n`,
          `  }\n`,
          `};\n`,
        ].join(``));

        await expect(run(`install`)).rejects.toThrow(/Constraint check failed; run yarn constraints for more details/);
      }),
    );

    test(
      `should not check the constraints with --mode=update-lockfile, which doesn't update the install state`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, {
        enableConstraintsChecks: true,
      }, async ({path, run}) => {
        await xfs.writeFilePromise(ppath.join(path, `yarn.config.cjs`), [
          `exports.constraints = () => {};\n`,
        ].join(``));

        await run(`install`);

        // A dependency the previous install's resolution tree doesn't have
        const manifestPath = ppath.join(path, Filename.manifest);
        const manifest = await xfs.readJsonPromise(manifestPath);
        manifest.dependencies[`one-fixed-dep`] = `1.0.0`;
        await xfs.writeJsonPromise(manifestPath, manifest);

        await run(`install`, `--mode=update-lockfile`);

        const lockfile = await xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`);
        expect(lockfile).toContain(`one-fixed-dep@npm:1.0.0`);

        // The next full install checks them
        await run(`install`);
      }),
    );

    test(
      `should keep detecting constraints errors on the following installs`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, {
        enableConstraintsChecks: true,
      }, async ({path, run, source}) => {
        await xfs.writeFilePromise(ppath.join(path, `yarn.config.cjs`), [
          `exports.constraints = ({ Yarn }) => {\n`,
          `  for (const workspace of Yarn.workspaces()) {\n`,
          `    workspace.set('foo', 'bar')\n`,
          `  }\n`,
          `};\n`,
        ].join(``));

        await expect(run(`install`)).rejects.toThrow(/Constraint check failed/);

        // The packages are installed, so the commands that only need them work
        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.0.0`,
        });

        // ... but the project isn't up-to-date until the constraints are met
        await expect(run(`install`)).rejects.toThrow(/Constraint check failed/);
      }),
    );

    test(
      `should still detect constraints errors after a lazy install went through`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, {
        enableConstraintsChecks: true,
      }, async ({path, run, source}) => {
        await xfs.writeFilePromise(ppath.join(path, `yarn.config.cjs`), [
          `exports.constraints = ({ Yarn }) => {\n`,
          `  for (const workspace of Yarn.workspaces()) {\n`,
          `    workspace.set('foo', 'bar')\n`,
          `  }\n`,
          `};\n`,
        ].join(``));

        await expect(run(`install`)).rejects.toThrow(/Constraint check failed/);

        const manifestPath = ppath.join(path, Filename.manifest);
        const manifest = await xfs.readJsonPromise(manifestPath);
        manifest.dependencies[`one-fixed-dep`] = `1.0.0`;
        await xfs.writeJsonPromise(manifestPath, manifest);

        // Lazy installs don't check the constraints: this one succeeds, but
        // it can't vouch for them
        await expect(source(`require('one-fixed-dep')`)).resolves.toMatchObject({
          name: `one-fixed-dep`,
          version: `1.0.0`,
        });

        await expect(run(`install`)).rejects.toThrow(/Constraint check failed/);
      }),
    );

    test(
      `should check the constraints of a project that only lazy installs have seen change`,
      makeTemporaryEnv({
        foo: `bar`,
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, {
        enableConstraintsChecks: true,
      }, async ({path, run, source}) => {
        await xfs.writeFilePromise(ppath.join(path, `yarn.config.cjs`), [
          `exports.constraints = ({ Yarn }) => {\n`,
          `  for (const workspace of Yarn.workspaces()) {\n`,
          `    workspace.set('foo', 'bar')\n`,
          `  }\n`,
          `};\n`,
        ].join(``));

        await run(`install`);

        // Constraints were checked, and nothing changed since
        await expect(run(`install`)).resolves.toMatchObject({
          stdout: expect.stringContaining(`All dependencies are up-to-date`),
        });

        const manifestPath = ppath.join(path, Filename.manifest);
        const manifest = await xfs.readJsonPromise(manifestPath);
        manifest.foo = `baz`;
        await xfs.writeJsonPromise(manifestPath, manifest);

        await run(`node`, `-e`, `require('no-deps')`);

        await expect(run(`install`)).rejects.toThrow(/Constraint check failed/);

        manifest.foo = `bar`;
        await xfs.writeJsonPromise(manifestPath, manifest);

        await run(`install`);

        await expect(run(`install`)).resolves.toMatchObject({
          stdout: expect.stringContaining(`All dependencies are up-to-date`),
        });
      }),
    );
  });
});
