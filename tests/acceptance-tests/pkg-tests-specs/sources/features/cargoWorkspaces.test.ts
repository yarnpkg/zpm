import {ppath, xfs}                                                                  from '@yarnpkg/fslib';
import {yarn}                                                                        from 'pkg-tests-core';

import {makeCrate, readIsland, readManifest, setupCargoIsland, writeApp, writeFiles} from '../../../pkg-tests-core/sources/utils/cargo';

describe(`Features`, () => {
  describe(`Cargo workspaces`, () => {
    test(
      `it should install what the crates of the project depend on`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `[dependencies]\ncore-lib = { path = "../core" }\ncargo-one-dep = "1"\n`),
          [`crates/core/Cargo.toml`]: makeCrate(`core-lib`, `[dependencies]\ncargo-optional = { version = "1", optional = true }\n[dev-dependencies]\ncargo-dev-only = "1"\n`),
        });

        await run(`install`);

        const island = JSON.stringify(await readIsland(path));

        // All that `Cargo.lock` would list
        expect(island).toContain(`cargo-one-dep@cargo:1.0.0`);
        expect(island).toContain(`cargo-no-deps@cargo:1.1.0`);
        expect(island).toContain(`cargo-optional@cargo:1.0.0`);
        expect(island).toContain(`cargo-dev-only@cargo:1.0.0`);

        await run(`install`, `--immutable`);

        const {stdout} = await run(`workspaces`, `list`, `--json`, `-e`, `js`, `-e`, `rs`);
        const workspaces = stdout.trim().split(`\n`).map((line: string) => JSON.parse(line));

        expect(workspaces).toMatchObject([
          {location: `.`},
          {location: `crates/app`, name: `app`},
          {location: `crates/core`, name: `core-lib`},
        ]);
      }),
    );

    test(
      `it should list the crates in the root manifest`,
      makeTemporaryEnv({
        workspaces: [`crates/*`, `tools/cli`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`Cargo.toml`]: `# My workspace\n[workspace]\nmembers = ["crates/*"]\n\n[workspace.dependencies]\ncargo-no-deps = "1"\n`,
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `[dependencies]\ncargo-no-deps.workspace = true\n`),
        });

        await run(`install`);

        // Yarn writes its own list, and leaves the rest of the file alone
        await expect(readManifest(path)).resolves.toEqual(`# My workspace\n[workspace]\nmembers = [\n    "crates/app",\n]\n\n[workspace.dependencies]\ncargo-no-deps = "1"\n`);

        await writeFiles(path, {
          [`tools/cli/Cargo.toml`]: makeCrate(`cli`),
        });

        await run(`install`);

        await expect(readManifest(path)).resolves.toEqual(`# My workspace\n[workspace]\nmembers = [\n    "crates/app",\n    "tools/cli",\n]\n\n[workspace.dependencies]\ncargo-no-deps = "1"\n`);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should refuse to update the root manifest in immutable installs`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`crates/a/Cargo.toml`]: makeCrate(`a`),
          [`crates/b/Cargo.toml`]: makeCrate(`b`),
        });

        await run(`install`);

        await writeFiles(path, {
          [`Cargo.toml`]: `[workspace]\nmembers = ["crates/a"]\n`,
        });

        await expect(run(`install`, `--immutable`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`The members of the Cargo workspace`),
        });

        await expect(readManifest(path)).resolves.toEqual(`[workspace]\nmembers = ["crates/a"]\n`);
      }),
    );

    test(
      `it should create the root manifest when there's none`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`crates/a/Cargo.toml`]: makeCrate(`a`),
          [`crates/b/Cargo.toml`]: makeCrate(`b`),
        });

        await run(`install`);

        // The workspace of the crates is the one of the project
        await expect(readManifest(path)).resolves.toEqual(`[workspace]\nresolver = "2"\nmembers = [\n    "crates/a",\n    "crates/b",\n]\n`);
      }),
    );

    test(
      `it should refuse the crates that aren't workspaces`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `[dependencies]\nvendored = { path = "../../vendor/vendored" }\n`),
          [`vendor/vendored/Cargo.toml`]: makeCrate(`vendored`),
        });

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`vendored is in vendor/vendored, which isn't a workspace of the same island`),
        });
      }),
    );

    test(
      `it should ignore the crates of the projects without a Cargo island`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: `this isn't even valid`,
        });

        await run(`install`);

        await expect(run(`workspaces`, `list`)).resolves.toMatchObject({
          stdout: expect.not.stringContaining(`crates/app`),
        });
      }),
    );

    test(
      `it should refuse the projects with several Cargo islands`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await yarn.writeConfiguration(path, {
          unstableIslands: {
            one: {workspaces: [`a`, `b`], linker: `cargo`},
            two: {workspaces: [`c`, `d`], linker: `cargo`},
          },
        });

        await writeFiles(path, Object.fromEntries([`a`, `b`, `c`, `d`].map(name => {
          return [`crates/${name}/Cargo.toml`, makeCrate(name)];
        })));

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`The islands one, two all use the cargo linker`),
        });
      }),
    );

    test(
      `it should ignore the invalid manifests of the crates it doesn't install`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path, [`app`]);
        await writeApp(path, `cargo-no-deps = "1"`);

        await writeFiles(path, {
          [`crates/template/Cargo.toml`]: `[package]\nname = "{{name}}"\n{{#if license}}\n`,
        });

        await run(`install`);

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: `[package]\nname = "app"\n{{#if license}}\n`,
        });

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`crates/app/Cargo.toml`),
        });
      }),
    );

    test(
      `it should refuse the names that crates can't have`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `"été" = "1"`);
        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`été`),
        });

        await writeApp(path, ``);
        await expect(run(`add`, `日本`, {cwd: ppath.join(path, `crates/app`)})).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`isn't in the index`),
        });
      }),
    );

    test(
      `it should refuse the crates that are part of another workspace`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`tools/Cargo.toml`]: `[workspace]\nmembers = ["../crates/app"]\n`,
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `workspace = "../../tools"\n`),
        });

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`leads to tools`),
        });

        // The ones that are workspaces themselves as well
        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `[workspace]\n`),
        });

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`can't be the root of another one`),
        });
      }),
    );

    for (const [description, manifest] of [
      [`isn't valid`, `[package\n`],
      [`has invalid dependencies`, makeCrate(`app`, `[dependencies]\ncargo-no-deps = "not a version"\n`)],
      [`needs another Cargo workspace`, makeCrate(`app`, `workspace = "../elsewhere"\n`)],
    ] as const) {
      test(
        `it should only fail the installs when a crate ${description}`,
        makeTemporaryEnv({
          name: `root`,
          workspaces: [`crates/*`],
        }, async ({path, run}) => {
          await setupCargoIsland(path);

          await writeFiles(path, {
            [`crates/app/Cargo.toml`]: manifest,
          });

          await run(`config`, `get`, `nodeLinker`);

          await expect(run(`workspaces`, `list`, `-e`, `rs`)).resolves.toMatchObject({
            stdout: expect.stringContaining(`crates/app`),
          });

          await expect(run(`install`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(`Cargo.toml`),
          });
        }),
      );
    }

    test(
      `it should refuse the crates sharing their name with another workspace`,
      makeTemporaryMonorepoEnv({
        workspaces: [`packages/*`, `crates/*`],
      }, {
        [`packages/tool`]: {name: `tool`},
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        // The workspaces can't be told apart, whatever the command
        const expectRefused = async () => {
          for (const args of [[`install`], [`workspaces`, `list`]]) {
            await expect(run(...args)).rejects.toMatchObject({
              code: 1,
              stdout: expect.stringContaining(`has the same name as the workspace in`),
            });
          }
        };

        await writeFiles(path, {
          [`crates/a/Cargo.toml`]: makeCrate(`tool`),
        });

        await expectRefused();

        await writeFiles(path, {
          [`packages/tool/package.json`]: JSON.stringify({name: `web`}),
          [`crates/b/Cargo.toml`]: makeCrate(`tool`),
        });

        await expectRefused();
      }),
    );

    test(
      `it should refuse the workspaces that are both a package and a crate, whatever the islands`,
      makeTemporaryMonorepoEnv({
        workspaces: [`packages/*`],
      }, {
        [`packages/native`]: {name: `native`},
      }, async ({path, run}) => {
        await writeFiles(path, {
          [`packages/native/Cargo.toml`]: makeCrate(`native`),
        });

        for (const args of [[`install`], [`workspaces`, `list`]]) {
          await expect(run(...args)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(`The workspace in packages/native has both a package.json and a Cargo.toml`),
          });
        }

        // The root manifest of the Cargo workspace doesn't make a crate
        await xfs.removePromise(ppath.join(path, `packages/native/Cargo.toml`));
        await writeFiles(path, {
          [`Cargo.toml`]: `[workspace]\nmembers = []\n`,
        });

        await run(`install`);
      }),
    );

    test(
      `it should refuse the island patterns only matching workspaces of another kind`,
      makeTemporaryMonorepoEnv({
        workspaces: [`packages/*`, `crates/*`],
      }, {
        [`packages/web`]: {name: `web`},
      }, async ({path, run}) => {
        await setupCargoIsland(path, [`app`, `web`]);

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: makeCrate(`app`),
        });

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`The pattern web of island 'rust' only matches workspaces of other ecosystems than cargo, which its linker installs`),
        });

        const setIslands = async (unstableIslands: Record<string, {workspaces: Array<string>, linker: string}>) => {
          await yarn.writeConfiguration(path, {...await yarn.readConfiguration(path), unstableIslands});
        };

        // The workspaces of the other kind that a pattern matches along with
        // its own just aren't the island's
        await setIslands({
          rust: {workspaces: [`*`], linker: `cargo`},
          web: {workspaces: [`*`], linker: `node-modules`},
        });

        await run(`install`);

        await setIslands({
          rust: {workspaces: [`app`], linker: `cargo`},
          web: {workspaces: [`web`, `app`], linker: `node-modules`},
        });

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`The pattern app of island 'web' only matches workspaces of other ecosystems than npm, which its linker installs`),
        });
      }),
    );
  });
});
