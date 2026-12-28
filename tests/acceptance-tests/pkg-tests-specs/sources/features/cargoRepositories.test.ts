import {Filename, PortablePath, npath, ppath, xfs}                                                                                        from '@yarnpkg/fslib';
import {execFileSync}                                                                                                                     from 'child_process';
import {pathToFileURL}                                                                                                                    from 'url';

import {hasCargo, makeCrate, readCrates, readLock, readManifest, setupCargoIsland, VENDOR_CONFIG_PATH, VENDOR_PATH, writeApp, writeFiles} from '../../../pkg-tests-core/sources/utils/cargo';
import {testIf}                                                                                                                           from '../../../pkg-tests-core/sources/utils/tests';
import * as yarn                                                                                                                          from '../../../pkg-tests-core/sources/utils/yarn';

const WORKSPACE = {
  [`Cargo.toml`]: `[workspace]\nmembers = ["crates/*"]\n\n[workspace.package]\nversion = "1.2.3"\nedition = "2021"\n\n[workspace.dependencies]\ngit-core = { path = "crates/core" }\n`,
  [`crates/lib/Cargo.toml`]: `[package]\nname = "git-lib"\nversion.workspace = true\nedition.workspace = true\n\n[dependencies]\ngit-core.workspace = true\ncargo-no-deps = "1"\n`,
  [`crates/core/Cargo.toml`]: `[package]\nname = "git-core"\nversion = "2.0.0-beta.1"\nedition.workspace = true\n`,
  [`crates/core/src/lib.rs`]: `pub const COMMIT: u8 = 1;\n`,
};

class Repository {
  readonly url: string;

  constructor(readonly path: PortablePath) {
    this.url = pathToFileURL(npath.fromPortablePath(path)).href;
  }

  git(...args: Array<string>) {
    return execFileSync(`git`, [`-c`, `user.name=John Doe`, `-c`, `user.email=john.doe@example.org`, `-c`, `commit.gpgSign=false`, `-c`, `tag.gpgSign=false`, ...args], {
      cwd: npath.fromPortablePath(this.path),
      encoding: `utf8`,
    }).trim();
  }

  async commit(files: Record<string, string>) {
    await writeFiles(this.path, files);

    this.git(`add`, `--all`);
    this.git(`commit`, `--quiet`, `--message=Update`);

    return this.git(`rev-parse`, `HEAD`);
  }
}

async function makeRepository(files: Record<string, string> = WORKSPACE) {
  const repository = new Repository(await xfs.realpathPromise(await xfs.mktempPromise()));

  repository.git(`init`, `--quiet`, `--initial-branch=main`);

  return {repository, commit: await repository.commit(files)};
}

// The environment of the tests otherwise approves everything
const STRICT_ENV = {env: {YARN_APPROVED_SOURCES: undefined}};

async function readSources(path: PortablePath) {
  return [...(await readLock(path)).matchAll(/^name = "(.*)"\nversion = ".*"\nsource = "(git.*)"$/gm)].map(match => `${match[1]} ${match[2]}`);
}

describe(`Features`, () => {
  describe(`Crates of git repositories`, () => {
    test(
      `it should install the crates of a repository`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const {repository, commit} = await makeRepository();

        await writeApp(path, `git-lib = { git = "${repository.url}" }`);
        await run(`install`);

        await expect(readCrates(path)).resolves.toEqual([
          `cargo-no-deps@cargo:1.1.0`,
          `git-core@cargo:2.0.0-beta.1#git=${repository.url}&commit=${commit}`,
          `git-lib@cargo:1.2.3#git=${repository.url}&commit=${commit}`,
        ]);

        await expect(readLock(path)).resolves.toContain([
          `[[package]]\nname = "git-core"\nversion = "2.0.0-beta.1"\nsource = "git+${repository.url}#${commit}"\n`,
          `[[package]]\nname = "git-lib"\nversion = "1.2.3"\nsource = "git+${repository.url}#${commit}"\ndependencies = [\n "cargo-no-deps",\n "git-core",\n]\n`,
        ].join(`\n`));

        // Cargo ignores the hidden folders of the registry's one
        const vendorPath = ppath.join(path, VENDOR_PATH);
        const folder = (await xfs.readdirPromise(vendorPath)).find(name => name.startsWith(`.git-`))!;

        // What the crates inherited is written down, as they don't have
        // their workspace anymore
        const manifest = await readManifest(ppath.join(vendorPath, folder, `git-lib-1.2.3`));
        expect(manifest).toContain(`version = "1.2.3"`);
        expect(manifest).toContain(`git-core = { path = "../core" }`);
        expect(manifest).not.toContain(`workspace`);

        await expect(xfs.readFilePromise(ppath.join(vendorPath, folder, `git-core-2.0.0-beta.1/src/lib.rs`), `utf8`)).resolves.toContain(`COMMIT: u8 = 1`);
        await expect(xfs.readFilePromise(ppath.join(path, VENDOR_CONFIG_PATH), `utf8`)).resolves.toContain(`directory = "rust/vendor/${folder}"`);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should support the branches, the tags, and the commits`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const {repository, commit: first} = await makeRepository();
        repository.git(`tag`, `--annotate`, `v1`, `--message=v1`);
        repository.git(`checkout`, `--quiet`, `-b`, `feat/next`);
        const next = await repository.commit({[`crates/core/src/lib.rs`]: `pub const COMMIT: u8 = 2;\n`});
        repository.git(`checkout`, `--quiet`, `main`);
        await repository.commit({[`crates/core/src/lib.rs`]: `pub const COMMIT: u8 = 3;\n`});

        await writeApp(path, [
          `next = { git = "${repository.url}", branch = "feat/next", package = "git-core" }`,
          `tagged = { git = "${repository.url}", tag = "v1", package = "git-core" }`,
          `short = { git = "${repository.url}", rev = "${first.slice(0, 10)}", package = "git-core" }`,
          `full = { git = "${repository.url}", rev = "${first}", package = "git-core" }`,
        ].join(`\n`));

        await run(`install`);

        await expect(readSources(path)).resolves.toEqual([
          `git-core git+${repository.url}?tag=v1#${first}`,
          `git-core git+${repository.url}?branch=feat%2Fnext#${next}`,
          `git-core git+${repository.url}?rev=${first.slice(0, 10)}#${first}`,
          `git-core git+${repository.url}?rev=${first}#${first}`,
        ].sort((a, b) => {
          const rank = (source: string) => [`?tag`, `?branch`, `?rev`].findIndex(key => source.includes(key));
          return rank(a) - rank(b);
        }));

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should keep all the crates of a repository on the same commit until they're upgraded`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const {repository, commit: first} = await makeRepository();

        await writeApp(path, `git-core = { git = "${repository.url}" }`);
        await run(`install`);

        const second = await repository.commit({[`crates/core/src/lib.rs`]: `pub const COMMIT: u8 = 2;\n`});

        // Even the ones that weren't used yet
        await writeApp(path, `git-core = { git = "${repository.url}" }\ngit-lib = { git = "${repository.url}" }`);
        await run(`install`);

        await expect(readSources(path)).resolves.toEqual([
          `git-core git+${repository.url}#${first}`,
          `git-lib git+${repository.url}#${first}`,
        ]);

        const manifest = await readManifest(ppath.join(path, `crates/app`));

        await run(`up`, `git-core`, {cwd: ppath.join(path, `crates/app`)});

        await expect(readManifest(ppath.join(path, `crates/app`))).resolves.toEqual(manifest);
        await expect(readSources(path)).resolves.toEqual([
          `git-core git+${repository.url}#${second}`,
          `git-lib git+${repository.url}#${second}`,
        ]);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should recognize the different ways to write the URL of a repository`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const {repository, commit} = await makeRepository();

        await writeFiles(path, {
          [`crates/a/Cargo.toml`]: makeCrate(`a`, `[dependencies]\ngit-core = { git = "${repository.url}/" }\n`),
          [`crates/b/Cargo.toml`]: makeCrate(`b`, `[dependencies]\ngit-lib = { git = "${repository.url}" }\n`),
        });

        await run(`install`);

        await expect(readSources(path)).resolves.toEqual([
          `git-core git+${repository.url}/#${commit}`,
          `git-lib git+${repository.url}/#${commit}`,
        ]);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should tell the crates of a repository from those of the registry`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const {repository, commit} = await makeRepository({
          [`Cargo.toml`]: `[package]\nname = "cargo-no-deps"\nversion = "1.1.0"\nedition = "2021"\n`,
        });

        await writeApp(path, `cargo-no-deps = "1"\nforked = { git = "${repository.url}", package = "cargo-no-deps", version = "1" }`);
        await run(`install`);

        await expect(readCrates(path)).resolves.toEqual([
          `cargo-no-deps@cargo:1.1.0`,
          `cargo-no-deps@cargo:1.1.0#git=${repository.url}&commit=${commit}`,
        ]);

        const registry = `registry+https://github.com/rust-lang/crates.io-index`;
        await expect(readLock(path)).resolves.toContain(`dependencies = [\n "cargo-no-deps 1.1.0 (${registry})",\n "cargo-no-deps 1.1.0 (git+${repository.url})",\n]\n`);

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should follow the repositories that the crates of a repository depend on`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const {repository, commit} = await makeRepository();
        const {repository: other, commit: otherCommit} = await makeRepository({
          [`Cargo.toml`]: `[package]\nname = "other"\nversion = "1.0.0"\nedition = "2021"\n\n[dependencies]\ngit-core = { git = "${repository.url}" }\n\n[dev-dependencies]\nmissing = "1"\n`,
        });

        await writeApp(path, `other = { git = "${other.url}" }`);
        await run(`install`);

        await expect(readSources(path)).resolves.toEqual([
          `git-core git+${repository.url}#${commit}`,
          `other git+${other.url}#${otherCommit}`,
        ]);
      }),
    );

    test(
      `it should not need the repository once its crates are in the cache`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const {repository} = await makeRepository();

        await writeApp(path, `git-lib = { git = "${repository.url}" }`);
        await run(`install`);

        await xfs.removePromise(repository.path);
        await xfs.removePromise(ppath.join(path, `.yarn/ignore`));

        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should only use the repositories that the project approves`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const {repository} = await makeRepository();

        await writeApp(path, `git-lib = { git = "${repository.url}" }`);

        await expect(run(`install`, STRICT_ENV)).rejects.toMatchObject({
          stdout: expect.stringContaining(`doesn't match any of the patterns in 'approvedSources'`),
        });

        const configuration = await yarn.readConfiguration(path);

        await yarn.writeConfiguration(path, {...configuration, approvedSources: [repository.url]});
        await run(`install`, STRICT_ENV);

        // Having it in the lockfile and in the cache isn't enough
        await yarn.writeConfiguration(path, configuration);
        await xfs.removePromise(ppath.join(path, `.yarn/ignore`));

        await expect(run(`install`, STRICT_ENV)).rejects.toMatchObject({
          stdout: expect.stringContaining(`doesn't match any of the patterns in 'approvedSources'`),
        });
      }),
    );

    test(
      `it should explain why a repository can't be used`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const {repository} = await makeRepository({
          ...WORKSPACE,
          [`crates/invalid/Cargo.toml`]: `[package]\nname = "invalid"\nversion = "1.0.0"\nlicense.workspace = true\n`,
        });

        const errors = {
          [`nope = { git = "${repository.url}" }`]: `it has git-core, git-lib`,
          [`invalid = { git = "${repository.url}" }`]: `\`license\` is inherited from a workspace that doesn't set it`,
          [`git-core = { git = "${repository.url}", branch = "nope" }`]: `doesn't have the revision nope`,
          [`git-core = { git = "${repository.url}", rev = "main" }`]: `doesn't have the revision main`,
          [`git-core = { git = "${repository.url}", version = "3" }`]: `No version of git-core`,
        };

        for (const [dependency, message] of Object.entries(errors)) {
          await writeApp(path, dependency);

          await expect(run(`install`)).rejects.toMatchObject({
            stdout: expect.stringContaining(message),
          });
        }
      }),
    );

    test(
      `it should add and remove the crates of a repository`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const {repository, commit} = await makeRepository();
        repository.git(`tag`, `v1`);

        await writeApp(path, `cargo-no-deps = "1"`);

        const cwd = ppath.join(path, `crates/app`);
        const readDependencies = async () => (await readManifest(cwd)).split(`[dependencies]\n`)[1];

        await run(`add`, `git-core@git+${repository.url}`, {cwd});
        await expect(readDependencies()).resolves.toEqual(`cargo-no-deps = "1"\ngit-core = { git = "${repository.url}" }\n`);

        await run(`add`, `git-core@git+${repository.url}#head=main`, {cwd});
        await expect(readDependencies()).resolves.toEqual(`cargo-no-deps = "1"\ngit-core = { git = "${repository.url}", branch = "main" }\n`);

        // Finds out what the name stands for
        await run(`add`, `git-core@git+${repository.url}#v1`, {cwd});
        await expect(readDependencies()).resolves.toEqual(`cargo-no-deps = "1"\ngit-core = { git = "${repository.url}", tag = "v1" }\n`);

        await run(`add`, `git-core@git+${repository.url}#commit=${commit}`, {cwd});
        await expect(readDependencies()).resolves.toEqual(`cargo-no-deps = "1"\ngit-core = { git = "${repository.url}", rev = "${commit}" }\n`);

        await run(`remove`, `git-core`, {cwd});
        await expect(readDependencies()).resolves.toEqual(`cargo-no-deps = "1"\n`);

        // A repository may have several crates
        await expect(run(`add`, `git+${repository.url}`, {cwd})).rejects.toMatchObject({
          stdout: expect.stringContaining(`the crate must be named`),
        });
      }),
    );

    test(
      `it should keep the commits that Cargo locked when importing a project`,
      makeTemporaryEnv({}, async ({path, run}) => {
        const {repository, commit} = await makeRepository();
        await repository.commit({[`crates/core/src/lib.rs`]: `pub const COMMIT: u8 = 2;\n`});

        await setupCargoIsland(path);
        await writeApp(path, `git-core = { git = "${repository.url}", branch = "main" }`);

        await writeFiles(path, {
          [`Cargo.toml`]: `[workspace]\nresolver = "2"\nmembers = ["crates/app"]\n`,
          [`Cargo.lock`]: `version = 4\n\n[[package]]\nname = "app"\nversion = "0.1.0"\ndependencies = [\n "git-core",\n]\n\n[[package]]\nname = "git-core"\nversion = "2.0.0-beta.1"\nsource = "git+${repository.url}?branch=main#${commit}"\n`,
        });

        const configuration = await xfs.readFilePromise(ppath.join(path, Filename.rc), `utf8`);

        // Nothing changes until the repositories are approved, whether or
        // not Cargo locked them
        const lockPath = ppath.join(path, `Cargo.lock`);
        await xfs.renamePromise(lockPath, ppath.join(path, `Cargo.lock.bak`));

        await expect(run(`import`, `cargo`, STRICT_ENV)).rejects.toMatchObject({
          stdout: expect.stringContaining(`doesn't match any of the patterns in 'approvedSources'`),
        });

        await xfs.renamePromise(ppath.join(path, `Cargo.lock.bak`), lockPath);

        await expect(run(`import`, `cargo`, STRICT_ENV)).rejects.toMatchObject({
          stdout: expect.stringContaining(`doesn't match any of the patterns in 'approvedSources'`),
        });

        await expect(xfs.readFilePromise(ppath.join(path, Filename.rc), `utf8`)).resolves.toEqual(configuration);

        await setupCargoIsland(path);
        await run(`import`, `cargo`);

        await expect(readSources(path)).resolves.toEqual([
          `git-core git+${repository.url}?branch=main#${commit}`,
        ]);
      }),
    );

    testIf(
      () => hasCargo(),
      `it should be accepted by Cargo`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        const {repository} = await makeRepository();

        await writeApp(path, `git-lib = { git = "${repository.url}" }\ntagged = { git = "${repository.url}", branch = "main", package = "git-core" }`);
        await run(`install`);

        const metadata = JSON.parse(execFileSync(`cargo`, [`metadata`, `--format-version=1`, `--locked`, `--offline`, `--config`, npath.fromPortablePath(ppath.join(path, VENDOR_CONFIG_PATH))], {
          cwd: npath.fromPortablePath(path),
          env: {...process.env, CARGO_HOME: npath.fromPortablePath(ppath.join(path, `cargo-home`))},
          encoding: `utf8`,
        }));

        expect(metadata.packages.map((pkg: {name: string}) => pkg.name).sort()).toEqual([
          `app`,
          `cargo-no-deps`,
          `git-core`,
          `git-core`,
          `git-lib`,
        ]);
      }),
    );
  });
});
