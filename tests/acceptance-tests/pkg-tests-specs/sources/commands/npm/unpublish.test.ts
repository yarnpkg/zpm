import {Filename, ppath, xfs} from '@yarnpkg/fslib';

const {
  misc,
  tests: {RequestType, startPackageServer, startRegistryRecording, validLogins},
} = require(`pkg-tests-core`);

// Changes made through the write endpoints of the mock registry are tracked
// separately for each registry path, so tests that modify packages use their
// own registry to stay independent from each other.
async function getIsolatedRegistryEnv(name: string, login = validLogins.fooUser) {
  const registry = `${await startPackageServer()}/registry/${name}`;

  return {
    YARN_NPM_REGISTRY_SERVER: registry,
    YARN_NPM_PUBLISH_REGISTRY: registry,
    YARN_NPM_AUTH_TOKEN: login.npmAuthToken,
  };
}

// Returns the versions of the package as stored by the registry, or `null` if
// the package doesn't exist
async function getPublishedVersions(env: Record<string, string>, name: string) {
  const response = await fetch(`${env.YARN_NPM_PUBLISH_REGISTRY}/${name.replace(`/`, `%2f`)}?write=true`, {
    headers: {authorization: `Bearer ${env.YARN_NPM_AUTH_TOKEN}`},
  });

  if (response.status === 404)
    return null;

  const packument = await response.json();
  return Object.keys(packument.versions);
}

describe(`Commands`, () => {
  describe(`npm unpublish`, () => {
    test(
      `it should unpublish a version and delete its tarball`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishversion`);

        const requests = await startRegistryRecording(async () => {
          const {stdout} = await run(`npm`, `unpublish`, `no-deps-tags@1.0.0-rc.1`, {env});

          expect(stdout).toContain(`Unpublished version 1.0.0-rc.1 of package no-deps-tags`);
          expect(stdout).toContain(`Tag rc removed from package no-deps-tags`);
        });

        expect(requests).toEqual([
          {type: RequestType.PackumentGet, registry: `unpublishversion`, localName: `no-deps-tags`},
          {type: RequestType.PackumentUpdate, registry: `unpublishversion`, localName: `no-deps-tags`, rev: expect.stringMatching(/^1-/)},
          // The tarball is deleted with the revision the update gave the packument
          {type: RequestType.PackumentGet, registry: `unpublishversion`, localName: `no-deps-tags`},
          {type: RequestType.TarballDelete, registry: `unpublishversion`, localName: `no-deps-tags`, filename: `no-deps-tags-1.0.0-rc.1.tgz`, rev: expect.stringMatching(/^2-/)},
        ]);

        expect(await getPublishedVersions(env, `no-deps-tags`)).toEqual([`1.0.0`]);

        const {stdout} = await run(`npm`, `tag`, `list`, `no-deps-tags`, `--json`, {env});
        expect(misc.parseJsonStream(stdout)).toEqual([
          {descriptor: `no-deps-tags@latest`, locator: `no-deps-tags@npm:1.0.0`},
        ]);
      }),
    );

    test(
      `it should move the latest tag to the highest remaining version`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishlatest`);

        await run(`npm`, `tag`, `add`, `no-deps@2.0.0`, `beta`, {env});
        await run(`npm`, `tag`, `add`, `no-deps@1.0.0`, `legacy`, {env});

        const {stdout} = await run(`npm`, `unpublish`, `no-deps@2.0.0`, {env});

        expect(stdout).toContain(`Unpublished version 2.0.0 of package no-deps`);
        expect(stdout).toContain(`Tag beta removed from package no-deps`);
        expect(stdout).toContain(`Tag latest moved to version 1.1.0 of package no-deps`);
        expect(stdout).not.toContain(`legacy`);

        expect(await getPublishedVersions(env, `no-deps`)).toEqual([`1.0.0`, `1.0.1`, `1.1.0`]);

        const {stdout: tagsStdout} = await run(`npm`, `tag`, `list`, `no-deps`, `--json`, {env});
        expect(misc.parseJsonStream(tagsStdout)).toEqual([
          {descriptor: `no-deps@latest`, locator: `no-deps@npm:1.1.0`},
          {descriptor: `no-deps@legacy`, locator: `no-deps@npm:1.0.0`},
        ]);
      }),
    );

    test(
      `it should unpublish versions of scoped packages`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishscoped`);

        const requests = await startRegistryRecording(async () => {
          await run(`npm`, `unpublish`, `@scoped/no-deps@1.0.1`, {env});
        });

        expect(requests).toEqual([
          {type: RequestType.PackumentGet, registry: `unpublishscoped`, scope: `@scoped`, localName: `no-deps`},
          {type: RequestType.PackumentUpdate, registry: `unpublishscoped`, scope: `@scoped`, localName: `no-deps`, rev: expect.stringMatching(/^1-/)},
          {type: RequestType.PackumentGet, registry: `unpublishscoped`, scope: `@scoped`, localName: `no-deps`},
          {type: RequestType.TarballDelete, registry: `unpublishscoped`, scope: `@scoped`, localName: `no-deps`, filename: `no-deps-1.0.1.tgz`, rev: expect.stringMatching(/^2-/)},
        ]);

        expect(await getPublishedVersions(env, `@scoped/no-deps`)).toEqual([`1.0.0`, `2.0.0`]);
      }),
    );

    test(
      `it should unpublish the whole package when unpublishing its last version, but only with --force`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishlast`);

        const refusedRequests = await startRegistryRecording(async () => {
          await expect(run(`npm`, `unpublish`, `left-pad@1.0.0`, {env})).rejects.toThrow(/Refusing to unpublish version 1\.0\.0 of package left-pad, its last remaining version: .* for 24 hours\. Run with --force to do this\./);
        });

        expect(refusedRequests).toEqual([
          {type: RequestType.PackumentGet, registry: `unpublishlast`, localName: `left-pad`},
        ]);

        const requests = await startRegistryRecording(async () => {
          const {stdout} = await run(`npm`, `unpublish`, `left-pad@1.0.0`, `--force`, {env});
          expect(stdout).toContain(`Unpublished package left-pad (1 version)`);
        });

        expect(requests).toEqual([
          {type: RequestType.PackumentGet, registry: `unpublishlast`, localName: `left-pad`},
          {type: RequestType.PackageUnpublish, registry: `unpublishlast`, localName: `left-pad`, rev: expect.stringMatching(/^1-/)},
        ]);

        expect(await getPublishedVersions(env, `left-pad`)).toEqual(null);
        await expect(run(`npm`, `tag`, `list`, `left-pad`, {env})).rejects.toThrow(/Package not found/);
      }),
    );

    test(
      `it should refuse to unpublish a whole package without --force`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishrefused`);

        const requests = await startRegistryRecording(async () => {
          await expect(run(`npm`, `unpublish`, `no-deps`, {env})).rejects.toThrow(/Refusing to unpublish every version of package no-deps: .* for 24 hours\. Run with --force to do this\./);
          await expect(run(`npm`, `unpublish`, `no-deps@*`, {env})).rejects.toThrow(/Refusing to unpublish every version of package no-deps/);
        });

        expect(requests).toEqual([]);
        expect(await getPublishedVersions(env, `no-deps`)).toEqual([`1.0.0`, `1.0.1`, `1.1.0`, `2.0.0`]);
      }),
    );

    test(
      `it should unpublish a whole package with --force`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishpackage`);

        const requests = await startRegistryRecording(async () => {
          const {stdout} = await run(`npm`, `unpublish`, `no-deps`, `--force`, {env});
          expect(stdout).toContain(`Unpublished package no-deps (4 versions)`);
        });

        expect(requests).toEqual([
          {type: RequestType.PackumentGet, registry: `unpublishpackage`, localName: `no-deps`},
          {type: RequestType.PackageUnpublish, registry: `unpublishpackage`, localName: `no-deps`, rev: expect.stringMatching(/^1-/)},
        ]);

        expect(await getPublishedVersions(env, `no-deps`)).toEqual(null);
        await expect(run(`npm`, `tag`, `list`, `no-deps`, {env})).rejects.toThrow(/Package not found/);
      }),
    );

    test(
      `it should default to the version of the current workspace`,
      makeTemporaryEnv({
        name: `no-deps`,
        version: `1.0.1`,
      }, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishworkspace`);

        const {stdout} = await run(`npm`, `unpublish`, {env});
        expect(stdout).toContain(`Unpublished version 1.0.1 of package no-deps`);

        expect(await getPublishedVersions(env, `no-deps`)).toEqual([`1.0.0`, `1.1.0`, `2.0.0`]);
      }),
    );

    test(
      `it should refuse to unpublish the current workspace entirely without --force when it has no version`,
      makeTemporaryEnv({
        name: `no-deps`,
      }, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishworkspacenoversion`);

        const requests = await startRegistryRecording(async () => {
          await expect(run(`npm`, `unpublish`, {env})).rejects.toThrow(/Refusing to unpublish every version of package no-deps/);
        });

        expect(requests).toEqual([]);
      }),
    );

    test(
      `it should require the current workspace to have a name when no package is specified`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishworkspacenoname`);

        await expect(run(`npm`, `unpublish`, {env})).rejects.toThrow(/Missing 'name' field in .*package\.json/);
      }),
    );

    test(
      `it should use the publish registry of the current workspace`,
      makeTemporaryEnv({}, async ({path, run}) => {
        const registry = await startPackageServer();

        await xfs.writeJsonPromise(ppath.join(path, Filename.manifest), {
          name: `@scoped/no-deps`,
          version: `1.0.0`,
          publishConfig: {
            registry: `${registry}/registry/unpublishmanifest`,
          },
        });

        await xfs.writeJsonPromise(ppath.join(path, `.yarnrc.yml`), {
          npmPublishRegistry: `${registry}/registry/unpublishdefault`,
          sourceRules: [{
            registryFilter: `${registry}/registry/unpublishmanifest`,
            npmAuthToken: validLogins.fooUser.npmAuthToken,
          }],
        });

        const requests = await startRegistryRecording(async () => {
          await run(`npm`, `unpublish`, {
            env: {YARN_NPM_AUTH_TOKEN: `invalid-token`},
          });
        });

        expect(requests).toEqual([
          {type: RequestType.PackumentGet, registry: `unpublishmanifest`, scope: `@scoped`, localName: `no-deps`},
          {type: RequestType.PackumentUpdate, registry: `unpublishmanifest`, scope: `@scoped`, localName: `no-deps`, rev: expect.stringMatching(/^1-/)},
          {type: RequestType.PackumentGet, registry: `unpublishmanifest`, scope: `@scoped`, localName: `no-deps`},
          {type: RequestType.TarballDelete, registry: `unpublishmanifest`, scope: `@scoped`, localName: `no-deps`, filename: `no-deps-1.0.0.tgz`, rev: expect.stringMatching(/^2-/)},
        ]);
      }),
    );

    for (const [index, selector] of [`^1.0.0`, `1`, `1.x`, `=1.0.0`, `latest`].entries()) {
      test(
        `it should reject tags, ranges, and incomplete versions (${selector})`,
        makeTemporaryEnv({}, async ({run}) => {
          const env = await getIsolatedRegistryEnv(`unpublishinvalid${String.fromCharCode(97 + index)}`);

          const requests = await startRegistryRecording(async () => {
            await expect(run(`npm`, `unpublish`, `no-deps@${selector}`, {env})).rejects.toThrow(/Can only unpublish a single version, or a whole package; tags and ranges aren't supported/);
          });

          expect(requests).toEqual([]);
        }),
      );
    }

    test(
      `it should report versions that aren't published`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishmissingversion`);

        const requests = await startRegistryRecording(async () => {
          await expect(run(`npm`, `unpublish`, `no-deps@9.9.9`, {env})).rejects.toThrow(/Version 9\.9\.9 of package no-deps isn't published on the registry/);
        });

        expect(requests).toEqual([
          {type: RequestType.PackumentGet, registry: `unpublishmissingversion`, localName: `no-deps`},
        ]);
      }),
    );

    test(
      `it should report packages that don't exist`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishmissingpackage`);

        await expect(run(`npm`, `unpublish`, `does-not-exist@1.0.0`, {env})).rejects.toThrow(/Package not found/);
        await expect(run(`npm`, `unpublish`, `does-not-exist`, `--force`, {env})).rejects.toThrow(/Package not found/);
      }),
    );

    test(
      `it should support OTP`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishotp`, validLogins.otpUser);

        await expect(run(`npm`, `unpublish`, `no-deps@1.0.0`, `--otp`, `invalid_otp`, {env})).rejects.toThrow(/Invalid OTP token/);
        expect(await getPublishedVersions(env, `no-deps`)).toEqual([`1.0.0`, `1.0.1`, `1.1.0`, `2.0.0`]);

        // Both the update of the packument and the deletion of the tarball require the OTP
        const requests = await startRegistryRecording(async () => {
          const {stdout} = await run(`npm`, `unpublish`, `no-deps@1.0.0`, `--otp`, validLogins.otpUser.npmOtpToken, {env});
          expect(stdout).toContain(`Unpublished version 1.0.0 of package no-deps`);
        });

        expect(requests).toContainEqual({type: RequestType.TarballDelete, registry: `unpublishotp`, localName: `no-deps`, filename: `no-deps-1.0.0.tgz`, rev: expect.stringMatching(/^2-/)});

        const {stdout: injectedStdout} = await run(`npm`, `unpublish`, `no-deps@1.0.1`, {
          env: {...env, YARN_INJECT_NPM_2FA_TOKEN: validLogins.otpUser.npmOtpToken},
        });
        expect(injectedStdout).toContain(`Unpublished version 1.0.1 of package no-deps`);

        expect(await getPublishedVersions(env, `no-deps`)).toEqual([`1.1.0`, `2.0.0`]);
      }),
    );

    test(
      `it should require authentication`,
      makeTemporaryEnv({}, async ({run}) => {
        const requests = await startRegistryRecording(async () => {
          await expect(run(`npm`, `unpublish`, `no-deps@1.0.0`)).rejects.toThrow(/No authentication configured for request/);
          await expect(run(`npm`, `unpublish`, `no-deps`, `--force`)).rejects.toThrow(/No authentication configured for request/);
        });

        expect(requests).toEqual([]);
      }),
    );

    test(
      `it should only print what it would do with --dry-run`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishdryrun`);

        const requests = await startRegistryRecording(async () => {
          const {stdout} = await run(`npm`, `unpublish`, `no-deps@2.0.0`, `--dry-run`, {env});
          expect(stdout).toContain(`Would unpublish version 2.0.0 of package no-deps`);
          expect(stdout).toContain(`Tag latest would move to version 1.1.0 of package no-deps`);

          const {stdout: packageStdout} = await run(`npm`, `unpublish`, `no-deps`, `--force`, `--dry-run`, {env});
          expect(packageStdout).toContain(`Would unpublish package no-deps (4 versions)`);
        });

        expect(requests).toEqual([
          {type: RequestType.PackumentGet, registry: `unpublishdryrun`, localName: `no-deps`},
          {type: RequestType.PackumentGet, registry: `unpublishdryrun`, localName: `no-deps`},
        ]);

        expect(await getPublishedVersions(env, `no-deps`)).toEqual([`1.0.0`, `1.0.1`, `1.1.0`, `2.0.0`]);
      }),
    );

    test(
      `it should support --json`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`unpublishjson`);

        const {stdout} = await run(`npm`, `unpublish`, `no-deps-tags@1.0.0-rc.1`, `--json`, {env});
        expect(misc.parseJsonStream(stdout)).toEqual([{
          name: `no-deps-tags`,
          registry: expect.stringMatching(/\/registry\/unpublishjson$/),
          versions: [`1.0.0-rc.1`],
          wholePackage: false,
          distTags: {latest: `1.0.0`},
          dryRun: false,
        }]);

        const {stdout: packageStdout} = await run(`npm`, `unpublish`, `no-deps-tags`, `--force`, `--json`, {env});
        expect(misc.parseJsonStream(packageStdout)).toEqual([{
          name: `no-deps-tags`,
          registry: expect.stringMatching(/\/registry\/unpublishjson$/),
          versions: [`1.0.0`],
          wholePackage: true,
          dryRun: false,
        }]);
      }),
    );
  });
});
