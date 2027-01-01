import {Filename, ppath, xfs}                                                                                                  from '@yarnpkg/fslib';

import {makeCrate, readCrates, readIsland, readLock, readLockedVersions, readManifest, setupCargoIsland, writeApp, writeFiles} from '../../../pkg-tests-core/sources/utils/cargo';

describe(`Features`, () => {
  describe(`Crate resolution`, () => {
    test(
      `it should install the versions of a crate that aren't compatible side by side`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-lines = "1"\ncargo-uses-old-line = "1"`);

        await run(`install`);

        await expect(readCrates(path)).resolves.toEqual([
          `cargo-lines@cargo:0.8.5`,
          `cargo-lines@cargo:1.5.0`,
          `cargo-uses-old-line@cargo:1.0.0`,
        ]);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should support a crate depending on several versions of another`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-lines = "0.8"\n[build-dependencies]\ncargo-lines-1 = { package = "cargo-lines", version = "1" }\n[target.'cfg(windows)'.dependencies]\ncargo-lines = "=0.8.4"`);

        await run(`install`);

        await expect(readCrates(path)).resolves.toEqual([
          `cargo-lines@cargo:0.8.4`,
          `cargo-lines@cargo:1.5.0`,
        ]);

        expect(Object.keys(await readIsland(path))).toEqual([
          // Cargo has a single version of a line, which accepts both
          `cargo-lines@cargo:^0.8\\, =0.8.4`,
          `cargo-lines-1@cargo:cargo-lines@^1`,
        ]);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should support a crate depending on several lines of another under the same name`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-lines = "0.8"\n[build-dependencies]\ncargo-lines = "1"\n[target.'cfg(windows)'.dependencies]\ncargo-lines = "=0.8.4"`);

        const {stdout} = await run(`install`);
        expect(stdout).not.toContain(`Cargo doesn't accept`);

        await expect(readCrates(path)).resolves.toEqual([
          `cargo-lines@cargo:0.8.4`,
          `cargo-lines@cargo:1.5.0`,
        ]);

        await expect(readLock(path)).resolves.toContain(` "cargo-lines 0.8.4",\n "cargo-lines 1.5.0",\n`);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should support the crates of the registry depending on several lines of another under the same name`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-uses-two-lines = "1"`);

        const {stdout} = await run(`install`);
        expect(stdout).not.toContain(`Cargo doesn't accept`);

        await expect(readCrates(path)).resolves.toEqual([
          `cargo-lines@cargo:0.8.5`,
          `cargo-lines@cargo:1.5.0`,
          `cargo-uses-two-lines@cargo:1.0.0`,
        ]);

        await expect(readLock(path)).resolves.toContain(` "cargo-lines 0.8.5",\n "cargo-lines 1.5.0",\n`);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should refuse the dependencies under the same name that their lines don't tell apart`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-lines = ">=0.8"\n[build-dependencies]\ncargo-lines = ">=0.9"`);

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`it depends on \`cargo-lines\` several times`),
        });
      }),
    );

    test(
      `it should tell apart the ranges accepting a single line and several ones`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-lines = ">=0.9, <2"\n[build-dependencies]\ncargo-lines = "0.8"`);

        const {stdout} = await run(`install`);
        expect(stdout).not.toContain(`Cargo doesn't accept`);

        const crates = await readCrates(path);
        expect(crates).toHaveLength(2);
        expect(crates).toContain(`cargo-lines@cargo:0.8.5`);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should tell apart the crates used under the same name`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        // Cargo locks the dependencies of the platforms that don't exist too
        await writeApp(path, `dep = { package = "cargo-lines", version = "1" }\n[target.'cfg(any())'.dependencies]\ndep = { package = "cargo-no-deps", version = "1" }`);

        const {stdout} = await run(`install`);
        expect(stdout).not.toContain(`Cargo doesn't accept`);

        const crates = await readCrates(path);
        expect(crates).toHaveLength(2);
        expect(crates).toContain(`cargo-no-deps@cargo:1.1.0`);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should pick a single version for the ranges accepting several lines`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-uses-many-lines = "1"\ncargo-uses-old-line = "1"`);

        await run(`install`);

        // Like Cargo, it doesn't try to reuse the other line
        await expect(readCrates(path)).resolves.toEqual([
          `cargo-lines@cargo:0.8.5`,
          `cargo-lines@cargo:0.9.0`,
          `cargo-uses-many-lines@cargo:1.0.0`,
          `cargo-uses-old-line@cargo:1.0.0`,
        ]);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should keep the locked version of the ranges accepting several lines`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-lines = ">=0.8, <0.9"`);
        await run(`install`);

        await writeApp(path, `cargo-lines = ">=0.8, <0.9"\ncargo-uses-many-lines = "1"`);
        await run(`install`);

        await expect(readCrates(path)).resolves.toEqual([
          `cargo-lines@cargo:0.8.5`,
          `cargo-uses-many-lines@cargo:1.0.0`,
        ]);
      }),
    );

    test(
      `it should only pick prereleases when asked for them`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-lines = "*"`);
        await run(`install`);
        await expect(readCrates(path)).resolves.toEqual([`cargo-lines@cargo:1.5.0`]);

        await writeApp(path, `cargo-lines = "2.0.0-rc.1"`);
        await run(`install`);
        await expect(readCrates(path)).resolves.toEqual([`cargo-lines@cargo:2.0.0-rc.1`]);
      }),
    );

    test(
      `it should install the optional dependencies that the features enable`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const base = [`cargo-features@cargo:1.1.0`, `cargo-nested-features@cargo:1.0.0`];

        await writeApp(path, `cargo-features = { version = "1", default-features = false }`);
        await run(`install`);
        await expect(readCrates(path)).resolves.toEqual([...base]);

        await writeApp(path, `cargo-features = "1"`);
        await run(`install`);
        await expect(readCrates(path)).resolves.toEqual([`cargo-dev-only@cargo:1.0.0`, ...base]);

        await writeApp(path, `cargo-features = { version = "1", default-features = false, features = ["json", "cargo-lines"] }`);
        await run(`install`);
        await expect(readCrates(path)).resolves.toEqual([...base.slice(0, 1), `cargo-lines@cargo:1.5.0`, ...base.slice(1), `cargo-optional@cargo:1.0.0`]);

        await writeApp(path, `cargo-features = { version = "1", default-features = false, features = ["nested"] }`);
        await run(`install`);
        await expect(readCrates(path)).resolves.toEqual([...base, `cargo-no-deps@cargo:1.1.0`]);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should enable the features that any of the crates needs`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`crates/a/Cargo.toml`]: makeCrate(`a`, `[dependencies]\ncargo-features = { version = "1", default-features = false, features = ["json"] }\n`),
          [`crates/b/Cargo.toml`]: makeCrate(`b`, `[dependencies]\ncargo-features = { version = "1", default-features = false, features = ["nested"] }\n`),
        });

        await run(`install`);

        await expect(readCrates(path)).resolves.toEqual([
          `cargo-features@cargo:1.1.0`,
          `cargo-nested-features@cargo:1.0.0`,
          `cargo-no-deps@cargo:1.1.0`,
          `cargo-optional@cargo:1.0.0`,
        ]);
      }),
    );

    test(
      `it should pick a version having the features that are asked for`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-features = { version = "1", default-features = false, features = ["old"] }`);
        await run(`install`);
        await expect(readCrates(path)).resolves.toContain(`cargo-features@cargo:1.0.0`);

        await writeApp(path, `cargo-features = { version = "1", features = ["missing"] }`);

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`it doesn't have the feature \`missing\``),
        });
      }),
    );

    test(
      `it should link to a native library only once`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-links = "0.1"\ncargo-uses-links = "1"`);
        await run(`install`);

        // The version 1.1.0 needs another version of the library
        await expect(readCrates(path)).resolves.toEqual([
          `cargo-links@cargo:0.1.0`,
          `cargo-uses-links@cargo:1.0.0`,
        ]);

        await writeApp(path, `cargo-links = "0.1"\ncargo-uses-links = "1"`, `links = "native"\nbuild = "build.rs"\n`);
        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`the only package with links = "native"`),
        });
      }),
    );

    test(
      `it should prefer the versions supporting the Rust version of the project`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`Cargo.toml`]: `[workspace]\nresolver = "3"\nmembers = ["crates/app"]\n`,
        });

        await writeApp(path, `cargo-rust-version = "1"`, `rust-version = "1.70"\n`);
        await run(`install`);
        await expect(readCrates(path)).resolves.toEqual([`cargo-rust-version@cargo:1.0.0`]);

        // It's only a preference
        await writeApp(path, `cargo-rust-version = "1.1"`, `rust-version = "1.70"\n`);
        await run(`install`);
        await expect(readCrates(path)).resolves.toEqual([`cargo-rust-version@cargo:1.1.0`]);
      }),
    );

    test(
      `it should ignore the Rust version of the project with the older resolvers`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`Cargo.toml`]: `[workspace]\nresolver = "2"\nmembers = ["crates/app"]\n`,
        });

        await writeApp(path, `cargo-rust-version = "1"`, `rust-version = "1.70"\n`);
        await run(`install`);
        await expect(readCrates(path)).resolves.toEqual([`cargo-rust-version@cargo:1.1.0`]);
      }),
    );

    test(
      `it should not pick the versions that are too recent`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-published = "1"`);
        await run(`install`, {env: {YARN_CARGO_MINIMAL_AGE_GATE: `1d`}});
        await expect(readCrates(path)).resolves.toEqual([`cargo-published@cargo:1.0.0`]);

        await writeApp(path, `cargo-published = "1.1"`);
        await expect(run(`install`, {env: {YARN_CARGO_MINIMAL_AGE_GATE: `1d`}})).rejects.toMatchObject({code: 1});

        // Those without a publication time are fine
        await writeApp(path, `cargo-no-deps = "1"`);
        await run(`install`, {env: {YARN_CARGO_MINIMAL_AGE_GATE: `1d`}});
        await expect(readCrates(path)).resolves.toEqual([`cargo-no-deps@cargo:1.1.0`]);
      }),
    );

    test(
      `it should keep the yanked versions that are locked`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-no-deps = "1"`);
        await run(`install`, `--mode=update-lockfile`);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const lockfile = await xfs.readFilePromise(lockfilePath, `utf8`);
        expect(lockfile).toContain(`cargo-no-deps@cargo:1.1.0`);
        await xfs.writeFilePromise(lockfilePath, lockfile.replaceAll(`cargo:1.1.0`, `cargo:1.2.0`).replaceAll(`"version": "1.1.0"`, `"version": "1.2.0"`));

        await writeApp(path, `cargo-no-deps = "1"\ncargo-optional = "1"`);
        await run(`install`, `--mode=update-lockfile`);
        await expect(readCrates(path)).resolves.toEqual([
          `cargo-no-deps@cargo:1.2.0`,
          `cargo-optional@cargo:1.0.0`,
        ]);

        await writeApp(path, `cargo-no-deps = "=1.2.0"`);
        await run(`install`, `--mode=update-lockfile`);
        await expect(readCrates(path)).resolves.toEqual([`cargo-no-deps@cargo:1.2.0`]);
      }),
    );

    test(
      `it should refuse the crates of the registries named by their index`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-no-deps = { version = "1", registry-index = "sparse+https://index.crates.io/" }`);
        await run(`install`);

        await writeApp(path, `cargo-no-deps = { version = "1", registry-index = "https://example.org/index" }`);
        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`cargo-no-deps comes from the https://example.org/index registry`),
        });
      }),
    );

    test(
      `it should reuse the highest locked version that the new dependencies accept`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `old = { package = "cargo-wide-lines", version = "0.8" }\nnew = { package = "cargo-wide-lines", version = "0.10" }`);
        await run(`install`);

        await writeApp(path, `old = { package = "cargo-wide-lines", version = "0.8" }\nnew = { package = "cargo-wide-lines", version = "0.10" }\nany = { package = "cargo-wide-lines", version = ">=0.8" }`);
        await run(`install`);

        await expect(readCrates(path)).resolves.not.toContainEqual(expect.stringContaining(`0.11.0`));
        await expect(readIsland(path).then(island => Object.entries<any>(island).find(([key]) => key.includes(`>=0.8`))?.[1].resolution.resolution)).resolves.toContain(`0.10.0`);
      }),
    );

    test(
      `it should check that the locked crates are the ones the ranges ask for`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-no-deps = "1"\nalias = { package = "cargo-optional", version = "1" }`);
        await run(`install`);
        await run(`install`, `--check-resolutions`);

        const lockfilePath = ppath.join(path, Filename.lockfile);
        const lockfile = await xfs.readFilePromise(lockfilePath, `utf8`);

        for (const [from, to] of [[`cargo-no-deps@cargo:1.1.0`, `cargo-no-deps@cargo:2.0.0-beta.1`], [`cargo-no-deps@cargo:1.1.0`, `cargo-no-deps@cargo:cargo-optional@1.0.0`]]) {
          await xfs.writeFilePromise(lockfilePath, lockfile.replaceAll(from!, to!));

          await expect(run(`install`, `--check-resolutions`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(`no longer satisfies the descriptor`),
          });
        }
      }),
    );

    test(
      `it should ignore the empty features that some old crates list`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-empty-feature = "1"`);
        await run(`install`);

        await expect(readCrates(path)).resolves.toEqual([`cargo-empty-feature@cargo:1.0.0`, `cargo-no-deps@cargo:1.1.0`]);
      }),
    );

    test(
      `it should refuse the crates whose name has the wrong case`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);
        await writeApp(path, `Cargo-No-Deps = "1"`);

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`its name is cargo-no-deps`),
        });
      }),
    );

    test(
      `it should skip the versions that Cargo can't use`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
        dependencies: {
          [`cargo-invalid-latest`]: `cargo:^1`,
        },
      }, async ({path, run}) => {
        await setupCargoIsland(path);
        await writeApp(path, ``);
        await run(`install`);

        await expect(xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`)).resolves.toContain(`cargo-invalid-latest@cargo:1.0.0`);

        const cwd = ppath.join(path, `crates/app`);

        await run(`add`, `cargo-invalid-latest`, {cwd});
        await expect(readManifest(cwd)).resolves.toContain(`cargo-invalid-latest = "1.0.0"`);
      }),
    );

    test(
      `it should install the versions having larger numbers than npm supports`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);
        await writeApp(path, `cargo-large-version = "0.1"`);

        await run(`install`);
        await run(`install`, `--immutable`);

        await expect(readLockedVersions(path)).resolves.toEqual([`app@0.1.0`, `cargo-large-version@0.1.20261222101530123`]);
      }),
    );

    test(
      `it should not use the versions depending on crates that don't exist`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);
        await writeApp(path, `cargo-missing-dep = "1"`);

        await run(`install`);
        await expect(readLockedVersions(path)).resolves.toEqual([`app@0.1.0`, `cargo-missing-dep@1.0.0`]);

        await writeApp(path, `cargo-missing-dep = "1.1"`);

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`Crate cargo-does-not-exist isn't in the index`),
        });
      }),
    );
  });
});
