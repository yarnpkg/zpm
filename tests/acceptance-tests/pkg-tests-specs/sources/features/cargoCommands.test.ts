import {Filename, PortablePath, ppath, xfs}                                                              from '@yarnpkg/fslib';
import {tests, yarn}                                                                                     from 'pkg-tests-core';

import {makeCrate, readIsland, readLockedVersions, readManifest, setupCargoIsland, writeApp, writeFiles} from '../../../pkg-tests-core/sources/utils/cargo';

describe(`Features`, () => {
  describe(`Commands on crates`, () => {
    test(
      `it should support the crates in the commands that work on workspaces`,
      makeTemporaryEnv({
        workspaces: [`crates/*`, `packages/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `[dependencies]\nzlib = { path = "../zlib" }\n`),
          [`crates/zlib/Cargo.toml`]: makeCrate(`zlib`),
          [`packages/native/package.json`]: JSON.stringify({name: `native`, scripts: {build: `echo built`}}),
          [`crates/native/Cargo.toml`]: makeCrate(`native_crate`, `[dependencies]\nzlib = { path = "../zlib" }\ncargo-no-deps = "1"\n`),
        });

        await run(`install`);

        // The crates don't have scripts
        await expect(run(`workspaces`, `foreach`, `-A`, `-e`, `js`, `-e`, `rs`, `run`, `build`)).resolves.toMatchObject({
          stdout: expect.stringContaining(`built`),
        });

        // The crates a crate depends on come first
        const {stdout} = await run(`workspaces`, `foreach`, `-At`, `-e`, `rs`, `exec`, `pwd`);
        const folders = stdout.trim().split(`\n`).map((line: string) => line.trim().split(/[\\/]/).pop());

        expect(folders.indexOf(`zlib`)).toBeLessThan(folders.indexOf(`app`));
        expect(folders.indexOf(`zlib`)).toBeLessThan(folders.indexOf(`native`));

        await expect(run(`why`, `cargo-no-deps`)).resolves.toMatchObject({
          stdout: expect.stringContaining(`cargo-no-deps@cargo:1.1.0`),
        });

        await expect(run(`info`, `-A`)).resolves.toMatchObject({
          stdout: expect.stringContaining(`cargo-no-deps@cargo:1.1.0`),
        });
      }),
    );

    test(
      `it should add and remove dependencies in the Cargo.toml of the crates`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`Cargo.toml`]: `[workspace]\nmembers = ["crates/app", "crates/core"]\n\n[workspace.dependencies]\ncargo-one-dep = "1"\n`,
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `\n[dependencies]\n# The core\ncargo-optional = { version = "1", optional = true }\n\n[features]\nextra = ["dep:cargo-optional"]\n`),
          [`crates/core/Cargo.toml`]: makeCrate(`core-lib`),
        });

        await run(`install`);

        const cwd = ppath.join(path, `crates/app`);
        const manifest = await xfs.readFilePromise(ppath.join(path, Filename.manifest), `utf8`);

        await run(`add`, `cargo-no-deps`, `cargo-one-dep`, `core-lib`, {cwd});
        await run(`add`, `-D`, `cargo-dev-only@1`, {cwd});

        await expect(readManifest(cwd)).resolves.toEqual(makeCrate(`app`, [
          ``,
          `[dependencies]`,
          `cargo-no-deps = "1.1.0"`,
          `cargo-one-dep = { workspace = true }`,
          `# The core`,
          `cargo-optional = { version = "1", optional = true }`,
          `core-lib = { path = "../core" }`,
          ``,
          `[features]`,
          `extra = ["dep:cargo-optional"]`,
          ``,
          `[dev-dependencies]`,
          `cargo-dev-only = "1"`,
          ``,
        ].join(`\n`)));

        const island = JSON.stringify(await readIsland(path));

        expect(island).toContain(`cargo-no-deps@cargo:1.1.0`);
        expect(island).toContain(`cargo-one-dep@cargo:1.0.0`);
        expect(island).toContain(`cargo-dev-only@cargo:1.0.0`);

        // The features and the renames can be part of the range
        await run(`add`, `cargo-no-deps@cargo:^1.1#features=std`, `renamed@cargo:cargo-dev-only`, {cwd});

        await expect(readManifest(cwd)).resolves.toContain(`cargo-no-deps = { version = "1.1", features = ["std"] }\n`);
        await expect(readManifest(cwd)).resolves.toContain(`renamed = { version = "1.0.0", package = "cargo-dev-only" }\n`);

        await run(`remove`, `cargo-*`, `core-lib`, `renamed`, {cwd});

        await expect(readManifest(cwd)).resolves.toEqual(makeCrate(`app`, `\n[features]\nextra = []\n`));
        await expect(xfs.readFilePromise(ppath.join(path, Filename.manifest), `utf8`)).resolves.toEqual(manifest);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should refuse to add what a Cargo.toml can't have`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: makeCrate(`app`),
        });

        await run(`install`);

        const cwd = ppath.join(path, `crates/app`);

        const cases: Array<[Array<string>, string]> = [
          [[`-P`, `cargo-no-deps`], `crates don't have peer dependencies`],
          [[`-D`, `-O`, `cargo-no-deps`], `the development dependencies of a crate can't be optional`],
          [[`no-deps@npm:^1.0.0`], `only the crates of the registry, of git repositories, and of the project`],
          [[`no-deps@file:./foo`], `only the crates of the registry, of git repositories, and of the project`],
          [[`cargo-no-deps@beta`], `the crates don't have tags`],
          [[`https://github.com/yarnpkg/example.git`], `the crate must be named`],
          [[`cargo-no-deps@https://github.com/yarnpkg/example.git#semver=^1.0.0`], `Cargo can't pick the tag of a repository from a range`],
          [[`cargo-no-deps@https://github.com/yarnpkg/example.git#workspace=foo`], `the crates of a repository are found by their name`],
          [[`@types/no-deps`], `the names of the crates don't have scopes`],
          [[`other@workspace:^`], `it isn't another crate of the same island`],
          // Restored once the install fails
          [[`cargo-no-deps@42`], `No version of cargo-no-deps (42) >=42.0.0, <43.0.0 can be used`],
          [[`cargo-missing`], `cargo-missing`],
        ];

        for (const [args, message] of cases) {
          await expect(run(`add`, ...args, {cwd})).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(message),
          });

          await expect(readManifest(cwd)).resolves.toEqual(makeCrate(`app`));
        }
      }),
    );

    tests.testIf(
      `venvLinker`,
      `it should only work on the workspaces of the current ecosystem, unless told otherwise`,
      makeTemporaryEnv({
        name: `root`,
        workspaces: [`crates/*`, `packages/*`, `python/*`],
      }, async ({path, run}) => {
        const registryUrl = await tests.startPackageServer();

        await yarn.writeConfiguration(path, {
          cargoRegistryServer: `${registryUrl}/cargo/`,
          unstableIslands: {
            rust: {workspaces: [`*`], linker: `cargo`},
            python: {workspaces: [`tool`], linker: `venv`},
          },
        });

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: makeCrate(`app`),
          [`packages/native/Cargo.toml`]: makeCrate(`native_crate`),
          [`packages/web/package.json`]: JSON.stringify({name: `web`}),
          [`python/tool/package.json`]: JSON.stringify({name: `tool`, ecosystem: `pypi`}),
        });

        await run(`install`, `--mode=update-lockfile`);

        const cases: Array<[string, Array<string>, Array<string>]> = [
          [`.`, [], [`.`, `packages/web`]],
          [`packages/web`, [], [`.`, `packages/web`]],
          [`packages/native`, [], [`crates/app`, `packages/native`]],
          [`crates/app`, [], [`crates/app`, `packages/native`]],
          [`python/tool`, [], [`python/tool`]],
          [`.`, [`-e`, `rs`], [`crates/app`, `packages/native`]],
          [`crates/app`, [`--ecosystem=py`], [`python/tool`]],
          [`crates/app`, [`-e`, `py`, `-e`, `js`], [`.`, `packages/web`, `python/tool`]],
        ];

        for (const [folder, args, expected] of cases) {
          const cwd = ppath.join(path, folder as PortablePath);

          const list = await run(`workspaces`, `list`, `--json`, ...args, {cwd});
          expect(list.stdout.trim().split(`\n`).map((line: string) => JSON.parse(line).location).sort()).toEqual(expected);

          const foreach = await run(`workspaces`, `foreach`, `-A`, ...args, `exec`, `pwd`, {cwd});
          const folders = foreach.stdout.split(`\n`).filter((line: string) => line.startsWith(`/`));
          expect(folders.map((line: string) => ppath.relative(path, line as PortablePath) || `.`).sort()).toEqual(expected);
        }

        await expect(run(`workspaces`, `list`, `-e`, `go`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`go`),
        });
      }),
    );

    test(
      `it should upgrade the crates`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
        dependencies: {[`no-deps`]: `1.0.0`},
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const root = `[workspace]\nmembers = ["crates/app", "crates/core"]\n\n[workspace.dependencies]\n# Shared\ncargo-no-deps = { version = "1.0.0", features = ["std"] }\ncargo-optional = "0.1"\n`;

        await writeFiles(path, {
          [`Cargo.toml`]: root,
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `\n[dependencies]\ncargo-no-deps.workspace = true\ncore-lib = { path = "../core" }\nrenamed = { version = "1", package = "cargo-dev-only" }\n`),
          [`crates/core/Cargo.toml`]: makeCrate(`core-lib`, `\n[target.'cfg(unix)'.dependencies]\n# Pinned\ncargo-one-dep = { version = "1", default-features = false }\n`),
        });

        await run(`install`);

        const cwd = ppath.join(path, `crates/app`);
        const manifest = await xfs.readFilePromise(ppath.join(path, Filename.manifest), `utf8`);

        // From any crate, for all of them
        await run(`up`, `cargo-*`, `renamed`, {cwd});

        // Nothing inherits cargo-optional
        await expect(readManifest(path)).resolves.toEqual(root.replace(`1.0.0`, `1.1.0`));

        await expect(readManifest(cwd)).resolves.toEqual(makeCrate(`app`, `\n[dependencies]\ncargo-no-deps.workspace = true\ncore-lib = { path = "../core" }\nrenamed = { version = "1.0.0", package = "cargo-dev-only" }\n`));

        await expect(readManifest(ppath.join(path, `crates/core`))).resolves.toEqual(makeCrate(`core-lib`, `\n[target.'cfg(unix)'.dependencies]\n# Pinned\ncargo-one-dep = { version = "1.0.0", default-features = false }\n`));

        await expect(xfs.readFilePromise(ppath.join(path, Filename.manifest), `utf8`)).resolves.toEqual(manifest);

        await run(`install`, `--immutable`);

        // The ranges mean what they mean for Cargo
        await run(`up`, `-e`, `rs`, `cargo-no-deps@1.0`);
        await expect(readManifest(path)).resolves.toEqual(root.replace(`1.0.0`, `1.0`));

        await run(`up`, `-e`, `rs`, `-E`, `cargo-no-deps`);
        await expect(readManifest(path)).resolves.toEqual(root.replace(`1.0.0`, `=1.1.0`));

        await run(`up`, `-e`, `rs`, `cargo-no-deps@cargo:1.1`);
        await expect(readManifest(path)).resolves.toEqual(root.replace(`1.0.0`, `1.1`));

        await expect(run(`up`, `cargo-no-deps`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`-e,--ecosystem option (rs)`),
        });

        await expect(run(`up`, `no-deps`, {cwd})).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`-e,--ecosystem option (js)`),
        });

        await expect(run(`up`, `cargo-no-deps@beta`, {cwd})).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`the crates don't have tags`),
        });

        await expect(run(`up`, `cargo-missing`, {cwd})).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`doesn't match any dependency`),
        });

        await expect(readManifest(path)).resolves.toEqual(root.replace(`1.0.0`, `1.1`));
      }),
    );

    test(
      `it should refresh the lockfile resolutions of the crates`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `\n[dependencies]\ncargo-no-deps = "=1.0.0"\n`),
        });

        await run(`install`);

        const [olderEntry] = Object.values(await readIsland(path));

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `\n[dependencies]\ncargo-no-deps = "1"\n`),
        });

        await run(`install`);

        // As if 1.1.0 had been released after the project was installed
        const lockfilePath = ppath.join(path, Filename.lockfile);
        const lockfile = JSON.parse(await xfs.readFilePromise(lockfilePath, `utf8`));
        lockfile.islands.rust = {[`cargo-no-deps@cargo:^1, cargo-no-deps@cargo:^1.0.0`]: olderEntry};
        await xfs.writeFilePromise(lockfilePath, `${JSON.stringify(lockfile, null, 2)}\n`);

        await run(`install`);
        expect(JSON.stringify(await readIsland(path))).toContain(`cargo-no-deps@cargo:1.0.0`);

        await run(`up`, `-R`, `cargo-no-deps`);
        expect(JSON.stringify(await readIsland(path))).toContain(`cargo-no-deps@cargo:1.0.0`);

        await run(`up`, `-R`, `-e`, `rs`, `cargo-no-deps`);
        expect(JSON.stringify(await readIsland(path))).toContain(`cargo-no-deps@cargo:1.1.0`);
        await expect(readManifest(ppath.join(path, `crates/app`))).resolves.toContain(`cargo-no-deps = "1"`);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should only upgrade the crates when the patterns are about crates`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run}) => {
        await setupCargoIsland(path);
        await writeApp(path, `no-deps = "=1.0.0"`);
        await run(`install`);

        const manifestPath = ppath.join(path, Filename.manifest);
        const cratePath = ppath.join(path, `crates/app`);

        // The crates aren't part of what the root workspace upgrades
        await expect(run(`up`, `cargo:no-deps`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`-e,--ecosystem`),
        });

        await expect(run(`up`, `-e`, `js`, `-e`, `rs`, `cargo:cargo-no-deps`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`cargo:cargo-no-deps`),
        });

        await expect(xfs.readJsonPromise(manifestPath)).resolves.toMatchObject({dependencies: {[`no-deps`]: `1.0.0`}});

        await run(`up`, `-e`, `js`, `-e`, `rs`, `cargo:no-deps`);

        await expect(xfs.readJsonPromise(manifestPath)).resolves.toMatchObject({dependencies: {[`no-deps`]: `1.0.0`}});
        await expect(readManifest(cratePath)).resolves.toContain(`no-deps = "1.1.0"`);
      }),
    );

    test(
      `it should leave the crates out of the releases`,
      makeTemporaryMonorepoEnv({
        workspaces: [`packages/*`],
        version: `1.0.0`,
      }, {
        [`packages/web`]: {
          name: `web`,
          version: `1.0.0`,
        },
      }, async ({path, run}) => {
        await setupCargoIsland(path);
        await writeFiles(path, {[`packages/app/Cargo.toml`]: makeCrate(`app`)});
        await run(`install`);

        await run(`version`, `minor`, `--all`);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toMatchObject({version: `1.1.0`});
        await expect(xfs.readJsonPromise(ppath.join(path, `packages/web/package.json`))).resolves.toMatchObject({version: `1.1.0`});

        await expect(run(`version`, `minor`, {cwd: ppath.join(path, `packages/app`)})).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`app is a crate`),
        });
      }),
    );

    test(
      `it should describe the crates in the SBOM`,
      makeTemporaryEnv({
        name: `root`,
        workspaces: [`crates/*`, `packages/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: makeCrate(`app`, `[dependencies]\ncargo-renamed-dep = "1"\n[build-dependencies]\ncargo-optional = "1"\n[dev-dependencies]\ncargo-dev-only = "1"\n`),
          // Next to a crate of its own
          [`packages/both/package.json`]: JSON.stringify({name: `both`, version: `3.0.0`, dependencies: {[`no-deps`]: `1.0.0`}}),
          [`crates/both/Cargo.toml`]: makeCrate(`both-lib`, `[dependencies]\ncargo-build-metadata = "300"\n`),
        });

        await run(`install`);

        const {stdout} = await run(`info`, `--sbom`, `--all`);
        const {components} = JSON.parse(stdout);

        const find = (name: string) => components.find((component: any) => component.name === name);

        expect(find(`app`)).toMatchObject({version: `0.1.0`});
        expect(find(`both`)).toMatchObject({version: `3.0.0`});
        expect(find(`cargo-renamed-dep`)).toMatchObject({purl: `pkg:cargo/cargo-renamed-dep@1.0.0`, hashes: [{alg: `SHA-256`}]});
        expect(find(`cargo-renamed-dep`).scope).not.toEqual(`excluded`);
        expect(find(`cargo-no-deps`)).toMatchObject({version: `1.0.0`, purl: `pkg:cargo/cargo-no-deps@1.0.0`});
        expect(find(`cargo-optional`).scope).not.toEqual(`excluded`);
        expect(find(`cargo-dev-only`)).toMatchObject({scope: `excluded`});
        expect(find(`cargo-build-metadata`)).toMatchObject({version: `300.5.0+3.5.0`, purl: `pkg:cargo/cargo-build-metadata@300.5.0%2B3.5.0`});
        expect(find(`no-deps`)).toMatchObject({purl: `pkg:npm/no-deps@1.0.0`});
      }),
    );

    test(
      `it should add the versions supporting the Rust version of the project`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: `[package]\nname = "app"\nversion = "0.1.0"\nedition = "2024"\nrust-version = "1.85"\n`,
        });

        const cwd = ppath.join(path, `crates/app`);

        await run(`add`, `cargo-rust-version`, {cwd});
        await expect(readManifest(cwd)).resolves.toContain(`cargo-rust-version = "1.0.0"`);

        await run(`up`, `cargo-rust-version`, {cwd});
        await expect(readManifest(cwd)).resolves.toContain(`cargo-rust-version = "1.0.0"`);

        await writeFiles(path, {
          [`crates/app/Cargo.toml`]: (await readManifest(cwd)).replace(`1.85`, `1.90`),
        });

        await run(`up`, `cargo-rust-version`, {cwd});
        await expect(readManifest(cwd)).resolves.toContain(`cargo-rust-version = "1.1.0"`);
      }),
    );

    test(
      `it should keep the npm packages sharing the name of a crate when adding or upgrading them`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await setupCargoIsland(path);
        await writeFiles(path, {[`crates/a/Cargo.toml`]: makeCrate(`no-deps`)});
        await run(`install`);

        const manifestPath = ppath.join(path, Filename.manifest);

        await run(`up`, `no-deps`);
        await expect(xfs.readJsonPromise(manifestPath)).resolves.toMatchObject({dependencies: {[`no-deps`]: `^2.0.0`}});

        await run(`remove`, `no-deps`);
        await run(`add`, `no-deps`);
        await expect(xfs.readJsonPromise(manifestPath)).resolves.toMatchObject({dependencies: {[`no-deps`]: `^2.0.0`}});

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({name: `no-deps`, version: `2.0.0`});
      }),
    );

    test(
      `it should upgrade the crates to their latest version when only given features`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);
        await writeApp(path, `cargo-features = "=1.0.0"\nrenamed = { package = "cargo-no-deps", version = "=1.0.0" }`);
        await run(`install`);

        const cwd = ppath.join(path, `crates/app`);

        await run(`up`, `cargo:cargo-features#features=json`, `cargo:renamed#default-features=false`, {cwd});

        const manifest = await readManifest(cwd);
        expect(manifest).toMatch(/^cargo-features = \{ version = "1\.1\.0", features = \["json"\] \}$/m);
        expect(manifest).toMatch(/^renamed = \{ package = "cargo-no-deps", version = "1\.1\.0", default-features = false \}$/m);
      }),
    );

    test(
      `it should let the user remove a dependency that breaks the installs`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);
        await writeApp(path, `cargo-no-deps = "1"\ncargo-optional = "not a version"`);

        await expect(run(`install`)).rejects.toMatchObject({code: 1});

        await run(`remove`, `cargo-optional`, {cwd: ppath.join(path, `crates/app`)});
        await expect(readLockedVersions(path)).resolves.toEqual([`app@0.1.0`, `cargo-no-deps@1.1.0`]);
      }),
    );
  });
});
