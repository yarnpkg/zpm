import {ppath, xfs} from '@yarnpkg/fslib';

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
  });
});
