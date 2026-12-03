import {PortablePath, ppath, xfs} from '@yarnpkg/fslib';

const {
  fs: {writeJson},
  tests: {startPackageServer},
} = require(`pkg-tests-core`);

// The fixtures, with the trust evidence the registry reports for them:
//
//   trust-downgrade    1.0.0 (trusted publisher), 1.1.0 (provenance), 1.2.0 (none)
//   trust-provenance   1.0.0 (provenance), 1.1.0 (none), 1.2.0 (trusted publisher)
//   trust-prerelease   1.0.0 (none), 2.0.0-beta.1 (trusted publisher), 1.1.0 (none), 2.0.0-beta.2 (none)
//   trust-staged       1.0.0 (staged publish), 1.1.0 (trusted publisher)
//
// Their versions were published in this order, two days apart, the last one
// four to six days ago.

type TrustDowngrade = {
  range: string;
  version: string;
  evidence: string;
  earlierVersion: string;
  earlierEvidence: string;
};

// The error reported when the trust policy is what left a request without candidate
const trustPolicyError = ({range, version, evidence, earlierVersion, earlierEvidence}: TrustDowngrade) => [
  `No candidates trusted enough for ${range}: npmTrustPolicy rejects the versions published with weaker trust evidence than an earlier version, `,
  `and the newest one that matches, ${version}, was published ${evidence}, whereas ${earlierVersion} was published ${earlierEvidence} before it. `,
  `This can be the sign of a compromised package. To install it anyway, add it to npmPreapprovedPackages.`,
].join(``);

// The metadata cache entries of a package (the cached metadata is stored as is)
const readMetadataCache = async (path: PortablePath, name: string) => {
  const cacheFolder = ppath.join(path, `.yarn/global/metadata/npm`);
  const entries: Array<string> = [];

  for (const key of await xfs.readdirPromise(cacheFolder)) {
    for (const file of await xfs.readdirPromise(ppath.join(cacheFolder, key))) {
      const content = await xfs.readFilePromise(ppath.join(cacheFolder, key, file), `latin1`);
      if (content.includes(`"name":"${name}"`)) {
        entries.push(content);
      }
    }
  }

  return entries;
};

const downgradeTo120 = (range: string) => trustPolicyError({
  range,
  version: `trust-downgrade@1.2.0`,
  evidence: `without trust evidence`,
  earlierVersion: `trust-downgrade@1.0.0`,
  earlierEvidence: `by a trusted publisher`,
});

describe(`Features`, () => {
  describe(`npmTrustPolicy`, () => {
    test(
      `it should install trust downgrades by default`,
      makeTemporaryEnv({
        dependencies: {[`trust-downgrade`]: `^1.0.0`},
      }, async ({run, source}) => {
        await run(`install`);

        await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
          name: `trust-downgrade`,
          version: `1.2.0`,
        });
      }),
    );

    test(
      `it should skip the versions published with weaker trust evidence than earlier versions`,
      makeTemporaryEnv({
        dependencies: {[`trust-downgrade`]: `^1.0.0`},
      }, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({run, source}) => {
        await run(`install`);

        await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
          name: `trust-downgrade`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it should fail to install an exact version published with weaker trust evidence than earlier versions`,
      makeTemporaryEnv({
        dependencies: {[`trust-downgrade`]: `1.2.0`},
      }, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({run}) => {
        await expect(run(`install`)).rejects.toThrowError(downgradeTo120(`npm:1.2.0`));
      }),
    );

    test(
      `it should fail to add an exact version published with weaker trust evidence than earlier versions`,
      makeTemporaryEnv({}, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({run}) => {
        await expect(run(`add`, `trust-downgrade@1.2.0`)).rejects.toThrowError(downgradeTo120(`npm:1.2.0`));
      }),
    );

    test(
      `it should consider provenance attestations weaker than trusted publishers`,
      makeTemporaryEnv({
        dependencies: {[`trust-downgrade`]: `1.1.0`},
      }, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({run}) => {
        await expect(run(`install`)).rejects.toThrowError(trustPolicyError({
          range: `npm:1.1.0`,
          version: `trust-downgrade@1.1.0`,
          evidence: `with a provenance attestation`,
          earlierVersion: `trust-downgrade@1.0.0`,
          earlierEvidence: `by a trusted publisher`,
        }));
      }),
    );

    test(
      `it should consider the lack of trust evidence weaker than provenance attestations`,
      makeTemporaryEnv({
        dependencies: {[`trust-provenance`]: `1.1.0`},
      }, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({run}) => {
        await expect(run(`install`)).rejects.toThrowError(trustPolicyError({
          range: `npm:1.1.0`,
          version: `trust-provenance@1.1.0`,
          evidence: `without trust evidence`,
          earlierVersion: `trust-provenance@1.0.0`,
          earlierEvidence: `with a provenance attestation`,
        }));
      }),
    );

    test(
      `it should consider trusted publishers weaker than staged publishes`,
      makeTemporaryEnv({
        dependencies: {[`trust-staged`]: `1.1.0`},
      }, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({run}) => {
        await expect(run(`install`)).rejects.toThrowError(trustPolicyError({
          range: `npm:1.1.0`,
          version: `trust-staged@1.1.0`,
          evidence: `by a trusted publisher`,
          earlierVersion: `trust-staged@1.0.0`,
          earlierEvidence: `through a staged publish`,
        }));
      }),
    );

    test(
      `it should install the versions published with stronger trust evidence than earlier versions`,
      makeTemporaryEnv({
        dependencies: {[`trust-provenance`]: `^1.0.0`},
      }, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({run, source}) => {
        await run(`install`);

        // 1.1.0 is a downgrade, but 1.2.0 (the newest) isn't
        await expect(source(`require('trust-provenance/package.json')`)).resolves.toMatchObject({
          name: `trust-provenance`,
          version: `1.2.0`,
        });
      }),
    );

    test(
      `it should name the newest version of a range when the trust policy rejects all of them`,
      makeTemporaryEnv({
        dependencies: {[`trust-downgrade`]: `>=1.1.0`},
      }, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({run}) => {
        await expect(run(`install`)).rejects.toThrowError(downgradeTo120(`npm:>=1.1.0`));
      }),
    );

    test(
      `it should resolve tags to the newest version that isn't a downgrade`,
      makeTemporaryEnv({
        dependencies: {[`trust-downgrade`]: `latest`},
      }, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({run, source}) => {
        await run(`install`);

        await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
          name: `trust-downgrade`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it should add the newest version that isn't a downgrade`,
      makeTemporaryEnv({}, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({run, source}) => {
        await run(`add`, `trust-downgrade`);

        await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
          name: `trust-downgrade`,
          version: `1.0.0`,
        });
      }),
    );

    test(
      `it shouldn't blame the trust policy when no version matches at all`,
      makeTemporaryEnv({
        dependencies: {[`trust-downgrade`]: `^5.0.0`},
      }, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({run}) => {
        const promise = run(`install`);

        await expect(promise).rejects.toThrowError(`No candidates found`);
        await expect(promise).rejects.not.toThrowError(`npmTrustPolicy`);
      }),
    );

    test(
      `it shouldn't affect packages without trust evidence`,
      makeTemporaryEnv({
        dependencies: {[`release-date`]: `^1.0.0`},
      }, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({run, source}) => {
        await run(`install`);

        await expect(source(`require('release-date/package.json')`)).resolves.toMatchObject({
          name: `release-date`,
          version: `1.1.1`,
        });
      }),
    );

    describe(`prereleases`, () => {
      test(
        `it should ignore the trust evidence of prereleases when installing a stable version`,
        makeTemporaryEnv({
          dependencies: {[`trust-prerelease`]: `^1.0.0`},
        }, {
          npmTrustPolicy: `no-downgrade`,
        }, async ({run, source}) => {
          await run(`install`);

          await expect(source(`require('trust-prerelease/package.json')`)).resolves.toMatchObject({
            name: `trust-prerelease`,
            version: `1.1.0`,
          });
        }),
      );

      test(
        `it should take the trust evidence of prereleases into account when installing a prerelease`,
        makeTemporaryEnv({
          dependencies: {[`trust-prerelease`]: `2.0.0-beta.2`},
        }, {
          npmTrustPolicy: `no-downgrade`,
        }, async ({run}) => {
          await expect(run(`install`)).rejects.toThrowError(trustPolicyError({
            range: `npm:2.0.0-beta.2`,
            version: `trust-prerelease@2.0.0-beta.2`,
            evidence: `without trust evidence`,
            earlierVersion: `trust-prerelease@2.0.0-beta.1`,
            earlierEvidence: `by a trusted publisher`,
          }));
        }),
      );
    });

    describe(`npmPreapprovedPackages`, () => {
      test(
        `it should let preapproved packages bypass the trust policy`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `^1.0.0`},
        }, {
          npmTrustPolicy: `no-downgrade`,
          npmPreapprovedPackages: [`trust-downgrade`],
        }, async ({run, source}) => {
          await run(`install`);

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            name: `trust-downgrade`,
            version: `1.2.0`,
          });
        }),
      );

      test(
        `it should only let the preapproved versions bypass the trust policy`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `^1.0.0`},
        }, {
          npmTrustPolicy: `no-downgrade`,
          npmPreapprovedPackages: [`trust-downgrade@1.1.0`],
        }, async ({run, source}) => {
          await run(`install`);

          // 1.2.0 is still a downgrade, but 1.1.0 is preapproved
          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            name: `trust-downgrade`,
            version: `1.1.0`,
          });
        }),
      );

      test(
        `it should still reject the versions that aren't preapproved`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `1.2.0`},
        }, {
          npmTrustPolicy: `no-downgrade`,
          npmPreapprovedPackages: [`trust-downgrade@1.1.0`],
        }, async ({run}) => {
          await expect(run(`install`)).rejects.toThrowError(downgradeTo120(`npm:1.2.0`));
        }),
      );

      test(
        `it should let packages matching a preapproved glob pattern bypass the trust policy`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `1.2.0`},
        }, {
          npmTrustPolicy: `no-downgrade`,
          npmPreapprovedPackages: [`trust-*`],
        }, async ({run, source}) => {
          await run(`install`);

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            name: `trust-downgrade`,
            version: `1.2.0`,
          });
        }),
      );

      test(
        `it should let preapproved packages bypass both the age gate and the trust policy`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `^1.0.0`},
        }, {
          npmMinimalAgeGate: `30d`,
          npmTrustPolicy: `no-downgrade`,
          npmPreapprovedPackages: [`trust-downgrade@^1.0.0`],
        }, async ({run, source}) => {
          await run(`install`);

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            name: `trust-downgrade`,
            version: `1.2.0`,
          });
        }),
      );
    });

    describe(`npmTrustPolicyIgnoreAfter`, () => {
      test(
        `it should skip the check for the versions published long enough ago`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `1.2.0`},
        }, {
          npmTrustPolicy: `no-downgrade`,
          npmTrustPolicyIgnoreAfter: `5d`,
        }, async ({run, source}) => {
          await run(`install`);

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            name: `trust-downgrade`,
            version: `1.2.0`,
          });
        }),
      );

      test(
        `it should still check the versions published more recently`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `1.2.0`},
        }, {
          npmTrustPolicy: `no-downgrade`,
          npmTrustPolicyIgnoreAfter: `7d`,
        }, async ({run}) => {
          await expect(run(`install`)).rejects.toThrowError(downgradeTo120(`npm:1.2.0`));
        }),
      );
    });

    describe(`packageRules and sourceRules`, () => {
      test(
        `package rules can enable the trust policy`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `1.2.0`},
        }, async ({path, run}) => {
          await writeJson(`${path}/.yarnrc.yml`, {
            packageRules: [{
              packageFilter: `trust-*`,
              npmTrustPolicy: `no-downgrade`,
            }],
          });

          await expect(run(`install`)).rejects.toThrowError(downgradeTo120(`npm:1.2.0`));
        }),
      );

      test(
        `package rules can disable the trust policy`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `1.2.0`},
        }, {
          npmTrustPolicy: `no-downgrade`,
        }, async ({path, run, source}) => {
          await writeJson(`${path}/.yarnrc.yml`, {
            packageRules: [{
              packageFilter: `trust-downgrade`,
              npmTrustPolicy: `off`,
            }],
          });

          await run(`install`);

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            name: `trust-downgrade`,
            version: `1.2.0`,
          });
        }),
      );

      test(
        `package rules don't affect the packages they don't match`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `1.2.0`},
        }, {
          npmTrustPolicy: `no-downgrade`,
        }, async ({path, run}) => {
          await writeJson(`${path}/.yarnrc.yml`, {
            packageRules: [{
              packageFilter: `trust-provenance`,
              npmTrustPolicy: `off`,
            }],
          });

          await expect(run(`install`)).rejects.toThrowError(downgradeTo120(`npm:1.2.0`));
        }),
      );

      test(
        `source rules can enable the trust policy`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `1.2.0`},
        }, async ({path, run}) => {
          await writeJson(`${path}/.yarnrc.yml`, {
            sourceRules: [{
              ecosystemFilter: `npm`,
              npmTrustPolicy: `no-downgrade`,
            }],
          });

          await expect(run(`install`)).rejects.toThrowError(downgradeTo120(`npm:1.2.0`));
        }),
      );

      test(
        `source rules can disable the trust policy for a registry`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `1.2.0`},
        }, {
          npmTrustPolicy: `no-downgrade`,
        }, async ({path, run, source}) => {
          const url = await startPackageServer();

          await writeJson(`${path}/.yarnrc.yml`, {
            sourceRules: [{
              registryFilter: url,
              npmTrustPolicy: `off`,
            }],
          });

          await run(`install`);

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            name: `trust-downgrade`,
            version: `1.2.0`,
          });
        }),
      );

      test(
        `source rules don't affect the other registries`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `1.2.0`},
        }, {
          npmTrustPolicy: `no-downgrade`,
        }, async ({path, run}) => {
          await writeJson(`${path}/.yarnrc.yml`, {
            sourceRules: [{
              registryFilter: `https://registry.example.org`,
              npmTrustPolicy: `off`,
            }],
          });

          await expect(run(`install`)).rejects.toThrowError(downgradeTo120(`npm:1.2.0`));
        }),
      );

      test(
        `package rules take precedence over source rules`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `1.2.0`},
        }, async ({path, run, source}) => {
          await writeJson(`${path}/.yarnrc.yml`, {
            sourceRules: [{
              ecosystemFilter: `npm`,
              npmTrustPolicy: `no-downgrade`,
            }],
            packageRules: [{
              packageFilter: `trust-downgrade`,
              npmTrustPolicy: `off`,
            }],
          });

          await run(`install`);

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            name: `trust-downgrade`,
            version: `1.2.0`,
          });
        }),
      );
    });

    describe(`npmMinimalAgeGate`, () => {
      test(
        `it should only install the versions both the age gate and the trust policy accept`,
        makeTemporaryEnv({
          dependencies: {[`trust-provenance`]: `^1.0.0`},
        }, {
          npmMinimalAgeGate: `7d`,
          npmTrustPolicy: `no-downgrade`,
        }, async ({run, source}) => {
          await run(`install`);

          // 1.2.0 is too recent, and 1.1.0 is a downgrade
          await expect(source(`require('trust-provenance/package.json')`)).resolves.toMatchObject({
            name: `trust-provenance`,
            version: `1.0.0`,
          });
        }),
      );

      test(
        `it should report the gate that rejected the newest version`,
        makeTemporaryEnv({
          dependencies: {[`trust-provenance`]: `>=1.1.0`},
        }, {
          npmMinimalAgeGate: `7d`,
          npmTrustPolicy: `no-downgrade`,
        }, async ({run}) => {
          const promise = run(`install`);

          await expect(promise).rejects.toThrowError(/No candidates old enough for npm:>=1\.1\.0: npmMinimalAgeGate requires versions to be at least 7d old, and the newest one that matches, trust-provenance@1\.2\.0, was published on/);
          await expect(promise).rejects.not.toThrowError(`npmTrustPolicy`);
        }),
      );

      test(
        `it should report the trust policy when it rejected the versions the age gate accepted`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `>=1.1.0`},
        }, {
          npmMinimalAgeGate: `5d`,
          npmTrustPolicy: `no-downgrade`,
        }, async ({run}) => {
          // 1.2.0 and 1.1.0 are old enough, but they're downgrades
          const promise = run(`install`);

          await expect(promise).rejects.toThrowError(downgradeTo120(`npm:>=1.1.0`));
          await expect(promise).rejects.not.toThrowError(`npmMinimalAgeGate`);
        }),
      );

      test(
        `it should keep applying the trust policy when --no-time-gate disables the age gate`,
        makeTemporaryEnv({}, {
          npmMinimalAgeGate: `30d`,
          npmTrustPolicy: `no-downgrade`,
        }, async ({run, source}) => {
          await run(`add`, `trust-downgrade@^1.0.0`, `--no-time-gate`);

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            name: `trust-downgrade`,
            version: `1.0.0`,
          });
        }),
      );
    });

    describe(`lockfile`, () => {
      test(
        `it should keep the versions already in the lockfile, like the age gate`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `^1.0.0`},
        }, async ({run, source}) => {
          await run(`install`);

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            version: `1.2.0`,
          });

          await run(`install`, {npmTrustPolicy: `no-downgrade`});

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            version: `1.2.0`,
          });

          // The policy applies once the dependency gets resolved again
          await run(`up`, `trust-downgrade`, {npmTrustPolicy: `no-downgrade`});

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            version: `1.0.0`,
          });
        }),
      );
    });

    describe(`metadata cache`, () => {
      test(
        `it shouldn't cache the publishers of the packages outside of the trust policy`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `^1.0.0`},
        }, async ({path, run}) => {
          await run(`install`);

          const entries = await readMetadataCache(path, `trust-downgrade`);

          expect(entries).toHaveLength(1);
          expect(entries[0]).not.toContain(`_npmUser`);

          // The provenance attestations are part of `dist`, which is always cached
          expect(entries[0]).toContain(`attestations`);
        }),
      );

      test(
        `it should only cache the trust evidence of the publishers of the packages under the trust policy`,
        makeTemporaryEnv({
          dependencies: {[`trust-downgrade`]: `^1.0.0`},
        }, {
          npmTrustPolicy: `no-downgrade`,
        }, async ({path, run}) => {
          await run(`install`);

          const entries = await readMetadataCache(path, `trust-downgrade`);

          expect(entries).toHaveLength(1);
          expect(entries[0]).toContain(`"_npmUser":{"trustedPublisher":`);
          expect(entries[0]).not.toContain(`npm-oidc-no-reply@github.com`);
          expect(entries[0]).not.toContain(`maintainer@example.org`);
        }),
      );

      test(
        `it should keep the trust evidence in the metadata cache`,
        makeTemporaryEnv({}, {
          enableGlobalCache: false,
          npmTrustPolicy: `no-downgrade`,
        }, async ({run, source}) => {
          await run(`add`, `trust-downgrade@^1.0.0`);
          await run(`remove`, `trust-downgrade`);

          // Offline, the metadata comes from the cache; without the trusted
          // publisher of 1.0.0, 1.1.0 wouldn't be a downgrade
          await run(`add`, `trust-downgrade@^1.0.0`, {
            enableNetwork: false,
            enableOfflineMode: true,
          });

          await expect(source(`require('trust-downgrade/package.json')`)).resolves.toMatchObject({
            name: `trust-downgrade`,
            version: `1.0.0`,
          });
        }),
      );
    });
  });
});
