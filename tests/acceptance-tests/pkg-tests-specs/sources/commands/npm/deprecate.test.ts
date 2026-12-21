import {ppath, xfs} from '@yarnpkg/fslib';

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

// Returns the deprecation message of each version of the package, as stored
// by the registry
async function getDeprecations(env: Record<string, string>, name: string) {
  const response = await fetch(`${env.YARN_NPM_PUBLISH_REGISTRY}/${name.replace(`/`, `%2f`)}?write=true`, {
    headers: {authorization: `Bearer ${env.YARN_NPM_AUTH_TOKEN}`},
  });

  const packument = await response.json();

  return Object.fromEntries(Object.entries<any>(packument.versions).map(([version, manifest]) => {
    return [version, manifest.deprecated ?? null];
  }));
}

describe(`Commands`, () => {
  describe(`npm deprecate`, () => {
    test(
      `it should deprecate every version of a package`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecateall`);

        const requests = await startRegistryRecording(async () => {
          const {stdout} = await run(`npm`, `deprecate`, `no-deps`, `--message`, `Use something else`, {env});

          expect(stdout).toContain(`Deprecated version 1.0.0 of package no-deps`);
          expect(stdout).toContain(`Deprecated version 1.0.1 of package no-deps`);
          expect(stdout).toContain(`Deprecated version 1.1.0 of package no-deps`);
          expect(stdout).toContain(`Deprecated version 2.0.0 of package no-deps`);
        });

        expect(requests).toEqual([
          {type: RequestType.PackumentGet, registry: `deprecateall`, localName: `no-deps`},
          // Like npm, the packument is sent back to the endpoint packages are published to
          {type: RequestType.Publish, registry: `deprecateall`, localName: `no-deps`},
        ]);

        expect(await getDeprecations(env, `no-deps`)).toEqual({
          [`1.0.0`]: `Use something else`,
          [`1.0.1`]: `Use something else`,
          [`1.1.0`]: `Use something else`,
          [`2.0.0`]: `Use something else`,
        });
      }),
    );

    test(
      `it should only deprecate the versions that match the range`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecaterange`);

        const {stdout} = await run(`npm`, `deprecate`, `no-deps@^1.0.0`, `--message`, `Upgrade to 2.x`, {env});

        expect(stdout).toContain(`Deprecated version 1.0.0 of package no-deps`);
        expect(stdout).toContain(`Deprecated version 1.0.1 of package no-deps`);
        expect(stdout).toContain(`Deprecated version 1.1.0 of package no-deps`);
        expect(stdout).not.toContain(`2.0.0`);

        expect(await getDeprecations(env, `no-deps`)).toEqual({
          [`1.0.0`]: `Upgrade to 2.x`,
          [`1.0.1`]: `Upgrade to 2.x`,
          [`1.1.0`]: `Upgrade to 2.x`,
          [`2.0.0`]: null,
        });
      }),
    );

    test(
      `it should deprecate prereleases`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecateprerelease`);

        await run(`npm`, `deprecate`, `no-deps-tags`, `--message`, `Deprecated`, {env});

        expect(await getDeprecations(env, `no-deps-tags`)).toEqual({
          [`1.0.0`]: `Deprecated`,
          [`1.0.0-rc.1`]: `Deprecated`,
        });
      }),
    );

    test(
      `it should remove deprecations when the message is empty`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecateremove`);

        await run(`npm`, `deprecate`, `no-deps@1.0.0`, `--message`, `Deprecated`, {env});

        expect(await getDeprecations(env, `no-deps`)).toEqual({
          [`1.0.0`]: `Deprecated`,
          [`1.0.1`]: null,
          [`1.1.0`]: null,
          [`2.0.0`]: null,
        });

        const {stdout} = await run(`npm`, `deprecate`, `no-deps@1.0.0`, `--message`, ``, {env});
        expect(stdout).toContain(`Removed the deprecation of version 1.0.0 of package no-deps`);

        expect(await getDeprecations(env, `no-deps`)).toEqual({
          [`1.0.0`]: null,
          [`1.0.1`]: null,
          [`1.1.0`]: null,
          [`2.0.0`]: null,
        });
      }),
    );

    test(
      `it should remove the deprecations of packages published deprecated`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecateremovepublished`);

        expect(await getDeprecations(env, `no-deps-deprecated`)).toEqual({
          [`1.0.0`]: `¯\\_(ツ)_/¯`,
        });

        await run(`npm`, `deprecate`, `no-deps-deprecated`, `--message`, ``, {env});

        expect(await getDeprecations(env, `no-deps-deprecated`)).toEqual({
          [`1.0.0`]: null,
        });
      }),
    );

    test(
      `it should accept -m as a shorthand for --message`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecateshort`);

        const {stdout} = await run(`npm`, `deprecate`, `no-deps@2.0.0`, `-m`, `Deprecated`, {env});
        expect(stdout).toContain(`Deprecated version 2.0.0 of package no-deps`);

        expect(await getDeprecations(env, `no-deps`)).toMatchObject({
          [`2.0.0`]: `Deprecated`,
        });

        const {stdout: removeStdout} = await run(`npm`, `deprecate`, `no-deps@2.0.0`, `-m`, ``, {env});
        expect(removeStdout).toContain(`Removed the deprecation of version 2.0.0 of package no-deps`);

        expect(await getDeprecations(env, `no-deps`)).toMatchObject({
          [`2.0.0`]: null,
        });
      }),
    );

    test(
      `it should require a message`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecatenomessage`);

        const requests = await startRegistryRecording(async () => {
          await expect(run(`npm`, `deprecate`, `no-deps`, {env})).rejects.toThrow(/Missing required option argument\(s\): --message/);
          await expect(run(`npm`, `deprecate`, `no-deps`, `--message`, {env})).rejects.toThrow(/don't match any known syntax/);
          // The message isn't a positional argument
          await expect(run(`npm`, `deprecate`, `no-deps`, `Deprecated`, {env})).rejects.toThrow(/don't match any known syntax/);
        });

        expect(requests).toEqual([]);

        expect(await getDeprecations(env, `no-deps`)).toEqual({
          [`1.0.0`]: null,
          [`1.0.1`]: null,
          [`1.1.0`]: null,
          [`2.0.0`]: null,
        });
      }),
    );

    test(
      `it should deprecate scoped packages`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecatescoped`);

        const requests = await startRegistryRecording(async () => {
          const {stdout} = await run(`npm`, `deprecate`, `@scoped/no-deps@1.0.1`, `--message`, `Deprecated`, {env});
          expect(stdout).toContain(`Deprecated version 1.0.1 of package @scoped/no-deps`);
        });

        expect(requests).toEqual([
          {type: RequestType.PackumentGet, registry: `deprecatescoped`, scope: `@scoped`, localName: `no-deps`},
          {type: RequestType.Publish, registry: `deprecatescoped`, scope: `@scoped`, localName: `no-deps`},
        ]);

        expect(await getDeprecations(env, `@scoped/no-deps`)).toEqual({
          [`1.0.0`]: null,
          [`1.0.1`]: `Deprecated`,
          [`2.0.0`]: null,
        });
      }),
    );

    test(
      `it should use the publish registry and credentials of the package's scope`,
      makeTemporaryEnv({}, async ({path, run}) => {
        const registry = await startPackageServer();

        await xfs.writeJsonPromise(ppath.join(path, `.yarnrc.yml`), {
          npmPublishRegistry: `${registry}/registry/deprecatedefault`,
          npmScopes: {
            scoped: {
              npmPublishRegistry: `${registry}/registry/deprecatescope`,
              npmAuthToken: validLogins.fooUser.npmAuthToken,
            },
          },
        });

        const requests = await startRegistryRecording(async () => {
          await run(`npm`, `deprecate`, `@scoped/no-deps`, `--message`, `Deprecated`, {
            env: {YARN_NPM_AUTH_TOKEN: `invalid-token`},
          });
        });

        expect(requests).toEqual([
          {type: RequestType.PackumentGet, registry: `deprecatescope`, scope: `@scoped`, localName: `no-deps`},
          {type: RequestType.Publish, registry: `deprecatescope`, scope: `@scoped`, localName: `no-deps`},
        ]);
      }),
    );

    test(
      `it should fail when the range doesn't match any version`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecatenomatch`);

        const requests = await startRegistryRecording(async () => {
          await expect(run(`npm`, `deprecate`, `no-deps@^3.0.0`, `--message`, `Deprecated`, {env})).rejects.toThrow(/No version of package no-deps matches \^3\.0\.0/);
        });

        expect(requests).toEqual([
          {type: RequestType.PackumentGet, registry: `deprecatenomatch`, localName: `no-deps`},
        ]);
      }),
    );

    test(
      `it should reject tags and invalid ranges`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecateinvalid`);

        const requests = await startRegistryRecording(async () => {
          await expect(run(`npm`, `deprecate`, `no-deps@latest`, `--message`, `Deprecated`, {env})).rejects.toThrow(/Invalid range \(latest\)/);
          await expect(run(`npm`, `deprecate`, `no-deps@npm:^1.0.0`, `--message`, `Deprecated`, {env})).rejects.toThrow(/Invalid range \(npm:\^1\.0\.0\)/);
        });

        expect(requests).toEqual([]);
      }),
    );

    test(
      `it should report packages that don't exist`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecatemissing`);

        await expect(run(`npm`, `deprecate`, `does-not-exist`, `--message`, `Deprecated`, {env})).rejects.toThrow(/Package not found/);
      }),
    );

    test(
      `it should support OTP`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecateotp`, validLogins.otpUser);

        await expect(run(`npm`, `deprecate`, `no-deps@1.0.0`, `--message`, `Deprecated`, `--otp`, `invalid_otp`, {env})).rejects.toThrow(/Invalid OTP token/);

        expect(await getDeprecations(env, `no-deps`)).toMatchObject({
          [`1.0.0`]: null,
        });

        const {stdout} = await run(`npm`, `deprecate`, `no-deps@1.0.0`, `--message`, `Deprecated`, `--otp`, validLogins.otpUser.npmOtpToken, {env});
        expect(stdout).toContain(`Deprecated version 1.0.0 of package no-deps`);

        const {stdout: injectedStdout} = await run(`npm`, `deprecate`, `no-deps@1.0.1`, `--message`, `Deprecated`, {
          env: {...env, YARN_INJECT_NPM_2FA_TOKEN: validLogins.otpUser.npmOtpToken},
        });
        expect(injectedStdout).toContain(`Deprecated version 1.0.1 of package no-deps`);

        expect(await getDeprecations(env, `no-deps`)).toEqual({
          [`1.0.0`]: `Deprecated`,
          [`1.0.1`]: `Deprecated`,
          [`1.1.0`]: null,
          [`2.0.0`]: null,
        });
      }),
    );

    test(
      `it should require authentication`,
      makeTemporaryEnv({}, async ({run}) => {
        const requests = await startRegistryRecording(async () => {
          await expect(run(`npm`, `deprecate`, `no-deps`, `--message`, `Deprecated`)).rejects.toThrow(/No authentication configured for request/);
        });

        expect(requests).toEqual([]);
      }),
    );

    test(
      `it should only print what it would do with --dry-run`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecatedryrun`);

        const requests = await startRegistryRecording(async () => {
          const {stdout} = await run(`npm`, `deprecate`, `no-deps@2.0.0`, `--message`, `Deprecated`, `--dry-run`, {env});
          expect(stdout).toContain(`Would deprecate version 2.0.0 of package no-deps`);
        });

        expect(requests).toEqual([
          {type: RequestType.PackumentGet, registry: `deprecatedryrun`, localName: `no-deps`},
        ]);

        expect(await getDeprecations(env, `no-deps`)).toMatchObject({
          [`2.0.0`]: null,
        });
      }),
    );

    test(
      `it should support --json`,
      makeTemporaryEnv({}, async ({run}) => {
        const env = await getIsolatedRegistryEnv(`deprecatejson`);

        const {stdout} = await run(`npm`, `deprecate`, `no-deps@1.x`, `--message`, `Deprecated`, `--json`, {env});

        expect(misc.parseJsonStream(stdout)).toEqual([{
          name: `no-deps`,
          registry: expect.stringMatching(/\/registry\/deprecatejson$/),
          versions: [`1.0.0`, `1.0.1`, `1.1.0`],
          message: `Deprecated`,
          dryRun: false,
        }]);
      }),
    );
  });
});
