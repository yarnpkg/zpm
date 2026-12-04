import {Filename, ppath, xfs} from '@yarnpkg/fslib';
import {tests}                from 'pkg-tests-core';

// The mock registry serves its tarballs at the usual npm path; depending on
// that url directly makes them tarball url dependencies rather than registry
// ones. In package.json files, `registry.example.org` gets replaced by the
// url of the mock registry.
const NO_DEPS_TARBALL = `https://registry.example.org/no-deps/-/no-deps-1.0.0.tgz`;

const BLOCKED_NO_DEPS_TARBALL = /no-deps@http:\/\/localhost:\d+\/no-deps\/-\/no-deps-1\.0\.0\.tgz: Request to 'http:\/\/localhost:\d+\/no-deps\/-\/no-deps-1\.0\.0\.tgz' has been blocked because it doesn't match any of the patterns in 'approvedSources'/;

// The test environment approves every source; these tests need the default
const WITH_DEFAULT_APPROVED_SOURCES = {
  env: {
    YARN_APPROVED_SOURCES: undefined,
  },
};

describe(`Protocols`, () => {
  describe(`Tarball urls`, () => {
    test(
      `it should block tarball urls by default`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: NO_DEPS_TARBALL,
        },
      }, async ({run}) => {
        const error = await run(`install`, WITH_DEFAULT_APPROVED_SOURCES).then(() => null, error => error);

        expect(error).not.toBeNull();
        expect(error.stdout).toMatch(BLOCKED_NO_DEPS_TARBALL);
        expect(error.stdout).toMatch(/To approve it, add a matching pattern \(for example 'http:\/\/localhost:\d+\/no-deps\/-\/no-deps-1\.0\.0\.tgz'\) to 'approvedSources' in your \.yarnrc\.yml, or use '\*\*' to approve all git repositories and tarball URLs\./);
      }),
    );

    test(
      `it should install tarball urls matching a pattern`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: NO_DEPS_TARBALL,
        },
      }, async ({run, source}) => {
        const registryUrl = await tests.startPackageServer();

        await run(`install`, {approvedSources: [`${registryUrl}/no-deps/-/*`]});

        await expect(source(`require('no-deps')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it should block tarball urls that don't match any pattern`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: NO_DEPS_TARBALL,
        },
      }, async ({run}) => {
        const registryUrl = await tests.startPackageServer();

        // `*` doesn't match across slashes
        await expect(run(`install`, {approvedSources: [`${registryUrl}/*`, `https://example.com/tarballs/**`]})).rejects.toThrow(BLOCKED_NO_DEPS_TARBALL);
      }),
    );

    test(
      `it should block tarball urls listed by other dependencies`,
      makeTemporaryEnv({
        dependencies: {
          [`my-pkg`]: `file:./my-pkg`,
        },
      }, async ({path, run, source}) => {
        const registryUrl = await tests.startPackageServer();

        await xfs.mkdirPromise(ppath.join(path, `my-pkg`));
        await xfs.writeFilePromise(ppath.join(path, `my-pkg`, `index.js`), `module.exports = require('no-deps');\n`);
        await xfs.writeJsonPromise(ppath.join(path, `my-pkg`, Filename.manifest), {
          name: `my-pkg`,
          version: `1.0.0`,
          dependencies: {
            [`no-deps`]: `${registryUrl}/no-deps/-/no-deps-1.0.0.tgz`,
          },
        });

        await expect(run(`install`, WITH_DEFAULT_APPROVED_SOURCES)).rejects.toThrow(BLOCKED_NO_DEPS_TARBALL);

        await run(`install`, {approvedSources: [`${registryUrl}/no-deps/**`]});

        await expect(source(`require('my-pkg')`)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it should block tarball urls locked in the lockfile and already in the cache`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: NO_DEPS_TARBALL,
        },
      }, async ({path, run}) => {
        const registryUrl = await tests.startPackageServer();

        // Approved by the test environment
        await run(`install`);

        await expect(xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`)).resolves.toContain(`no-deps@${registryUrl}/no-deps/-/no-deps-1.0.0.tgz`);

        await expect(run(`install`, WITH_DEFAULT_APPROVED_SOURCES)).rejects.toThrow(BLOCKED_NO_DEPS_TARBALL);
        await expect(run(`install`, {approvedSources: [`https://example.com/tarballs/*`]})).rejects.toThrow(BLOCKED_NO_DEPS_TARBALL);

        await run(`install`, {approvedSources: [`${registryUrl}/no-deps/-/*`]});
      }),
    );

    test(
      `it should still read the former approvedGitRepositories setting`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: NO_DEPS_TARBALL,
        },
      }, async ({path, run, source}) => {
        const registryUrl = await tests.startPackageServer();

        await run(`install`, {
          env: {
            ...WITH_DEFAULT_APPROVED_SOURCES.env,
            YARN_APPROVED_GIT_REPOSITORIES: `${registryUrl}/no-deps/-/*`,
          },
        });

        await xfs.removePromise(ppath.join(path, `.yarn`));
        await xfs.writeFilePromise(ppath.join(path, Filename.rc), `approvedGitRepositories:\n  - "${registryUrl}/no-deps/-/*"\n`);

        await run(`install`, WITH_DEFAULT_APPROVED_SOURCES);

        await expect(source(`require('no-deps')`, WITH_DEFAULT_APPROVED_SOURCES)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.0.0`,
        });

        await xfs.writeFilePromise(ppath.join(path, Filename.rc), `approvedGitRepositories:\n  - "https://example.com/tarballs/*"\n`);

        await expect(run(`install`, WITH_DEFAULT_APPROVED_SOURCES)).rejects.toThrow(BLOCKED_NO_DEPS_TARBALL);
      }),
    );

    test(
      `it shouldn't block registry packages, even when the registry stores them at unconventional urls`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
          [`unconventional-tarball`]: `^1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`, WITH_DEFAULT_APPROVED_SOURCES);

        // The lockfile records the url of the tarball as part of the npm locator
        await expect(xfs.readFilePromise(ppath.join(path, Filename.lockfile), `utf8`)).resolves.toMatch(/unconventional-tarball@npm:unconventional-tarball@1\.0\.0#http/);

        await xfs.removePromise(ppath.join(path, `.yarn`));
        await run(`install`, WITH_DEFAULT_APPROVED_SOURCES);

        await expect(source(`require('unconventional-tarball')`, WITH_DEFAULT_APPROVED_SOURCES)).resolves.toMatchObject({
          name: `unconventional-tarball`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it shouldn't block local archives and folders`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `file:./no-deps.tgz`,
          [`my-pkg`]: `file:./my-pkg`,
          [`my-portal`]: `portal:./my-portal`,
          [`my-link`]: `link:./my-link`,
        },
      }, async ({path, run, source}) => {
        await xfs.copyFilePromise(await tests.getPackageArchivePath(`no-deps`, `1.0.0`), ppath.join(path, `no-deps.tgz`));

        for (const name of [`my-pkg`, `my-portal`, `my-link`] as Array<Filename>) {
          await xfs.mkdirPromise(ppath.join(path, name));
          await xfs.writeJsonPromise(ppath.join(path, name, Filename.manifest), {name, version: `1.0.0`});
        }

        await run(`install`, WITH_DEFAULT_APPROVED_SOURCES);

        await expect(source(`require('no-deps')`, WITH_DEFAULT_APPROVED_SOURCES)).resolves.toMatchObject({
          name: `no-deps`,
          version: `1.0.0`,
        });

        await expect(source(`require('my-pkg/package.json').name`, WITH_DEFAULT_APPROVED_SOURCES)).resolves.toEqual(`my-pkg`);
      }),
    );
  });
});
