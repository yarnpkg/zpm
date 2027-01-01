import {Filename, PortablePath, npath, ppath, xfs}                                                                                                    from '@yarnpkg/fslib';
import {execFileSync}                                                                                                                                 from 'child_process';
import {tests, yarn}                                                                                                                                  from 'pkg-tests-core';

import {commitFiles, getRepositoryUrl, git, hasCargo, readCrates, readLock, readLockedVersions, readManifest, setupCargoIsland, writeApp, writeFiles} from '../../../pkg-tests-core/sources/utils/cargo';

const getRepository = (path: PortablePath) => {
  return ppath.join(ppath.dirname(path), `${ppath.basename(path)}-repository`);
};

/**
 * A workspace, whose crates depend on each other by their path and inherit
 * most of what they have.
 */
const workspaceFiles = {
  [`Cargo.toml`]: `[workspace]\nmembers = ["libs/*"]\n[workspace.package]\nversion = "2.3.0"\nedition = "2021"\n[workspace.dependencies]\ncargo-no-deps = "1"\nbar = { path = "libs/bar" }\n`,
  [`libs/foo/Cargo.toml`]: `[package]\nname = "foo"\nversion.workspace = true\nedition.workspace = true\n[dependencies]\nbar.workspace = true\n[dev-dependencies]\ncargo-lines = "1"\n`,
  [`libs/foo/src/lib.rs`]: `pub fn name() -> String { format!("foo and {}", bar::name()) }\n`,
  [`libs/bar/Cargo.toml`]: `[package]\nname = "bar"\nversion.workspace = true\nedition.workspace = true\n[features]\nextra = ["dep:cargo-no-deps"]\n[dependencies]\ncargo-no-deps = { workspace = true, optional = true }\n`,
  [`libs/bar/src/lib.rs`]: `pub fn name() -> &'static str { "bar" }\n`,
};

describe(`Features`, () => {
  describe(`Git crates`, () => {
    test(
      `it should install the crates of git repositories`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const repository = getRepository(path);
        const url = getRepositoryUrl(repository);
        const commit = await commitFiles(repository, workspaceFiles);

        await writeApp(path, `foo = { git = "${url}" }`);

        const {stdout} = await run(`install`);
        expect(stdout).not.toContain(`Cargo doesn't accept`);

        // The crates a crate has by path are from the same repository
        await expect(readCrates(path)).resolves.toEqual([
          `bar@cargo:git+${url}#commit=${commit}&version=2.3.0`,
          `foo@cargo:git+${url}#commit=${commit}&version=2.3.0`,
        ]);

        await expect(readLock(path)).resolves.toContain([
          `[[package]]\nname = "bar"\nversion = "2.3.0"\nsource = "git+${url}#${commit}"\n`,
          `[[package]]\nname = "foo"\nversion = "2.3.0"\nsource = "git+${url}#${commit}"\ndependencies = [\n "bar",\n]\n`,
        ].join(`\n`));

        // Neither the repository nor the network are needed anymore
        await xfs.removePromise(repository);

        await run(`install`, `--immutable`);
        await run(`install`, `--immutable`, {enableNetwork: false});

        // What's missing gets installed again, as does what another version
        // of Yarn installed
        const islandPath = ppath.join(path, `.yarn/ignore/cargo/rust`);
        const gitPath = ppath.join(islandPath, `git`);

        await xfs.removePromise(gitPath);
        await run(`install`);
        expect(xfs.existsSync(gitPath)).toBeTruthy();

        await xfs.removePromise(gitPath);
        await xfs.writeFilePromise(ppath.join(islandPath, `installed.json`), `{"Cargo.lock":"0"}`);
        await run(`install`);
        expect(xfs.existsSync(gitPath)).toBeTruthy();
      }),
    );

    (hasCargo() ? test : test.skip)(
      `it should let Cargo build the crates of git repositories`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const repository = getRepository(path);
        const url = getRepositoryUrl(repository);

        await commitFiles(repository, workspaceFiles);
        git(repository, `branch`, `feat/next`);

        await writeApp(path, `foo = { git = "${url}", branch = "feat/next" }`);

        await writeFiles(path, {
          [`crates/app/src/main.rs`]: `fn main() { println!("{}", foo::name()); }\n`,
        });

        await run(`install`);
        await xfs.removePromise(repository);

        // The older versions of Cargo don't read the included files
        const runCargo = () => execFileSync(`cargo`, [`run`, `--quiet`, `--locked`, `--offline`, `--config`, `.yarn/ignore/cargo/rust/config.toml`], {
          cwd: npath.fromPortablePath(path),
          encoding: `utf8`,
        });

        expect(runCargo()).toEqual(`foo and bar\n`);
      }),
      120000,
    );

    test(
      `it should use the branches, tags, and revisions of the dependencies`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const repository = getRepository(path);
        const url = getRepositoryUrl(repository);

        const makeVersion = (version: string) => commitFiles(repository, {
          [`Cargo.toml`]: `[package]\nname = "foo"\nversion = "${version}"\n`,
        });

        const first = await makeVersion(`1.0.0`);
        const second = await makeVersion(`1.1.0`);
        git(repository, `tag`, `--annotate`, `v1.1.0`, `--message`, `v1.1.0`);
        const third = await makeVersion(`1.2.0`);
        git(repository, `branch`, `feat/next`);
        const fourth = await makeVersion(`2.0.0-beta.1`);

        const cases: Array<[string, string, string, string]> = [
          [``, ``, fourth, `2.0.0-beta.1`],
          [`, branch = "feat/next"`, `?branch=feat%2Fnext`, third, `1.2.0`],
          [`, tag = "v1.1.0"`, `?tag=v1.1.0`, second, `1.1.0`],
          [`, rev = "${first}"`, `?rev=${first}`, first, `1.0.0`],
          [`, rev = "${first.slice(0, 8)}"`, `?rev=${first.slice(0, 8)}`, first, `1.0.0`],
        ];

        for (const [keys, query, commit, version] of cases) {
          await writeApp(path, `foo = { git = "${url}"${keys} }`);

          const {stdout} = await run(`install`);
          expect(stdout).not.toContain(`Cargo doesn't accept`);

          await expect(readCrates(path)).resolves.toEqual([
            `foo@cargo:git+${url}${query}#commit=${commit}&version=${version}`,
          ]);

          await expect(readLock(path)).resolves.toContain(`source = "git+${url}${query}#${commit}"`);
        }
      }),
    );

    test(
      `it should keep the commits of the lockfile until they're upgraded`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const repository = getRepository(path);
        const url = getRepositoryUrl(repository);
        const first = await commitFiles(repository, workspaceFiles);

        await writeApp(path, `bar = { git = "${url}" }`);
        await run(`install`);

        const second = await commitFiles(repository, {
          [`README.md`]: `Changed`,
        });

        // Another crate of the repository comes from the commit it's on
        await writeApp(path, `bar = { git = "${url}", features = ["extra"] }\nfoo = { git = "${url}" }`);
        await run(`install`);

        await expect(readCrates(path)).resolves.toEqual([
          `bar@cargo:git+${url}#commit=${first}&version=2.3.0`,
          `cargo-no-deps@cargo:1.1.0`,
          `foo@cargo:git+${url}#commit=${first}&version=2.3.0`,
        ]);

        await run(`install`, `--refresh-lockfile`);
        await expect(readLock(path)).resolves.toContain(`#${first}`);

        // They all have the same one
        await run(`up`, `-R`, `-e`, `rs`, `foo`);

        await expect(readCrates(path)).resolves.toEqual([
          `bar@cargo:git+${url}#commit=${second}&version=2.3.0`,
          `cargo-no-deps@cargo:1.1.0`,
          `foo@cargo:git+${url}#commit=${second}&version=2.3.0`,
        ]);

        const {stdout} = await run(`install`, `--immutable`);
        expect(stdout).not.toContain(`Cargo doesn't accept`);
      }),
    );

    test(
      `it should tell apart the crates of the registry and those of the repositories`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const repository = getRepository(path);
        const url = getRepositoryUrl(repository);

        const commit = await commitFiles(repository, {
          [`Cargo.toml`]: `[package]\nname = "cargo-no-deps"\nversion = "1.1.0"\n`,
        });

        await writeApp(path, `cargo-no-deps = "1"\nforked = { package = "cargo-no-deps", git = "${url}", version = "1" }`);

        const {stdout} = await run(`install`);
        expect(stdout).not.toContain(`Cargo doesn't accept`);

        await expect(readCrates(path)).resolves.toEqual([
          `cargo-no-deps@cargo:1.1.0`,
          `cargo-no-deps@cargo:git+${url}#commit=${commit}&version=1.1.0`,
        ]);

        await expect(readLock(path)).resolves.toContain(`dependencies = [\n "cargo-no-deps 1.1.0 (registry+https://github.com/rust-lang/crates.io-index)",\n "cargo-no-deps 1.1.0 (git+${url})",\n]`);
      }),
    );

    test(
      `it should report the crates that the repositories don't have`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const repository = getRepository(path);
        const url = getRepositoryUrl(repository);

        await commitFiles(repository, {
          [`Cargo.toml`]: `[package]\nname = "foo"\nversion = "1.0.0"\n`,
        });

        const cases: Array<[string, string]> = [
          [`missing = { git = "${url}" }`, `doesn't have a crate named missing`],
          [`foo = { git = "${url}", version = "2" }`, `foo`],
          [`foo = { git = "${url}", branch = "missing" }`, `Invalid Git branch (missing)`],
          [`foo = { git = "git@example.org:foo" }`, `Invalid git repository for a crate`],
        ];

        for (const [dependency, message] of cases) {
          await writeApp(path, dependency);

          await expect(run(`install`)).rejects.toMatchObject({
            code: 1,
            stdout: expect.stringContaining(message),
          });
        }
      }),
    );

    test(
      `it should add the crates of git repositories`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const repository = getRepository(path);
        const url = getRepositoryUrl(repository);
        const commit = await commitFiles(repository, workspaceFiles);

        git(repository, `tag`, `v1`);
        git(repository, `branch`, `feat/next`);

        await writeApp(path, `cargo-no-deps = "1"`);

        const cwd = ppath.join(path, `crates/app`);
        const readDependencies = async () => (await readManifest(cwd)).split(`[dependencies]\n`)[1];

        const cases: Array<[string, string]> = [
          [`bar@git+${url}`, `{ git = "${url}" }`],
          [`bar@git+${url}#head=feat/next`, `{ git = "${url}", branch = "feat/next" }`],
          [`bar@git+${url}#commit=${commit}`, `{ git = "${url}", rev = "${commit}" }`],
          // Finds out what the names stand for
          [`bar@git+${url}#v1`, `{ git = "${url}", tag = "v1" }`],
          [`bar@git+${url}#feat/next`, `{ git = "${url}", branch = "feat/next" }`],
          [`cargo:bar@git+${url}?tag=v1#version=2&features=extra`, `{ git = "${url}", tag = "v1", version = "2", features = ["extra"] }`],
        ];

        for (const [descriptor, expected] of cases) {
          await run(`add`, descriptor, {cwd});
          await expect(readDependencies()).resolves.toEqual(`bar = ${expected}\ncargo-no-deps = "1"\n`);
          await expect(readLock(path)).resolves.toContain(`#${commit}"`);

          await run(`remove`, `bar`, {cwd});
          await expect(readDependencies()).resolves.toEqual(`cargo-no-deps = "1"\n`);
        }

        // Restored once the install fails
        await expect(run(`add`, `missing@git+${url}`, {cwd})).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`doesn't have a crate named missing`),
        });

        await expect(readDependencies()).resolves.toEqual(`cargo-no-deps = "1"\n`);
      }),
    );

    test(
      `it should install the submodules of the repositories`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const repository = getRepository(path);
        const url = getRepositoryUrl(repository);

        const nativePath = `${repository}-native` as PortablePath;
        const nestedPath = `${repository}-nested` as PortablePath;

        await commitFiles(nestedPath, {[`nested.c`]: `// Nested\n`});
        await commitFiles(nativePath, {
          [`native.c`]: `// Native\n`,
          [`bindings/Cargo.toml`]: `[package]\nname = "bindings"\nversion = "3.0.0"\n`,
        });

        const addSubmodule = (parent: PortablePath, url: string, folder: string) => {
          git(parent, `-c`, `protocol.file.allow=always`, `submodule`, `--quiet`, `add`, url, folder);
          git(parent, `commit`, `--quiet`, `--message`, `Add ${folder}`);
        };

        // Their URLs can be relative to the one of their repository
        addSubmodule(nativePath, getRepositoryUrl(nestedPath), `deps/nested`);

        await commitFiles(repository, {
          [`foo-sys/Cargo.toml`]: `[package]\nname = "foo-sys"\nversion = "1.0.0"\n[dependencies]\nbindings = { path = "native/bindings" }\n`,
        });

        git(repository, `remote`, `add`, `origin`, url);
        addSubmodule(repository, `../${ppath.basename(nativePath)}`, `foo-sys/native`);

        const commit = git(repository, `rev-parse`, `HEAD`);

        // Only the commits that the repositories had count
        await commitFiles(nativePath, {[`native.c`]: `// Changed\n`});

        await writeApp(path, `foo-sys = { git = "${url}" }`);

        await expect(run(`install`, {approvedSources: [url]})).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`Request to '${getRepositoryUrl(nativePath)}' has been blocked because it doesn't match any of the patterns in 'approvedSources'`),
        });

        await run(`install`);

        await expect(readCrates(path)).resolves.toEqual([
          `bindings@cargo:git+${url}#commit=${commit}&version=3.0.0`,
          `foo-sys@cargo:git+${url}#commit=${commit}&version=1.0.0`,
        ]);

        const gitPath = ppath.join(path, `.yarn/ignore/cargo/rust/git`);
        const sourceNames = await xfs.readdirPromise(gitPath);
        const cratePath = ppath.join(gitPath, sourceNames[0]!, `foo-sys-1.0.0-${commit.slice(0, 12)}` as Filename);

        await expect(xfs.readFilePromise(ppath.join(cratePath, `native/native.c`), `utf8`)).resolves.toEqual(`// Native\n`);
        await expect(xfs.readFilePromise(ppath.join(cratePath, `native/deps/nested/nested.c`), `utf8`)).resolves.toEqual(`// Nested\n`);

        await run(`install`, `--immutable`, `--check-cache`);
      }),
    );

    test(
      `it should only use the approved repositories`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const repository = getRepository(path);
        const url = getRepositoryUrl(repository);

        await commitFiles(repository, {
          [`Cargo.toml`]: `[package]\nname = "foo"\nversion = "1.0.0"\n`,
        });

        await writeApp(path, `foo = { git = "${url}" }`);

        const refused = {
          code: 1,
          stdout: expect.stringContaining(`Request to '${url}' has been blocked because it doesn't match any of the patterns in 'approvedSources'`),
        };

        await expect(run(`install`, {approvedSources: [`https://github.com/yarnpkg/*`]})).rejects.toMatchObject(refused);
        await run(`install`);

        // Even when it's already in the lockfile and in the cache
        await expect(run(`install`, {approvedSources: [`https://github.com/yarnpkg/*`]})).rejects.toMatchObject(refused);
      }),
    );

    test(
      `it should import the commits of the Cargo.lock`,
      makeTemporaryEnv({
        name: `root`,
      }, async ({path, run}) => {
        await yarn.writeConfiguration(path, {
          cargoRegistryServer: `${await tests.startPackageServer()}/cargo/`,
        });

        const repository = getRepository(path);
        const url = getRepositoryUrl(repository);
        const first = await commitFiles(repository, workspaceFiles);

        git(repository, `branch`, `feat/next`);
        git(repository, `checkout`, `--quiet`, `feat/next`);
        await commitFiles(repository, {[`README.md`]: `Changed`});

        await writeApp(path, `foo = { git = "${url}", branch = "feat/next" }`);

        // The older format doesn't encode the branches
        await writeFiles(path, {
          [`Cargo.toml`]: `[workspace]\nmembers = ["crates/*"]\n`,
          [`Cargo.lock`]: [
            `version = 3\n`,
            `[[package]]\nname = "app"\nversion = "0.1.0"\ndependencies = [\n "foo",\n]\n`,
            `[[package]]\nname = "bar"\nversion = "2.3.0"\nsource = "git+${url}?branch=feat/next#${first}"\n`,
            `[[package]]\nname = "foo"\nversion = "2.3.0"\nsource = "git+${url}?branch=feat/next#${first}"\ndependencies = [\n "bar",\n]\n`,
          ].join(`\n`),
        });

        await run(`import`, `cargo`);

        await expect(readCrates(path)).resolves.toEqual([
          `bar@cargo:git+${url}?branch=feat%2Fnext#commit=${first}&version=2.3.0`,
          `foo@cargo:git+${url}?branch=feat%2Fnext#commit=${first}&version=2.3.0`,
        ]);

        await expect(readLockedVersions(path)).resolves.toEqual([`app@0.1.0`, `bar@2.3.0`, `foo@2.3.0`]);
        await expect(xfs.existsPromise(ppath.join(path, Filename.lockfile))).resolves.toBeTruthy();
      }),
    );

    test(
      `it should leave the project as it is when the crates can't be imported`,
      makeTemporaryEnv({
        name: `root`,
      }, async ({path, run}) => {
        const repository = getRepository(path);
        const url = getRepositoryUrl(repository);
        await commitFiles(repository, workspaceFiles);

        await writeApp(path, `foo = { git = "${url}" }`);

        const configuration = `# Ours\ncargoRegistryServer: ${await tests.startPackageServer()}/cargo/\n\n# Theirs\nenableTelemetry: false\n`;
        const rcPath = ppath.join(path, Filename.rc);

        await writeFiles(path, {
          [`Cargo.toml`]: `[workspace]\nmembers = ["crates/*"]\n`,
          [Filename.rc]: configuration,
        });

        await expect(run(`import`, `cargo`, {approvedSources: [`https://github.com/yarnpkg/*`]})).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`approvedSources`),
        });

        await expect(xfs.readFilePromise(rcPath, `utf8`)).resolves.toEqual(configuration);
        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.not.toHaveProperty(`workspaces`);

        // What's added to the configuration leaves the rest of it alone
        await run(`import`, `cargo`);
        await expect(xfs.readFilePromise(rcPath, `utf8`)).resolves.toContain(configuration);
      }),
    );
  });
});
