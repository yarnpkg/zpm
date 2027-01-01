import {PortablePath, npath, ppath, xfs} from '@yarnpkg/fslib';
import http                              from 'http';
import {AddressInfo}                     from 'net';
import {exec, tests, yarn}               from 'pkg-tests-core';

// The test runner rewrites the address of the mock registry in the outputs
const REGISTRY_URL = `http://registry.example.org`;

type Git = (...args: Array<string>) => Promise<{stdout: string}>;

type ReportContext = Parameters<tests.RunFunction>[0] & {
  git: Git;
  report: (...args: Array<any>) => Promise<any>;
};

type ArtifactRequest = {
  method: string | undefined;
  url: string | undefined;
  headers: http.IncomingHttpHeaders;
  body: any;
};

type ReportEnvOptions = {
  config?: Record<string, any>;

  /** Writes what the first commit contains besides the root manifest. */
  setup?: (path: PortablePath) => Promise<void>;
};

/**
 * Sets up a project whose first commit is on `master`, and checks out a
 * branch for the test to make its changes on.
 */
function makeReportEnv(manifest: Record<string, any>, cb: (context: ReportContext) => Promise<void>, {config = {}, setup}: ReportEnvOptions = {}) {
  return makeTemporaryEnv({
    name: `my-project`,
    private: true,
    ...manifest,
  }, config, async ({path, run, ...rest}) => {
    const git: Git = (...args) => exec.execFile(`git`, args, {cwd: path});

    await setup?.(path);

    await run(`install`);

    await git(`init`, `--initial-branch=master`);

    // Otherwise we can't always commit
    await git(`config`, `user.name`, `John Doe`);
    await git(`config`, `user.email`, `john.doe@example.org`);
    await git(`config`, `commit.gpgSign`, `false`);

    await git(`add`, `.`);
    await git(`commit`, `-m`, `First commit`);

    await git(`checkout`, `-b`, `my-feature`);

    const report = async (...args: Array<any>) => {
      const {stdout} = await run(`info`, `--report`, `--json`, ...args);
      return JSON.parse(stdout);
    };

    await cb({path, run, ...rest, git, report});
  });
}

async function setDependencies(path: PortablePath, dependencies: Record<string, string>) {
  const manifestPath = ppath.join(path, `package.json`);

  const manifest = await xfs.readJsonPromise(manifestPath);
  manifest.dependencies = dependencies;

  await xfs.writeJsonPromise(manifestPath, manifest);
}

/**
 * Starts a server that stands for the GitHub API. It listens on the same
 * host as the registry, which the tests are allowed to reach without TLS.
 */
async function startGithubApi(respond: (request: ArtifactRequest) => {status: number, body: any}) {
  const requests: Array<ArtifactRequest> = [];

  const server = http.createServer((request, response) => {
    const chunks: Array<Buffer> = [];

    request.on(`data`, chunk => {
      chunks.push(chunk);
    });

    request.on(`end`, () => {
      const artifactRequest: ArtifactRequest = {
        method: request.method,
        url: request.url,
        headers: request.headers,
        body: JSON.parse(Buffer.concat(chunks).toString()),
      };

      requests.push(artifactRequest);

      const {status, body} = respond(artifactRequest);

      response.writeHead(status, {[`Content-Type`]: `application/json`});
      response.end(JSON.stringify(body));
    });
  });

  server.unref();

  await new Promise<void>((resolve, reject) => {
    server.once(`error`, reject);
    server.listen(0, `localhost`, resolve);
  });

  const {port} = server.address() as AddressInfo;

  return {
    requests,
    url: `http://localhost:${port}`,
    close: () => new Promise<void>((resolve, reject) => {
      server.close(error => error ? reject(error) : resolve());
    }),
  };
}

/**
 * The environment of a workflow triggered by a pull request that targets
 * `master`.
 */
async function makeWorkflowEnv({path, git}: {path: PortablePath, git: Git}, apiUrl: string) {
  const {stdout: baseSha} = await git(`rev-parse`, `master`);
  const {stdout: headSha} = await git(`rev-parse`, `HEAD`);

  // Outside of the project, where it would otherwise be one of its changes
  const eventPath = ppath.join(path, `../github-event.json`);

  await xfs.writeJsonPromise(eventPath, {
    pull_request: {
      number: 12,
      base: {sha: baseSha.trim()},
      head: {sha: headSha.trim()},
    },
  });

  return {
    baseSha: baseSha.trim(),
    headSha: headSha.trim(),
    env: {
      GITHUB_ACTIONS: `true`,
      GITHUB_API_URL: apiUrl,
      GITHUB_EVENT_NAME: `pull_request`,
      // Workflows get a path of the system, which Yarn reads as is
      GITHUB_EVENT_PATH: npath.fromPortablePath(eventPath),
      GITHUB_REPOSITORY: `yarnpkg/example`,
      GITHUB_TOKEN: `my-token`,
    },
  };
}

describe(`Commands`, () => {
  describe(`info --report`, () => {
    test(
      `it should report nothing for a branch that doesn't change anything`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({report}) => {
        await expect(report()).resolves.toMatchObject({
          project: {
            name: `my-project`,
            uncommitted: false,
          },
          packages: {
            updated: [],
            added: [],
            removed: [],
          },
          sources: {
            added: [],
          },
          releases: {
            workspaces: [],
          },
          notes: [],
        });
      }),
    );

    test(
      `it should tell updated, added, and removed packages apart`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
          [`no-deps-bins`]: `1.0.0`,
        },
      }, async ({path, run, report}) => {
        await setDependencies(path, {
          [`no-deps`]: `2.0.0`,
          [`various-requires`]: `1.0.0`,
        });

        await run(`install`);

        const {project, packages} = await report();

        expect(project.uncommitted).toEqual(true);

        expect(packages.updated).toMatchObject([{
          name: `no-deps`,
          origin: `npm`,
          kind: `major`,
          from: {version: `1.0.0`},
          to: {version: `2.0.0`},
          fromKept: false,
          dependents: [`my-project`],
        }]);

        expect(packages.added).toMatchObject([{
          name: `various-requires`,
          origin: `npm`,
          version: `1.0.0`,
          dependents: [`my-project`],
        }]);

        expect(packages.removed).toMatchObject([{
          name: `no-deps-bins`,
          version: `1.0.0`,
          othersRemain: false,
        }]);
      }),
    );

    test(
      `it should not compare a package with the one that has the same name in another ecosystem`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `2.0.0`,
        },
      }, async ({path, run, report}) => {
        // The crate has a lower version than the npm package, which would
        // look like a downgrade
        await setDependencies(path, {
          [`no-deps`]: `2.0.0`,
          [`no-deps-crate`]: `cargo:no-deps@=1.0.0`,
        });

        await run(`install`);

        const {packages} = await report();

        expect(packages.updated).toEqual([]);
        expect(packages.removed).toEqual([]);

        expect(packages.added).toMatchObject([{
          name: `no-deps`,
          ecosystem: `cargo`,
          origin: `cargo`,
          version: `1.0.0`,
          dependents: [`my-project`],
        }]);

        const {stdout} = await run(`info`, `--report`);

        expect(stdout).toContain(`no-deps (cargo): 1.0.0`);
        expect(stdout).not.toContain(`Downgrades`);
      }, {
        setup: async path => {
          await yarn.writeConfiguration(path, {
            cargoRegistryServer: `${await tests.startPackageServer()}/cargo/`,
          });
        },
      }),
    );

    for (const [from, to, kind] of [
      [`1.0.0`, `1.0.1`, `patch`],
      [`1.0.0`, `1.1.0`, `minor`],
      [`1.0.0`, `2.0.0`, `major`],
      [`2.0.0`, `1.1.0`, `downgrade`],
    ] as const) {
      test(
        `it should report going from ${from} to ${to} as a ${kind}`,
        makeReportEnv({
          dependencies: {
            [`no-deps`]: from,
          },
        }, async ({path, run, report}) => {
          await setDependencies(path, {
            [`no-deps`]: to,
          });

          await run(`install`);

          const {packages} = await report();

          expect(packages.updated).toMatchObject([{
            name: `no-deps`,
            kind,
            from: {version: from},
            to: {version: to},
          }]);
        }),
      );
    }

    test(
      `it should tell the packages that workspaces depend on from the transitive ones`,
      makeReportEnv({
        dependencies: {
          [`one-fixed-dep`]: `1.0.0`,
        },
      }, async ({path, run, report}) => {
        await setDependencies(path, {
          [`one-fixed-dep`]: `2.0.0`,
        });

        await run(`install`);

        const {packages} = await report();

        const dependentsByName = Object.fromEntries(packages.updated.map((update: any) => {
          return [update.name, update.dependents];
        }));

        expect(dependentsByName).toEqual({
          [`one-fixed-dep`]: [`my-project`],
          [`no-deps`]: [],
        });
      }),
    );

    test(
      `it should tell which workspaces each change reaches, and group the page by workspace`,
      makeReportEnv({
        workspaces: [`packages/*`],
        dependencies: {
          [`lib`]: `workspace:*`,
        },
      }, async ({path, run, report}) => {
        await setDependencies(ppath.join(path, `packages/lib`), {
          [`one-fixed-dep`]: `2.0.0`,
        });

        await run(`install`);

        const {packages, exportPath} = await report(`--export=html`);

        const workspacesByName = Object.fromEntries(packages.updated.map((update: any) => {
          return [update.name, {dependents: update.dependents, workspaces: update.workspaces}];
        }));

        // The root workspace gets what `lib` depends on, and `standalone`
        // isn't concerned
        expect(workspacesByName).toEqual({
          [`one-fixed-dep`]: {dependents: [`lib`], workspaces: [`lib`, `my-project`]},
          [`no-deps`]: {dependents: [], workspaces: [`lib`, `my-project`]},
        });

        const html = await xfs.readFilePromise(exportPath, `utf8`);

        expect(html).toContain(`id="view-workspaces"`);
        expect(html).toContain(`<h2 class="ws-name">lib<span class="count">2</span></h2>`);
        expect(html).toContain(`<h2 class="ws-name">my-project<span class="count">2</span></h2>`);
        expect(html).not.toContain(`<h2 class="ws-name">standalone`);
        expect(html).not.toMatch(/<script/i);
      }, {
        setup: async path => {
          await xfs.mkdirPromise(ppath.join(path, `packages/lib`), {recursive: true});
          await xfs.writeJsonPromise(ppath.join(path, `packages/lib/package.json`), {
            name: `lib`,
            dependencies: {
              [`one-fixed-dep`]: `1.0.0`,
            },
          });

          await xfs.mkdirPromise(ppath.join(path, `packages/standalone`), {recursive: true});
          await xfs.writeJsonPromise(ppath.join(path, `packages/standalone/package.json`), {
            name: `standalone`,
            dependencies: {
              [`no-deps`]: `1.0.0`,
            },
          });
        },
      }),
    );

    test(
      `it should report the settings the branch changes in the configuration`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, report}) => {
        await xfs.writeFilePromise(ppath.join(path, `.yarnrc.yml`), `networkConcurrency: 4\nnpmAuthToken: my-secret-token\n`);

        const {settings} = await report(`--export=html`, `--export-path=report.html`);

        expect(settings).toEqual([{
          name: `networkConcurrency`,
          from: `8`,
          to: `4`,
        }, {
          name: `npmAuthToken`,
          from: null,
          to: `"<redacted>"`,
        }]);

        const html = await xfs.readFilePromise(ppath.join(path, `report.html`), `utf8`);

        expect(html).toContain(`<code class="setting-name">networkConcurrency</code>`);
        expect(html).not.toContain(`my-secret-token`);

        const {stdout} = await run(`info`, `--report`);

        expect(stdout).toContain(`Configuration (2)`);
        expect(stdout).not.toContain(`my-secret-token`);
      }, {
        setup: async path => {
          await xfs.writeFilePromise(ppath.join(path, `.yarnrc.yml`), `networkConcurrency: 8\n`);
        },
      }),
    );

    test(
      `it should show how the files of an updated package changed`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, report}) => {
        await setDependencies(path, {
          [`no-deps`]: `2.0.0`,
        });

        await run(`install`);

        const {packages} = await report();

        // The two versions only differ by the version in their manifest
        expect(packages.updated[0].diff).toMatchObject({
          filesChanged: 1,
          additions: 1,
          deletions: 1,
          files: [{
            path: `package.json`,
            status: `modified`,
            binary: false,
          }],
        });

        const lines = packages.updated[0].diff.files[0].hunks.flatMap((hunk: any) => hunk.lines);

        expect(lines).toEqual(expect.arrayContaining([
          expect.objectContaining({kind: `remove`, text: expect.stringContaining(`1.0.0`)}),
          expect.objectContaining({kind: `add`, text: expect.stringContaining(`2.0.0`)}),
        ]));
      }),
    );

    test(
      `it should tell when a package is deprecated`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, report}) => {
        await setDependencies(path, {
          [`no-deps`]: `1.0.0`,
          [`no-deps-deprecated`]: `1.0.0`,
        });

        await run(`install`);

        const {packages} = await report();

        expect(packages.added).toMatchObject([{
          name: `no-deps-deprecated`,
          info: {
            deprecated: `¯\\_(ツ)_/¯`,
          },
        }]);
      }),
    );

    test(
      `it should report the urls a branch is the first to download packages from`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, report}) => {
        const registryUrl = await tests.startPackageServer();

        await setDependencies(path, {
          [`no-deps`]: `1.0.0`,
          [`no-deps-bins`]: `${registryUrl}/no-deps-bins/-/no-deps-bins-1.0.0.tgz`,
        });

        await run(`install`);

        const {sources} = await report();

        expect(sources.added).toEqual([{
          kind: `url`,
          location: `${REGISTRY_URL}/no-deps-bins/-/no-deps-bins-1.0.0.tgz`,
          packages: [`no-deps-bins@1.0.0`],
          packageCount: 1,
        }]);

        expect(sources.known).toEqual([{
          kind: `npmRegistry`,
          location: REGISTRY_URL,
        }]);
      }),
    );

    test(
      `it should report the registries a branch configures`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, report}) => {
        const registryUrl = await tests.startPackageServer();

        // The same registry, which the configuration of the base doesn't
        // know under this name
        const otherRegistryUrl = registryUrl.replace(`localhost`, `127.0.0.1`);

        await xfs.writeFilePromise(ppath.join(path, `.yarnrc.yml`), [
          `npmScopes:\n`,
          `  scoped:\n`,
          `    npmRegistryServer: "${otherRegistryUrl}"\n`,
        ].join(``));

        await setDependencies(path, {
          [`no-deps`]: `1.0.0`,
          [`@scoped/no-deps`]: `1.0.0`,
        });

        await run(`install`);

        const {sources} = await report();

        expect(sources.added).toContainEqual({
          kind: `npmRegistry`,
          location: otherRegistryUrl,
          packages: [`@scoped/no-deps@1.0.0`],
          packageCount: 1,
        });

        expect(sources.known).toContainEqual({
          kind: `npmRegistry`,
          location: REGISTRY_URL,
        });
      }, {
        config: {
          unsafeHttpWhitelist: [`localhost`, `127.0.0.1`],
        },
      }),
    );

    test(
      `it should report what the branch decided for the workspaces it changes`,
      makeReportEnv({
        workspaces: [`packages/*`],
      }, async ({path, run, report}) => {
        await xfs.writeFilePromise(ppath.join(path, `packages/released/index.js`), `module.exports = 42;\n`);
        await xfs.writeFilePromise(ppath.join(path, `packages/declined/index.js`), `module.exports = 42;\n`);

        await run(`packages/released`, `version`, `minor`, `--deferred`);
        await run(`packages/declined`, `version`, `decline`, `--deferred`);

        await xfs.writeJsonPromise(ppath.join(path, `packages/bumped/package.json`), {
          name: `bumped`,
          version: `1.0.1`,
        });

        const {releases} = await report();

        expect(releases.workspaces).toEqual([{
          name: `released`,
          path: `packages/released`,
          decision: `release`,
          strategy: `minor`,
          previousVersion: null,
          currentVersion: `1.0.0`,
          nextVersion: `1.1.0`,
          kind: `minor`,
        }, {
          name: `bumped`,
          path: `packages/bumped`,
          decision: `bumped`,
          strategy: null,
          previousVersion: `1.0.0`,
          currentVersion: `1.0.1`,
          nextVersion: `1.0.1`,
          kind: `patch`,
        }, {
          name: `dependent`,
          path: `packages/dependent`,
          decision: `undecided`,
          strategy: null,
          previousVersion: null,
          currentVersion: `1.0.0`,
          nextVersion: null,
          kind: null,
        }, {
          name: `declined`,
          path: `packages/declined`,
          decision: `declined`,
          strategy: null,
          previousVersion: null,
          currentVersion: `1.0.0`,
          nextVersion: null,
          kind: null,
        }]);

        expect(releases.versioningFiles).toHaveLength(1);
      }, {
        setup: async path => {
          for (const name of [`released`, `declined`, `bumped`]) {
            await xfs.mkdirPromise(ppath.join(path, `packages/${name}`), {recursive: true});
            await xfs.writeJsonPromise(ppath.join(path, `packages/${name}/package.json`), {
              name,
              version: `1.0.0`,
            });
          }

          // Releasing a workspace calls for a decision on the ones that depend on it
          await xfs.mkdirPromise(ppath.join(path, `packages/dependent`), {recursive: true});
          await xfs.writeJsonPromise(ppath.join(path, `packages/dependent/package.json`), {
            name: `dependent`,
            version: `1.0.0`,
            dependencies: {
              [`released`]: `workspace:*`,
            },
          });
        },
      }),
    );

    test(
      `it should compare the project with the ref it's given`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, git, report}) => {
        await setDependencies(path, {
          [`no-deps`]: `2.0.0`,
        });

        await run(`install`);

        await git(`add`, `.`);
        await git(`commit`, `-m`, `Upgrade no-deps`);

        const {stdout: master} = await git(`rev-parse`, `master`);
        const {stdout: head} = await git(`rev-parse`, `HEAD`);

        await expect(report()).resolves.toMatchObject({
          project: {base: master.trim(), head: head.trim()},
          packages: {updated: [{name: `no-deps`}]},
        });

        await expect(report(`--since`, `HEAD`)).resolves.toMatchObject({
          project: {base: head.trim(), head: head.trim()},
          packages: {updated: []},
        });

        await expect(run(`info`, `--report`, `--since`, `not-a-ref`)).rejects.toThrow(/Can't find the commit to compare the project with \(not-a-ref\)/);
      }),
    );

    test(
      `it should refuse to run outside of a repository`,
      makeTemporaryEnv({}, async ({run}) => {
        await run(`install`);

        await expect(run(`info`, `--report`)).rejects.toThrow(/git root/);
      }),
    );

    test(
      `it should write a page that doesn't depend on anything else`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run}) => {
        await setDependencies(path, {
          [`no-deps`]: `2.0.0`,
        });

        await run(`install`);

        const {stdout} = await run(`info`, `--report`, `--export=html`, `--export-path=reports/report.html`);

        expect(stdout).toContain(`Major upgrades (1)`);
        expect(stdout).toMatch(/no-deps: 1\.0\.0 → 2\.0\.0 \(major\)/);
        expect(stdout).toContain(`Report exported to`);

        const html = await xfs.readFilePromise(ppath.join(path, `reports/report.html`), `utf8`);

        expect(html).toMatch(/^<!doctype html>/);
        expect(html).toContain(`no-deps`);
        expect(html).toContain(`<details class="row" data-kind="major" data-direct>`);

        // Nothing that the viewers of pull request artifacts would refuse to load or run
        expect(html).not.toMatch(/<script/i);
        expect(html).not.toMatch(/<link/i);
        expect(html).not.toMatch(/<img/i);
        expect(html).not.toMatch(/\ssrc=/i);
        expect(html).not.toMatch(/@import/i);
      }),
    );

    test(
      `it should publish the page on the pull request it runs for`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, git, report}) => {
        await setDependencies(path, {
          [`no-deps`]: `2.0.0`,
        });

        await run(`install`);

        await git(`add`, `.`);
        await git(`commit`, `-m`, `Upgrade no-deps`);

        const api = await startGithubApi(() => ({status: 201, body: {id: 1, number: 3, name: `yarn-report`}}));

        try {
          const {env, baseSha, headSha} = await makeWorkflowEnv({path, git}, api.url);

          const output = await report({env});

          expect(output.project).toMatchObject({
            base: baseSha,
            head: headSha,
            repository: `yarnpkg/example`,
            pullRequest: 12,
          });

          expect(output.artifact).toEqual(`https://github.com/yarnpkg/example/pull/12/artifacts/3`);

          // No file is written unless asked for
          expect(output.exportPath).toBeNull();

          expect(api.requests).toHaveLength(1);

          expect(api.requests[0]).toMatchObject({
            method: `PUT`,
            url: `/repos/yarnpkg/example/pulls/12/artifacts/yarn-report`,
            headers: {
              authorization: `Bearer my-token`,
              accept: `application/vnd.github+json`,
            },
            body: {
              type: `embedded_html`,
              commit_oid: headSha,
              body: expect.stringMatching(/^<!doctype html>/),
            },
          });

          expect(api.requests[0]?.body.body).toContain(`yarnpkg/example <span class="dim">#12</span>`);
        } finally {
          await api.close();
        }
      }),
    );

    test(
      `it shouldn't publish anything for a branch that has nothing to report, unless asked to`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, git, report}) => {
        const api = await startGithubApi(() => ({status: 201, body: {id: 1, number: 3, name: `yarn-report`}}));

        try {
          const {env} = await makeWorkflowEnv({path, git}, api.url);

          await expect(report({env})).resolves.toMatchObject({artifact: null});
          expect(api.requests).toHaveLength(0);

          await expect(report(`--publish`, {env})).resolves.toMatchObject({artifact: expect.any(String)});
          expect(api.requests).toHaveLength(1);
        } finally {
          await api.close();
        }
      }),
    );

    test(
      `it should only warn when the page can't be published, unless publishing was asked for`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, git}) => {
        await setDependencies(path, {
          [`no-deps`]: `2.0.0`,
        });

        await run(`install`);

        // What the workflows of forks get: their token can't write
        const api = await startGithubApi(() => ({status: 403, body: {message: `Resource not accessible by integration`}}));

        try {
          const {env} = await makeWorkflowEnv({path, git}, api.url);

          const {stdout} = await run(`info`, `--report`, `--export=html`, `--export-path=report.html`, {env});

          expect(stdout).toContain(`The report couldn't be published on the pull request`);
          expect(stdout).toContain(`Resource not accessible by integration`);

          // The page is still there for the workflow to do something else with
          expect(stdout).toContain(`Report exported to`);
          await expect(xfs.existsPromise(ppath.join(path, `report.html`))).resolves.toEqual(true);

          await expect(run(`info`, `--report`, `--publish`, {env})).rejects.toThrow(/Resource not accessible by integration/);
        } finally {
          await api.close();
        }
      }),
    );

    test(
      `it should only warn when there's no token to publish the page with`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, git}) => {
        await setDependencies(path, {
          [`no-deps`]: `2.0.0`,
        });

        await run(`install`);

        const api = await startGithubApi(() => ({status: 201, body: {id: 1, number: 3, name: `yarn-report`}}));

        try {
          const {env} = await makeWorkflowEnv({path, git}, api.url);

          const {stdout} = await run(`info`, `--report`, {env: {...env, GITHUB_TOKEN: ``}});

          expect(stdout).toContain(`GITHUB_TOKEN`);
          expect(api.requests).toHaveLength(0);
        } finally {
          await api.close();
        }
      }),
    );

    test(
      `it shouldn't publish anything when told not to`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run, git, report}) => {
        await setDependencies(path, {
          [`no-deps`]: `2.0.0`,
        });

        await run(`install`);

        const api = await startGithubApi(() => ({status: 201, body: {id: 1, number: 3, name: `yarn-report`}}));

        try {
          const {env} = await makeWorkflowEnv({path, git}, api.url);

          await expect(report(`--no-publish`, {env})).resolves.toMatchObject({artifact: null});
          expect(api.requests).toHaveLength(0);
        } finally {
          await api.close();
        }
      }),
    );

    test(
      `it should refuse to publish the page outside of a pull request workflow`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({run}) => {
        await expect(run(`info`, `--report`, `--publish`)).rejects.toThrow(/requires running from a GitHub Actions workflow triggered by a pull request/);
      }),
    );

    test(
      `it should only print the report unless asked to export it`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({path, run}) => {
        await setDependencies(path, {
          [`no-deps`]: `2.0.0`,
        });

        await run(`install`);

        const {stdout} = await run(`info`, `--report`);

        expect(stdout).toMatch(/no-deps: 1\.0\.0 → 2\.0\.0 \(major\)/);
        expect(stdout).not.toContain(`Report exported to`);
      }),
    );

    test(
      `it should reject the export options it doesn't understand`,
      makeReportEnv({
        dependencies: {
          [`no-deps`]: `1.0.0`,
        },
      }, async ({run}) => {
        await expect(run(`info`, `--report`, `--export=pdf`)).rejects.toThrow(/Invalid report export format \(pdf\); expected html/);
        await expect(run(`info`, `--report`, `--export-path=report.html`)).rejects.toThrow(/--export-path requires --export/);
        await expect(run(`info`, `--export=html`)).rejects.toThrow(/--export requires --report/);
        await expect(run(`info`, `--since`, `master`)).rejects.toThrow(/--since requires --report/);
        await expect(run(`info`, `--open`)).rejects.toThrow(/-o,--open requires --report/);
        await expect(run(`info`, `--publish`)).rejects.toThrow(/--publish requires --report/);
        await expect(run(`info`, `--report`, `no-deps`)).rejects.toThrow(/--report can't be combined with package patterns/);
      }),
    );
  });
});
