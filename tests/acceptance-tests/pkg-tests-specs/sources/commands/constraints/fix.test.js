import {Filename, ppath, xfs} from '@yarnpkg/fslib';

describe(`Commands`, () => {
  describe(`constraints --fix`, () => {
    for (const type of [`dependencies`, `devDependencies`, `peerDependencies`]) {
      it(`should report and fix range updates in ${type}`, makeTemporaryEnv({
        [type]: {[`no-deps`]: `1.0.0`},
      }, async ({path, run}) => {
        await run(`install`);

        await xfs.writeFilePromise(ppath.join(path, `yarn.config.cjs`), `
          exports.constraints = ({Yarn}) => {
            for (const dep of Yarn.dependencies({ident: 'no-deps'}))
              dep.update('2.0.0');
          };
        `);

        await expect(run(`constraints`)).rejects.toThrow(`Invalid field ${type}["no-deps"]`);
        await run(`constraints`, `--fix`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toMatchObject({
          [type]: {[`no-deps`]: `2.0.0`},
        });

        await run(`constraints`);
      }));
    }

    it(`shouldn't crash due to an unending fix loop`, makeTemporaryEnv({
      foo: ``,
    }, async ({path, run, source}) => {
      await run(`install`);

      await xfs.writeFilePromise(ppath.join(path, `yarn.config.cjs`), `
        exports.constraints = ({Yarn}) => {
          for (const w of Yarn.workspaces()) {
            w.set(['foo'], \`\${w.manifest.foo}x\`);
          }
        };
      `);

      await run(`constraints`, `--fix`);

      await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toMatchObject({
        foo: `xxxxxxxxxx`,
      });
    }));
  });
});
