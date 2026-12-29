import {makeCrate, readCrates, readLock, readLockedVersions, setupCargoIsland, writeApp, writeFiles} from '../../../pkg-tests-core/sources/utils/cargo';

describe(`Features`, () => {
  describe(`Path crates`, () => {
    test(
      `it should install the crates that the crates reach through path dependencies outside the project`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`../shared/foo/Cargo.toml`]: makeCrate(`foo`, `[dependencies]\ncargo-no-deps = "1"\nbar = { path = "../bar" }\n[dev-dependencies]\ncargo-lines = "1"\n`),
          [`../shared/bar/Cargo.toml`]: makeCrate(`bar`),
        });

        await writeApp(path, `foo = { path = "../../../shared/foo" }`);

        const {stdout} = await run(`install`);
        expect(stdout).not.toContain(`Cargo doesn't accept`);

        // The development dependencies of the crates outside the project
        // don't count
        await expect(readCrates(path)).resolves.toEqual([
          `cargo-no-deps@cargo:1.1.0`,
        ]);

        await expect(readLockedVersions(path)).resolves.toEqual([
          `app@0.1.0`,
          `bar@0.1.0`,
          `cargo-no-deps@1.1.0`,
          `foo@0.1.0`,
        ]);

        // Cargo reads them where they are
        await expect(readLock(path)).resolves.toContain(`[[package]]\nname = "foo"\nversion = "0.1.0"\ndependencies = [\n "bar",\n "cargo-no-deps",\n]\n`);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should apply what the crates outside the project inherit from their own workspace`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`../other/Cargo.toml`]: `[workspace]\nmembers = ["libs/*"]\n[workspace.package]\nversion = "2.3.0"\n[workspace.dependencies]\ncargo-no-deps = "1"\nbar = { path = "libs/bar" }\n`,
          [`../other/libs/foo/Cargo.toml`]: `[package]\nname = "foo"\nversion.workspace = true\nedition = "2021"\n[dependencies]\ncargo-no-deps.workspace = true\nbar.workspace = true\n`,
          [`../other/libs/bar/Cargo.toml`]: makeCrate(`bar`),
        });

        await writeApp(path, `foo = { path = "../../../other/libs/foo" }`);

        const {stdout} = await run(`install`);
        expect(stdout).not.toContain(`Cargo doesn't accept`);

        await expect(readLockedVersions(path)).resolves.toEqual([
          `app@0.1.0`,
          `bar@0.1.0`,
          `cargo-no-deps@1.1.0`,
          `foo@2.3.0`,
        ]);
      }),
    );

    test(
      `it should follow the changes of the crates outside the project`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`../shared/foo/Cargo.toml`]: makeCrate(`foo`),
        });

        await writeApp(path, `foo = { path = "../../../shared/foo" }`);

        await run(`install`);

        await writeFiles(path, {
          [`../shared/foo/Cargo.toml`]: makeCrate(`foo`, `[dependencies]\ncargo-no-deps = "1"\n`),
        });

        await expect(run(`install`, `--immutable`)).rejects.toMatchObject({
          code: 1,
        });

        await run(`install`);

        await expect(readCrates(path)).resolves.toEqual([
          `cargo-no-deps@cargo:1.1.0`,
        ]);
      }),
    );

    test(
      `it should only install what the enabled features of the crates outside the project need`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`../shared/foo/Cargo.toml`]: makeCrate(`foo`, `[dependencies]\ncargo-no-deps = { version = "1", optional = true }\n[features]\nextra = ["dep:cargo-no-deps"]\n`),
        });

        await writeApp(path, `foo = { path = "../../../shared/foo" }`);

        const {stdout} = await run(`install`);
        expect(stdout).not.toContain(`Cargo doesn't accept`);

        await expect(readCrates(path)).resolves.toEqual([]);

        await writeApp(path, `foo = { path = "../../../shared/foo", features = ["extra"] }`);

        const {stdout: stdoutWithFeature} = await run(`install`);
        expect(stdoutWithFeature).not.toContain(`Cargo doesn't accept`);

        await expect(readCrates(path)).resolves.toEqual([
          `cargo-no-deps@cargo:1.1.0`,
        ]);
      }),
    );

    test(
      `it should refuse the path dependencies leading to another crate than the one they name`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeFiles(path, {
          [`../shared/foo/Cargo.toml`]: makeCrate(`not-foo`),
        });

        await writeApp(path, `foo = { path = "../../../shared/foo" }`);

        await expect(run(`install`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`it's the crate not-foo, but its dependents name it foo`),
        });
      }),
    );
  });
});
