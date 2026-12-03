export {};

describe(`Commands`, () => {
  describe(`npm info`, () => {
    test(
      `it should return information about the latest version of a package if no range is specified`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        const {stdout} = await run(`npm`, `info`, `no-deps`, `--json`);
        expect(JSON.parse(stdout)).toEqual(expect.objectContaining({
          version: `2.0.0`,
        }));
      }),
    );

    test(
      `it should return information about a specific version if requested`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        const {stdout} = await run(`npm`, `info`, `no-deps@1.0.0`, `--json`);
        expect(JSON.parse(stdout)).toEqual(expect.objectContaining({
          version: `1.0.0`,
        }));
      }),
    );

    test(
      `it should return information about the highest version that satisfies a range`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        const {stdout} = await run(`npm`, `info`, `no-deps@^1.0.0`, `--json`);
        expect(JSON.parse(stdout)).toEqual(expect.objectContaining({
          version: `1.1.0`,
        }));
      }),
    );

    test(
      `it should return information about a tagged version if requested`,
      makeTemporaryEnv({}, async ({path, run, source}) => {
        const {stdout} = await run(`npm`, `info`, `no-deps-tags@rc`, `--json`);
        expect(JSON.parse(stdout)).toEqual(expect.objectContaining({
          version: `1.0.0-rc.1`,
        }));
      }),
    );

    test(
      `it should ignore the invalid versions listed by the registry`,
      makeTemporaryEnv({}, async ({run}) => {
        expect(JSON.parse((await run(`npm`, `info`, `invalid-versions`, `--json`)).stdout)).toEqual(expect.objectContaining({
          version: `2.0.0`,
        }));

        expect(JSON.parse((await run(`npm`, `info`, `invalid-versions@*`, `--json`)).stdout)).toEqual(expect.objectContaining({
          version: `2.0.0`,
        }));

        expect(JSON.parse((await run(`npm`, `info`, `invalid-versions@^1.0.0`, `--json`)).stdout)).toEqual(expect.objectContaining({
          version: `1.0.0`,
        }));

        await expect(run(`npm`, `info`, `invalid-versions@legacy`, `--json`)).rejects.toThrow(/The `legacy` tag of invalid-versions points to an invalid semver version \(3\.0\)/);
        await expect(run(`npm`, `info`, `invalid-versions@3.0`, `--json`)).rejects.toThrow(/The registry lists 3\.0 as a version of invalid-versions, but it isn't a valid semver version/);
      }),
    );
  });
});
