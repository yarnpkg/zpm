import {ppath, xfs} from '@yarnpkg/fslib';

describe(`Commands`, () => {
  describe(`info`, () => {
    test(
      `it should print info for the specified package`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`info`, `no-deps`, `--json`);
        const data = stdout.match(/.*\n/g)!.map(line => JSON.parse(line));

        expect(data).toHaveLength(1);

        expect(data[0]).toMatchObject({
          value: `no-deps@npm:1.0.0`,
          children: {
            Version: `1.0.0`,
          },
        });
      }),
    );

    test(
      `it shouldn't print info for the transitive dependencies by default`,
      makeTemporaryEnv({
        dependencies: {
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        await expect(run(`info`, `no-deps`, `--json`)).rejects.toThrow();
      }),
    );

    test(
      `it should print info for the transitive dependencies if -R,--recursive is set`,
      makeTemporaryEnv({
        dependencies: {
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`info`, `no-deps`, `--recursive`, `--json`);
        const data = stdout.match(/.*\n/g)!.map(line => JSON.parse(line));

        expect(data).toHaveLength(1);

        expect(data[0]).toMatchObject({
          value: `no-deps@npm:1.0.0`,
          children: {
            Version: `1.0.0`,
          },
        });
      }),
    );

    test(
      `it should report virtual locators for nested virtual dependencies`,
      makeTemporaryEnv({
        dependencies: {
          [`peer-deps-lvl0`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`info`, `peer-deps-lvl1`, `--recursive`, `--virtuals`, `--json`);
        const data = stdout.match(/.*\n/g)!.map(line => JSON.parse(line));
        const base = data.find(entry => entry.value === `peer-deps-lvl1@npm:1.0.0`);

        expect(base.children.Dependencies).toEqual([{
          descriptor: `peer-deps-lvl2@npm:1.0.0`,
          locator: expect.stringMatching(/^peer-deps-lvl2@virtual:/),
        }]);
      }),
    );

    test(
      `it should tell the optional peer dependencies that aren't provided from the missing ones`,
      makeTemporaryEnv({
        dependencies: {
          [`peer-deps`]: `1.0.0`,
          [`optional-peer-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const getPeerDependencies = async (name: string) => {
          const {stdout} = await run(`info`, name, `--virtuals`, `--json`);
          const data = stdout.match(/.*\n/g)!.map(line => JSON.parse(line));

          return data.find(entry => entry.value.startsWith(`${name}@virtual:`)).children[`Peer dependencies`];
        };

        // The peer on the types of a peer dependency is added by Yarn, and is never required
        await expect(getPeerDependencies(`peer-deps`)).resolves.toEqual([
          {ident: `@types/no-deps`, locator: null, optional: true},
          {ident: `no-deps`, locator: null, optional: false},
        ]);

        await expect(getPeerDependencies(`optional-peer-deps`)).resolves.toEqual([
          {ident: `@types/no-deps`, locator: null, optional: true},
          {ident: `no-deps`, locator: null, optional: true},
        ]);

        const {stdout} = await run(`info`, `peer-deps`, `--virtuals`);

        expect(stdout).toContain(`@types/no-deps → not provided (optional)`);
        expect(stdout).toContain(`no-deps → ✘`);
        expect(stdout).not.toContain(`@types/no-deps → ✘`);
      }),
    );

    test(
      `it should print the packages that provide the peer dependencies`,
      makeTemporaryEnv({
        dependencies: {
          [`optional-peer-deps`]: `1.0.0`,
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`info`, `optional-peer-deps`, `--virtuals`, `--json`);
        const data = stdout.match(/.*\n/g)!.map(line => JSON.parse(line));

        expect(data.find(entry => entry.value.startsWith(`optional-peer-deps@virtual:`)).children[`Peer dependencies`]).toEqual([
          {ident: `@types/no-deps`, locator: null, optional: true},
          {ident: `no-deps`, locator: `no-deps@npm:1.0.0`, optional: true},
        ]);
      }),
    );

    test(
      `it shouldn't print info for other workspaces by default`,
      makeTemporaryEnv({
        workspaces: [
          `workspace`,
        ],
      }, async ({path, run, source}) => {
        await xfs.mkdirpPromise(ppath.join(path, `workspace`));
        await xfs.writeJsonPromise(ppath.join(path, `workspace/package.json`), {
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        });

        await run(`install`);

        await expect(run(`info`, `no-deps`, `--json`)).rejects.toThrow();
      }),
    );

    test(
      `it should print info for other workspaces if -A,--all is set`,
      makeTemporaryEnv({
        workspaces: [
          `workspace`,
        ],
      }, async ({path, run, source}) => {
        await xfs.mkdirpPromise(ppath.join(path, `workspace`));
        await xfs.writeJsonPromise(ppath.join(path, `workspace/package.json`), {
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        });

        await run(`install`);

        const {stdout} = await run(`info`, `no-deps`, `--all`, `--json`);
        const data = stdout.match(/.*\n/g)!.map(line => JSON.parse(line));

        expect(data).toHaveLength(1);

        expect(data[0]).toMatchObject({
          value: `no-deps@npm:1.0.0`,
          children: {
            Version: `1.0.0`,
          },
        });
      }),
    );

    test(
      `it should throw an error if the package is nowhere to be found`,
      makeTemporaryEnv({
      }, async ({path, run, source}) => {
        await run(`install`);

        await expect(run(`info`, `no-deps`, `--json`)).rejects.toThrow();
      }),
    );

    test(
      `it should print info for all the matching packages`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
          [`one-fixed-dep`]: `2.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`info`, `no-deps`, `--recursive`, `--json`);
        const data = stdout.match(/.*\n/g)!.map(line => JSON.parse(line));

        expect(data).toHaveLength(2);

        expect(data[0]).toMatchObject({
          value: `no-deps@npm:1.0.0`,
          children: {
            Version: `1.0.0`,
          },
        });

        expect(data[1]).toMatchObject({
          value: `no-deps@npm:2.0.0`,
          children: {
            Version: `2.0.0`,
          },
        });
      }),
    );

    test(
      `it should allow filtering packages by reference`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
          [`one-fixed-dep`]: `2.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`info`, `no-deps@npm:2.0.0`, `--recursive`, `--json`);
        const data = stdout.match(/.*\n/g)!.map(line => JSON.parse(line));

        expect(data).toHaveLength(1);

        expect(data[0]).toMatchObject({
          value: `no-deps@npm:2.0.0`,
          children: {
            Version: `2.0.0`,
          },
        });
      }),
    );

    test(
      `it should allow filtering packages by glob idents`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
          [`one-fixed-dep`]: `2.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`info`, `no-*`, `--recursive`, `--json`);
        const data = stdout.match(/.*\n/g)!.map(line => JSON.parse(line));

        expect(data).toHaveLength(2);

        expect(data[0]).toMatchObject({
          value: `no-deps@npm:1.0.0`,
          children: {
            Version: `1.0.0`,
          },
        });

        expect(data[1]).toMatchObject({
          value: `no-deps@npm:2.0.0`,
          children: {
            Version: `2.0.0`,
          },
        });
      }),
    );

    test(
      `it should allow filtering packages by both glob ident and reference`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
          [`one-fixed-dep`]: `2.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`info`, `*@npm:2.0.0`, `--recursive`, `--json`);
        const data = stdout.match(/.*\n/g)!.map(line => JSON.parse(line));

        expect(data).toHaveLength(2);

        expect(data[0]).toMatchObject({
          value: `no-deps@npm:2.0.0`,
          children: {
            Version: `2.0.0`,
          },
        });

        expect(data[1]).toMatchObject({
          value: `one-fixed-dep@npm:2.0.0`,
          children: {
            Version: `2.0.0`,
          },
        });
      }),
    );
  });
});
