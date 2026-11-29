describe(`Features`, () => {
  describe(`peerDependenciesMeta`, () => {
    test(
      `it should report a warning when omitting a peer dependencies`,
      makeTemporaryEnv(
        {
          dependencies: {[`peer-deps`]: `1.0.0`},
        },
        async ({path, run, source}) => {
          const {stdout} = await run(`install`);

          expect(stdout).toContain(`doesn't provide`);
        },
      ),
    );

    test(
      `it should not report a warning when omitting an optional peer dependency`,
      makeTemporaryEnv(
        {
          dependencies: {[`optional-peer-deps`]: `1.0.0`},
        },
        async ({path, run, source}) => {
          const {stdout} = await run(`install`);

          expect(stdout).not.toContain(`doesn't provide`);
        },
      ),
    );

    test(
      `it should not report a warning for the '@types' peer dependencies that are added automatically`,
      makeTemporaryEnv(
        {
          dependencies: {[`peer-deps`]: `1.0.0`},
        },
        async ({path, run, source}) => {
          const {stdout} = await run(`install`);

          expect(stdout).toContain(`doesn't provide no-deps`);
          expect(stdout).not.toContain(`@types/no-deps`);
        },
      ),
    );

    test(
      `it should report a warning when omitting an '@types' peer dependency that a package declares itself`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
          dependencies: {
            [`first`]: `workspace:*`,
            [`no-deps`]: `1.0.0`,
          },
        },
        {
          [`packages/first`]: {
            name: `first`,
            peerDependencies: {
              [`no-deps`]: `*`,
              [`@types/no-deps`]: `*`,
            },
          },
        },
        async ({path, run, source}) => {
          const {stdout} = await run(`install`);

          expect(stdout).toMatch(/doesn't provide @types\/no-deps \(p[a-f0-9]{6}\), requested by first\./);
        },
      ),
    );

    test(
      `it should not report a warning when omitting an '@types' peer dependency that a package declares as optional`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
          dependencies: {
            [`first`]: `workspace:*`,
            [`no-deps`]: `1.0.0`,
          },
        },
        {
          [`packages/first`]: {
            name: `first`,
            peerDependencies: {
              [`no-deps`]: `*`,
              [`@types/no-deps`]: `*`,
            },
            peerDependenciesMeta: {
              [`@types/no-deps`]: {optional: true},
            },
          },
        },
        async ({path, run, source}) => {
          const {stdout} = await run(`install`);

          expect(stdout).not.toContain(`doesn't provide`);
        },
      ),
    );

    test(
      `it should report collapsed a peer dependency warning when a direct peerDependency request is mismatched`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`mismatched-peer-deps-lvl1`]: `1.0.0`,
            [`no-deps`]: `1.1.0`,
          },
        },
        async ({path, run, source}) => {
          const {stdout} = await run(`install`);

          expect(stdout).toMatch(/no-deps is listed by your project with version 1\.1\.0 \(p[a-f0-9]{6}\), which doesn't satisfy what mismatched-peer-deps-lvl1 and other dependencies request \(1\.0\.0\)/);
        },
      ),
    );

    test(
      `it should report collapsed a peer dependency warning with corresponding root when a transitive peerDependency request is mismatched`,
      makeTemporaryEnv(
        {
          dependencies: {
            [`mismatched-peer-deps-lvl0`]: `1.0.0`,
            [`no-deps`]: `1.1.0`,
          },
        },
        async ({path, run, source}) => {
          const {stdout} = await run(`install`);

          expect(stdout).toMatch(/no-deps is listed by your project with version 1\.1\.0 \(p[a-f0-9]{6}\), which doesn't satisfy what mismatched-peer-deps-lvl[12] \(via mismatched-peer-deps-lvl0\) and other dependencies request \(1\.0\.0\)/);
        },
      ),
    );

    test(
      `it should report the intersection of the ranges when the requests of a mismatched peerDependency differ`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
          dependencies: {
            [`first`]: `workspace:*`,
            [`second`]: `workspace:*`,
            [`no-deps`]: `1.0.0`,
          },
        },
        {
          [`packages/first`]: {
            name: `first`,
            peerDependencies: {[`no-deps`]: `^1.0.1 || ^2.0.0`},
          },
          [`packages/second`]: {
            name: `second`,
            peerDependencies: {[`no-deps`]: `^1.1.0 || ^3.0.0`},
          },
        },
        async ({path, run, source}) => {
          const {stdout} = await run(`install`);

          expect(stdout).toMatch(/no-deps is listed by your project with version 1\.0\.0 \(p[a-f0-9]{6}\), which doesn't satisfy what first and other dependencies request \(\^1\.1\.0\)\./);
        },
      ),
    );

    test(
      `it should report that the ranges don't overlap when no version can satisfy the requests of a mismatched peerDependency`,
      makeTemporaryMonorepoEnv(
        {
          workspaces: [`packages/*`],
          dependencies: {
            [`first`]: `workspace:*`,
            [`second`]: `workspace:*`,
            [`no-deps`]: `1.0.0`,
          },
        },
        {
          [`packages/first`]: {
            name: `first`,
            peerDependencies: {[`no-deps`]: `^1.1.0 || ^2.0.0`},
          },
          [`packages/second`]: {
            name: `second`,
            peerDependencies: {[`no-deps`]: `^3.0.0`},
          },
        },
        async ({path, run, source}) => {
          const {stdout} = await run(`install`);

          expect(stdout).toMatch(/no-deps is listed by your project with version 1\.0\.0 \(p[a-f0-9]{6}\), which doesn't satisfy what first and other dependencies request \(but they have non-overlapping ranges!\)\./);
        },
      ),
    );

    test(
      `it should be able to access an implicit peer dependency`,
      makeTemporaryEnv(
        {
          dependencies: {
            'optional-peer-deps-implicit': `1.0.0`,
            'no-deps': `1.0.0`,
          },
        },
        async ({path, run, source}) => {
          await run(`install`);

          await expect(
            source(`
            require(require.resolve('no-deps', { paths: [require.resolve('optional-peer-deps-implicit/package.json')] })) === require('no-deps')`),
          ).resolves.toEqual(true);
        },
      ),
    );

    test(
      `it should automatically add corresponding '@types' optional peer dependencies`,
      makeTemporaryEnv(
        {
          dependencies: {
            'optional-peer-deps-implicit': `1.0.0`,
            '@types/no-deps': `1.0.0`,
          },
        },
        async ({path, run, source}) => {
          await run(`install`);

          await expect(
            source(`require(require.resolve('@types/no-deps', { paths: [require.resolve('optional-peer-deps-implicit/package.json')] })) === require('@types/no-deps')`),
          ).resolves.toEqual(true);
        },
      ),
    );

    test(
      `it should correctly resolve nested dependencies with different versions of types packages`,
      makeTemporaryEnv(
        {
          dependencies: {
            'peer-deps-implicit-types-conflict': `1.0.0`,
            '@types/no-deps': `1.0.0`,
          },
        },
        async ({path, run, source}) => {
          await run(`install`);

          await expect(
            source(`require('@types/no-deps').version`),
          ).resolves.toEqual(`1.0.0`);

          await expect(
            source(`require(require.resolve('@types/no-deps', { paths: [require.resolve('peer-deps-implicit-types-conflict/package.json')] })).version`),
          ).resolves.toEqual(`2.0.0`);
        },
      ),
    );
  });
});

export {};
