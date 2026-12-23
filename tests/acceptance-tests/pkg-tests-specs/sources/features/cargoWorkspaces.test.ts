import {npath, ppath, xfs}                                                                                         from '@yarnpkg/fslib';
import {execFileSync}                                                                                              from 'child_process';
import {tests, yarn}                                                                                               from 'pkg-tests-core';

import {hasCargo, makeCrate, readIsland, readLockedVersions, readManifest, setupCargoIsland, writeApp, writeFiles} from '../../../pkg-tests-core/sources/utils/cargo';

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
      `it should install the packages and the crates of a project`,
      makeTemporaryEnv({
        workspaces: [`packages/*`, `crates/*`],

        // Meant for the package of that name, not for the crate
        resolutions: {
          [`cargo-no-deps`]: `npm:no-deps@1.0.0`,
        },
      }, async ({path, run}) => {
        await setupCargoIsland(path, [`native_crate`]);

        await writeFiles(path, {
          [`packages/native/package.json`]: JSON.stringify({name: `native`, dependencies: {[`no-deps`]: `1.0.0`}, scripts: {check: `node -p "require('no-deps').version"`}}),
          [`crates/native/Cargo.toml`]: makeCrate(`native_crate`, `[dependencies]\ncargo-no-deps = "1"\n`),
          [`packages/app/package.json`]: JSON.stringify({name: `app`, dependencies: {native: `workspace:^`}}),
        });

        await run(`install`);

        await expect(run(`workspace`, `native`, `run`, `check`)).resolves.toMatchObject({
          stdout: `1.0.0\n`,
        });

        const island = JSON.stringify(await readIsland(path));

        expect(island).toContain(`cargo-no-deps@cargo:1.1.0`);
        expect(island).not.toContain(`npm:`);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should keep the crates out of the node_modules folders`,
      makeTemporaryEnv({
        workspaces: [`crates/*`, `packages/*`],
      }, async ({path, run}) => {
        const registryUrl = await tests.startPackageServer();

        await yarn.writeConfiguration(path, {
          nodeLinker: `node-modules`,
          cargoRegistryServer: `${registryUrl}/cargo/`,
          unstableIslands: {
            rust: {workspaces: [`*`], linker: `cargo`},
          },
        });

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `[dependencies]\ncargo-no-deps = "1"\n`),
          [`packages/js/package.json`]: JSON.stringify({name: `js`, dependencies: {[`no-deps`]: `1.0.0`}}),
        });

        await run(`install`);

        await expect(xfs.readdirPromise(ppath.join(path, `node_modules`))).resolves.not.toContain(`cargo-no-deps`);
        await expect(xfs.readdirPromise(ppath.join(path, `node_modules`))).resolves.not.toContain(`app`);
        await expect(xfs.readdirPromise(ppath.join(path, `node_modules`))).resolves.toContain(`no-deps`);
        expect(xfs.existsSync(ppath.join(path, `crates/app/node_modules`))).toEqual(false);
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
      `it should not use a crate for the npm package of the same name`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
        dependencies: {
          [`no-deps`]: `*`,
          [`no-deps-alias`]: `npm:no-deps@*`,
        },
        devDependencies: {
          [`no-deps-bins`]: `latest`,
        },
      }, async ({path, run, source}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`crates/a/Cargo.toml`]: makeCrate(`no-deps`),
          [`crates/b/Cargo.toml`]: makeCrate(`no-deps-bins`),
        });

        await run(`install`);

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({name: `no-deps`, version: `2.0.0`});
        await expect(source(`require('no-deps-alias')`)).resolves.toMatchObject({name: `no-deps`, version: `2.0.0`});
        await expect(source(`require('no-deps-bins/package.json')`)).resolves.toMatchObject({name: `no-deps-bins`});

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should run the global scripts from the folders of the crates`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
        scripts: {
          [`g:hello`]: `echo hello`,
        },
      }, async ({path, run}) => {
        await setupCargoIsland(path);
        await writeApp(path, `cargo-no-deps = "1"`);
        await run(`install`);

        const cwd = ppath.join(path, `crates/app`);

        await expect(run(`run`, `g:hello`, {cwd})).resolves.toMatchObject({stdout: `hello\n`});

        await expect(run(`run`, `missing`, {cwd})).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`missing`),
        });
        await expect(run(`run`, `missing`, {cwd})).rejects.not.toMatchObject({
          stdout: expect.stringContaining(`package.json`),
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
      `it should ignore the crates that Cargo generates`,
      makeTemporaryEnv({
        workspaces: [`crates/**`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);
        await writeApp(path, `cargo-no-deps = "1"`);

        await writeFiles(path, {
          [`crates/app/target/package/app-0.1.0/Cargo.toml`]: makeCrate(`app`),
          [`crates/custom-target/CACHEDIR.TAG`]: `Signature: 8a477f597d28d172789f06886806bc55\n`,
          [`crates/custom-target/package/app-0.1.0/Cargo.toml`]: makeCrate(`app`),
        });

        await run(`install`);
        await expect(readLockedVersions(path)).resolves.toEqual([`app@0.1.0`, `cargo-no-deps@1.1.0`]);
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
      `it should follow the path dependencies of the crates by their kind`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `[dependencies]\ncore = { path = "../core" }\n\n[dev-dependencies]\ntestkit = { path = "../testkit" }\n`),
          [`crates/core/Cargo.toml`]: makeCrate(`core`),
          [`crates/testkit/Cargo.toml`]: makeCrate(`testkit`),
        });

        await run(`install`);

        const followed = async (kind: string) => {
          const {stdout} = await run(`workspaces`, `foreach`, `--from`, `app`, `--follow-dependencies`, `--followed-dependencies`, kind, `-e`, `rs`, `exec`, `pwd`);
          return stdout.trim().split(`\n`).map((line: string) => ppath.basename(npath.toPortablePath(line.trim()))).sort();
        };

        await expect(followed(`prod`)).resolves.toEqual([`app`, `core`]);
        await expect(followed(`dev`)).resolves.toEqual([`app`, `testkit`]);
        await expect(followed(`all`)).resolves.toEqual([`app`, `core`, `testkit`]);
      }),
    );

    test(
      `it should refuse the packages depending on a crate`,
      makeTemporaryMonorepoEnv({
        workspaces: [`packages/*`, `crates/*`],
      }, {
        [`packages/web`]: {name: `web`, dependencies: {[`core`]: `workspace:^`}},
      }, async ({path, run}) => {
        await setupCargoIsland(path, [`core`]);

        await writeFiles(path, {
          [`crates/core/Cargo.toml`]: makeCrate(`core`),
        });

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`web depends on core@workspace:^, which is a workspace with a Cargo.toml`),
        });

        // The commands editing the manifests can still fix them
        await run(`remove`, `core`, {cwd: ppath.join(path, `packages/web`)});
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

    // The crates and the packages have nothing to do with each other, so
    // nothing should change for the packages of a project that gets crates
    test(
      `it should not mix up the packages with the crates of the same name`,
      makeTemporaryMonorepoEnv({
        workspaces: [`packages/*`, `crates/*`],
      }, {
        [`packages/web`]: {
          name: `web`,
          version: `1.0.0`,
          dependencies: {[`no-deps`]: `1.0.0`, [`lib`]: `workspace:^`},
        },
        [`packages/lib`]: {
          name: `lib`,
          version: `1.0.0`,
          peerDependencies: {[`no-deps`]: `*`},
          devDependencies: {[`no-deps`]: `2.0.0`},
        },
      }, async ({path, run}) => {
        await setupCargoIsland(path, [`no-deps`]);

        await writeFiles(path, {
          [`yarn.config.cjs`]: `exports.constraints = async ({Yarn}) => { for (const pkg of Yarn.packages()) if (pkg.workspace) console.log(pkg.ident, pkg.workspace.cwd); };\n`,
          [`crates/no-deps/Cargo.toml`]: makeCrate(`no-deps`),
        });

        await run(`install`);

        await expect(run(`constraints`)).resolves.toMatchObject({
          stdout: expect.not.stringContaining(`no-deps`),
        });

        const {stdout: list} = await run(`workspaces`, `list`, `--verbose`, `--json`);
        const workspaces = list.trim().split(`\n`).map((line: string) => JSON.parse(line));

        expect(workspaces.find((workspace: any) => workspace.name === `web`).workspaceDependencies).toEqual([`packages/lib`]);
        expect(workspaces.find((workspace: any) => workspace.name === `lib`)).toMatchObject({
          workspaceDependencies: [],
          mismatchedWorkspaceDependencies: [],
        });

        const {stdout: dependents} = await run(`workspaces`, `foreach`, `--from`, `no-deps`, `--follow-dependents`, `exec`, `pwd`);
        expect(dependents).not.toContain(`packages/`);
      }),
    );
  });
});
