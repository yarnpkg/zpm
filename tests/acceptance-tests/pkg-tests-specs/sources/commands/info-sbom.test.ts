import {PortablePath, ppath, xfs} from '@yarnpkg/fslib';
import {createHash}               from 'crypto';
import {tests, yarn}              from 'pkg-tests-core';

const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

const SPDX_ID_PATTERN = /^SPDXRef-[A-Za-z0-9.-]+$/;

// A project with a production dependency (which itself has a scoped
// dependency), a production dependency with a non-SPDX license, and a
// development dependency
const SAMPLE_PROJECT = {
  name: `my-app`,
  version: `1.0.0`,
  license: `MIT`,
  dependencies: {
    [`sbom-licensed`]: `1.0.0`,
    [`sbom-custom-license`]: `1.0.0`,
  },
  devDependencies: {
    [`no-deps`]: `1.0.0`,
  },
};

async function writeWorkspace(path: PortablePath, name: string, manifest: Record<string, any>) {
  await xfs.mkdirpPromise(ppath.join(path, `packages/${name}` as PortablePath));
  await xfs.writeJsonPromise(ppath.join(path, `packages/${name}/package.json` as PortablePath), {name, ...manifest});
}

async function setupMonorepo(path: PortablePath) {
  await writeWorkspace(path, `a`, {
    version: `1.0.0`,
    dependencies: {
      [`b`]: `workspace:*`,
      [`no-deps`]: `1.0.0`,
    },
  });

  await writeWorkspace(path, `b`, {
    version: `2.0.0`,
    dependencies: {
      [`@scoped/no-deps`]: `1.0.0`,
    },
  });

  await writeWorkspace(path, `c`, {
    private: true,
    dependencies: {
      [`no-deps`]: `2.0.0`,
    },
  });
}

function dependsOn(sbom: any, ref: string) {
  return sbom.dependencies.find((dependency: any) => dependency.ref === ref)?.dependsOn;
}

function spdxPackage(sbom: any, name: string) {
  const packages = sbom.packages.filter((pkg: any) => pkg.name === name);
  expect(packages).toHaveLength(1);

  return packages[0];
}

function spdxRelationships(sbom: any) {
  const names = new Map(sbom.packages.map((pkg: any) => [pkg.SPDXID, pkg.versionInfo ? `${pkg.name}@${pkg.versionInfo}` : pkg.name]));
  names.set(`SPDXRef-DOCUMENT`, `DOCUMENT`);

  return sbom.relationships.map((relationship: any) => {
    return `${names.get(relationship.spdxElementId)} ${relationship.relationshipType} ${names.get(relationship.relatedSpdxElement)}`;
  });
}

describe(`Commands`, () => {
  describe(`info --sbom`, () => {
    test(
      `it should print a CycloneDX SBOM by default`,
      makeTemporaryEnv(SAMPLE_PROJECT, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`info`, `--sbom`);
        const sbom = JSON.parse(stdout);

        expect(sbom).toMatchObject({
          bomFormat: `CycloneDX`,
          specVersion: `1.6`,
          version: 1,
          metadata: {
            tools: {
              components: [{type: `application`, name: `yarn`, version: expect.any(String)}],
            },
          },
        });

        expect(sbom.serialNumber).toMatch(/^urn:uuid:/);
        expect(sbom.serialNumber.slice(`urn:uuid:`.length)).toMatch(UUID_PATTERN);
        expect(sbom.metadata.timestamp).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/);

        expect(sbom.metadata.component).toEqual({
          [`type`]: `application`,
          [`bom-ref`]: `my-app@workspace:my-app`,
          [`name`]: `my-app`,
          [`version`]: `1.0.0`,
          [`licenses`]: [{license: {id: `MIT`}}],
          [`purl`]: `pkg:npm/my-app@1.0.0`,
        });

        expect(sbom.components).toEqual([{
          [`type`]: `library`,
          [`bom-ref`]: `@scoped/sbom-dual-licensed@npm:1.0.0`,
          [`group`]: `@scoped`,
          [`name`]: `sbom-dual-licensed`,
          [`version`]: `1.0.0`,
          [`scope`]: `required`,
          [`licenses`]: [{expression: `(MIT OR Apache-2.0)`}],
          [`purl`]: `pkg:npm/%40scoped/sbom-dual-licensed@1.0.0`,
          [`externalReferences`]: [
            {type: `distribution`, url: expect.stringMatching(/\/@scoped\/sbom-dual-licensed\/-\/sbom-dual-licensed-1\.0\.0\.tgz$/)},
            {type: `vcs`, url: `git+https://github.com/example/sbom-dual-licensed.git`},
          ],
        }, {
          [`type`]: `library`,
          [`bom-ref`]: `no-deps@npm:1.0.0`,
          [`name`]: `no-deps`,
          [`version`]: `1.0.0`,
          [`scope`]: `excluded`,
          [`purl`]: `pkg:npm/no-deps@1.0.0`,
          [`externalReferences`]: [
            {type: `distribution`, url: expect.stringMatching(/\/no-deps\/-\/no-deps-1\.0\.0\.tgz$/)},
          ],
        }, {
          [`type`]: `library`,
          [`bom-ref`]: `sbom-custom-license@npm:1.0.0`,
          [`name`]: `sbom-custom-license`,
          [`version`]: `1.0.0`,
          [`scope`]: `required`,
          [`licenses`]: [{license: {name: `SEE LICENSE IN LICENSE.md`}}],
          [`purl`]: `pkg:npm/sbom-custom-license@1.0.0`,
          [`externalReferences`]: [
            {type: `distribution`, url: expect.stringMatching(/\/sbom-custom-license\/-\/sbom-custom-license-1\.0\.0\.tgz$/)},
          ],
        }, {
          [`type`]: `library`,
          [`bom-ref`]: `sbom-licensed@npm:1.0.0`,
          [`name`]: `sbom-licensed`,
          [`version`]: `1.0.0`,
          [`description`]: `A package with the metadata an SBOM reports`,
          [`scope`]: `required`,
          [`licenses`]: [{license: {id: `MIT`}}],
          [`purl`]: `pkg:npm/sbom-licensed@1.0.0`,
          [`externalReferences`]: [
            {type: `website`, url: `https://example.org/sbom-licensed`},
            {type: `distribution`, url: expect.stringMatching(/\/sbom-licensed\/-\/sbom-licensed-1\.0\.0\.tgz$/)},
            {type: `vcs`, url: `git+https://github.com/example/sbom-licensed.git`},
            {type: `issue-tracker`, url: `https://github.com/example/sbom-licensed/issues`},
          ],
        }]);

        // Components without dependencies are listed too, without any
        expect(sbom.dependencies).toEqual([
          {ref: `@scoped/sbom-dual-licensed@npm:1.0.0`},
          {ref: `my-app@workspace:my-app`, dependsOn: [`no-deps@npm:1.0.0`, `sbom-custom-license@npm:1.0.0`, `sbom-licensed@npm:1.0.0`]},
          {ref: `no-deps@npm:1.0.0`},
          {ref: `sbom-custom-license@npm:1.0.0`},
          {ref: `sbom-licensed@npm:1.0.0`, dependsOn: [`@scoped/sbom-dual-licensed@npm:1.0.0`]},
        ]);
      }),
    );

    test(
      `it should print an SPDX SBOM with --format=spdx`,
      makeTemporaryEnv(SAMPLE_PROJECT, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`info`, `--sbom`, `--format=spdx`);
        const sbom = JSON.parse(stdout);

        expect(sbom).toMatchObject({
          spdxVersion: `SPDX-2.3`,
          dataLicense: `CC0-1.0`,
          SPDXID: `SPDXRef-DOCUMENT`,
          name: `my-app@1.0.0`,
          creationInfo: {
            creators: [expect.stringMatching(/^Tool: yarn-/)],
          },
        });

        expect(sbom.documentNamespace).toMatch(/^https:\/\/spdx\.org\/spdxdocs\/my-app-1\.0\.0-/);
        expect(sbom.documentNamespace.slice(-36)).toMatch(UUID_PATTERN);
        expect(sbom.creationInfo.created).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/);

        const ids = sbom.packages.map((pkg: any) => pkg.SPDXID);
        expect(new Set(ids).size).toEqual(ids.length);

        for (const id of ids)
          expect(id).toMatch(SPDX_ID_PATTERN);

        const root = spdxPackage(sbom, `my-app`);
        expect(sbom.documentDescribes).toEqual([root.SPDXID]);

        expect(root).toMatchObject({
          versionInfo: `1.0.0`,
          primaryPackagePurpose: `APPLICATION`,
          licenseDeclared: `MIT`,
        });

        expect(spdxPackage(sbom, `sbom-licensed`)).toEqual({
          name: `sbom-licensed`,
          SPDXID: expect.stringMatching(/^SPDXRef-Package-sbom-licensed-1\.0\.0-/),
          versionInfo: `1.0.0`,
          primaryPackagePurpose: `LIBRARY`,
          downloadLocation: expect.stringMatching(/\/sbom-licensed\/-\/sbom-licensed-1\.0\.0\.tgz$/),
          filesAnalyzed: false,
          homepage: `https://example.org/sbom-licensed`,
          description: `A package with the metadata an SBOM reports`,
          licenseConcluded: `NOASSERTION`,
          licenseDeclared: `MIT`,
          copyrightText: `NOASSERTION`,
          externalRefs: [{
            referenceCategory: `PACKAGE-MANAGER`,
            referenceType: `purl`,
            referenceLocator: `pkg:npm/sbom-licensed@1.0.0`,
          }],
        });

        expect(spdxPackage(sbom, `@scoped/sbom-dual-licensed`)).toMatchObject({
          SPDXID: expect.stringMatching(/^SPDXRef-Package-scoped-sbom-dual-licensed-1\.0\.0-/),
          licenseDeclared: `(MIT OR Apache-2.0)`,
          externalRefs: [{referenceLocator: `pkg:npm/%40scoped/sbom-dual-licensed@1.0.0`}],
        });

        expect(spdxPackage(sbom, `sbom-custom-license`)).toMatchObject({
          licenseDeclared: `LicenseRef-SEE-LICENSE-IN-LICENSE.md`,
        });

        expect(spdxPackage(sbom, `no-deps`)).toMatchObject({
          licenseDeclared: `NOASSERTION`,
        });

        expect(sbom.hasExtractedLicensingInfos).toEqual([{
          licenseId: `LicenseRef-SEE-LICENSE-IN-LICENSE.md`,
          name: `SEE LICENSE IN LICENSE.md`,
          extractedText: `SEE LICENSE IN LICENSE.md`,
        }]);

        expect(spdxRelationships(sbom)).toEqual([
          `DOCUMENT DESCRIBES my-app@1.0.0`,
          `no-deps@1.0.0 DEV_DEPENDENCY_OF my-app@1.0.0`,
          `my-app@1.0.0 DEPENDS_ON sbom-custom-license@1.0.0`,
          `my-app@1.0.0 DEPENDS_ON sbom-licensed@1.0.0`,
          `sbom-licensed@1.0.0 DEPENDS_ON @scoped/sbom-dual-licensed@1.0.0`,
        ]);
      }),
    );

    test(
      `it should list each package once, along with the dependencies of all its virtual instances`,
      makeTemporaryEnv({
        name: `my-app`,
        dependencies: {
          [`provides-peer-deps-1-0-0`]: `1.0.0`,
          [`provides-peer-deps-2-0-0`]: `1.0.0`,
        },
      }, async ({path, run, source}) => {
        await run(`install`);

        const {stdout} = await run(`info`, `--sbom`);
        const sbom = JSON.parse(stdout);

        expect(sbom.components.map((component: any) => component[`bom-ref`])).toEqual([
          `no-deps@npm:1.0.0`,
          `no-deps@npm:2.0.0`,
          `peer-deps@npm:1.0.0`,
          `provides-peer-deps-1-0-0@npm:1.0.0`,
          `provides-peer-deps-2-0-0@npm:1.0.0`,
        ]);

        expect(dependsOn(sbom, `peer-deps@npm:1.0.0`)).toEqual([
          `no-deps@npm:1.0.0`,
          `no-deps@npm:2.0.0`,
        ]);

        expect(dependsOn(sbom, `provides-peer-deps-2-0-0@npm:1.0.0`)).toEqual([
          `no-deps@npm:2.0.0`,
          `peer-deps@npm:1.0.0`,
        ]);

        // The workspace has no version, and can't get a purl
        expect(sbom.metadata.component).toEqual({
          [`type`]: `application`,
          [`bom-ref`]: `my-app@workspace:my-app`,
          [`name`]: `my-app`,
        });
      }),
    );

    test(
      `it should describe the active workspace and its dependencies`,
      makeTemporaryEnv({
        name: `root`,
        private: true,
        workspaces: [`packages/*`],
      }, async ({path, run, source}) => {
        await setupMonorepo(path);
        await run(`install`);

        const {stdout} = await run(`info`, `--sbom`, {cwd: ppath.join(path, `packages/a`)});
        const sbom = JSON.parse(stdout);

        expect(sbom.metadata.component).toMatchObject({
          [`bom-ref`]: `a@workspace:a`,
          [`purl`]: `pkg:npm/a@1.0.0`,
        });

        expect(sbom.components).toEqual([
          expect.objectContaining({[`bom-ref`]: `@scoped/no-deps@npm:1.0.0`, group: `@scoped`, name: `no-deps`, purl: `pkg:npm/%40scoped/no-deps@1.0.0`}),
          expect.objectContaining({[`bom-ref`]: `b@workspace:b`, type: `library`, version: `2.0.0`, purl: `pkg:npm/b@2.0.0`}),
          expect.objectContaining({[`bom-ref`]: `no-deps@npm:1.0.0`}),
        ]);

        expect(dependsOn(sbom, `a@workspace:a`)).toEqual([`b@workspace:b`, `no-deps@npm:1.0.0`]);
        expect(dependsOn(sbom, `b@workspace:b`)).toEqual([`@scoped/no-deps@npm:1.0.0`]);
      }),
    );

    test(
      `it should describe every workspace with -A,--all`,
      makeTemporaryEnv({
        name: `root`,
        private: true,
        workspaces: [`packages/*`],
      }, async ({path, run, source}) => {
        await setupMonorepo(path);
        await run(`install`);

        const {stdout} = await run(`info`, `--sbom`, `--all`, {cwd: ppath.join(path, `packages/a`)});
        const sbom = JSON.parse(stdout);

        // The root workspace is private, and thus has no purl
        expect(sbom.metadata.component).toEqual({
          [`type`]: `application`,
          [`bom-ref`]: `root@workspace:root`,
          [`name`]: `root`,
        });

        expect(sbom.components.map((component: any) => component[`bom-ref`])).toEqual([
          `@scoped/no-deps@npm:1.0.0`,
          `a@workspace:a`,
          `b@workspace:b`,
          `c@workspace:c`,
          `no-deps@npm:1.0.0`,
          `no-deps@npm:2.0.0`,
        ]);

        expect(dependsOn(sbom, `root@workspace:root`)).toEqual([`a@workspace:a`, `b@workspace:b`, `c@workspace:c`]);
        expect(dependsOn(sbom, `c@workspace:c`)).toEqual([`no-deps@npm:2.0.0`]);

        const {stdout: spdxStdout} = await run(`info`, `--sbom`, `--all`, `--format=spdx`);
        const spdx = JSON.parse(spdxStdout);

        expect(spdx.name).toEqual(`root`);
        expect(spdx.packages.map((pkg: any) => pkg.name).sort()).toEqual([`@scoped/no-deps`, `a`, `b`, `c`, `no-deps`, `no-deps`, `root`]);
        expect(spdxRelationships(spdx)).toContain(`c DEPENDS_ON no-deps@2.0.0`);
      }),
    );

    test(
      `it should report the hash and metadata of PyPI packages`,
      makeTemporaryEnv({
        name: `my-app`,
        dependencies: {
          [`pypi-sbom-licensed`]: `pypi:1.0.0`,
        },
      }, async ({path, run, source}) => {
        const registryUrl = await tests.startPackageServer();

        await yarn.writeConfiguration(path, {
          pypiRegistryServer: `${registryUrl}/simple/`,
        });

        await run(`install`);

        const wheelResponse = await fetch(`${registryUrl}/repositories/pypi/pypi_sbom_licensed-1.0.0-py3-none-any.whl`);
        const wheelHash = createHash(`sha256`).update(Buffer.from(await wheelResponse.arrayBuffer())).digest(`hex`);

        const {stdout} = await run(`info`, `--sbom`);
        const sbom = JSON.parse(stdout);

        expect(sbom.components).toEqual([{
          [`type`]: `library`,
          [`bom-ref`]: `pypi-sbom-licensed@pypi:1.0.0`,
          [`name`]: `pypi-sbom-licensed`,
          [`version`]: `1.0.0`,
          [`description`]: `A PyPI package with the metadata an SBOM reports`,
          [`scope`]: `required`,
          [`hashes`]: [{alg: `SHA-256`, content: wheelHash}],
          [`licenses`]: [{license: {id: `BSD-3-Clause`}}],
          [`purl`]: `pkg:pypi/pypi-sbom-licensed@1.0.0`,
          [`externalReferences`]: [
            {type: `website`, url: `https://example.org/pypi-sbom-licensed`},
          ],
        }]);

        const {stdout: spdxStdout} = await run(`info`, `--sbom`, `--format=spdx`);
        const spdx = JSON.parse(spdxStdout);

        expect(spdxPackage(spdx, `pypi-sbom-licensed`)).toMatchObject({
          checksums: [{algorithm: `SHA256`, checksumValue: wheelHash}],
          licenseDeclared: `BSD-3-Clause`,
          externalRefs: [{referenceLocator: `pkg:pypi/pypi-sbom-licensed@1.0.0`}],
        });
      }),
    );

    test(
      `it should generate the same document when SOURCE_DATE_EPOCH is set`,
      makeTemporaryEnv(SAMPLE_PROJECT, async ({path, run, source}) => {
        await run(`install`);

        for (const format of [`cyclonedx`, `spdx`]) {
          const env = {SOURCE_DATE_EPOCH: `1700000000`};

          const {stdout: first} = await run(`info`, `--sbom`, `--format=${format}`, {env});
          const {stdout: second} = await run(`info`, `--sbom`, `--format=${format}`, {env});

          expect(first).toEqual(second);

          const sbom = JSON.parse(first);

          if (format === `cyclonedx`)
            expect(sbom.metadata.timestamp).toEqual(`2023-11-14T22:13:20Z`);
          else
            expect(sbom.creationInfo.created).toEqual(`2023-11-14T22:13:20Z`);

          // The identifiers are still unique to the document
          const {stdout: other} = await run(`info`, `--sbom`, `--format=${format}`, {env: {SOURCE_DATE_EPOCH: `1700000001`}});
          expect(other).not.toEqual(first);
        }

        // Without it, each document gets its own identifier
        const {stdout: first} = await run(`info`, `--sbom`);
        const {stdout: second} = await run(`info`, `--sbom`);

        expect(JSON.parse(first).serialNumber).not.toEqual(JSON.parse(second).serialNumber);

        await expect(run(`info`, `--sbom`, {env: {SOURCE_DATE_EPOCH: `yesterday`}})).rejects.toThrow(/Invalid SOURCE_DATE_EPOCH \(yesterday\)/);
      }),
    );

    test(
      `it should reject invalid formats`,
      makeTemporaryEnv(SAMPLE_PROJECT, async ({path, run, source}) => {
        await run(`install`);

        await expect(run(`info`, `--sbom`, `--format=swid`)).rejects.toThrow(/Invalid SBOM format \(swid\)/);
      }),
    );

    test(
      `it should reject the options it can't be combined with`,
      makeTemporaryEnv(SAMPLE_PROJECT, async ({path, run, source}) => {
        await run(`install`);

        await expect(run(`info`, `--sbom`, `no-deps`)).rejects.toThrow(/--sbom can't be combined with package patterns/);
        await expect(run(`info`, `--sbom`, `--json`)).rejects.toThrow(/--sbom can't be combined with --json/);
        await expect(run(`info`, `--sbom`, `--recursive`)).rejects.toThrow(/--sbom can't be combined with -R,--recursive/);
        await expect(run(`info`, `--format=spdx`)).rejects.toThrow(/--format requires --sbom/);
      }),
    );
  });
});
