import {Filename, npath, ppath, xfs} from '@yarnpkg/fslib';
import http                          from 'http';
import {AddressInfo}                 from 'net';
import {tests, yarn}                 from 'pkg-tests-core';

import {setupCargoIsland, writeApp}  from '../../../pkg-tests-core/sources/utils/cargo';

// Unlike `fetch`, doesn't keep the connection open afterwards
async function download(url: string) {
  return new Promise<string>((resolve, reject) => {
    http.get(url, {agent: false}, async res => {
      const chunks: Array<Buffer> = [];

      for await (const chunk of res)
        chunks.push(chunk);

      resolve(Buffer.concat(chunks).toString());
    }).on(`error`, reject);
  });
}

interface RegistryOptions {
  /** The index files, by path; the other ones are those of the main registry */
  files?: Record<string, string>;
  /** Where the archives are downloaded from; the main registry by default */
  dl?: string;
}

/**
 * Runs a second registry, which only tells how old its documents are, and
 * doesn't say it again when they didn't change.
 */
async function withRegistry<T>({files = {}, dl}: RegistryOptions, fn: (url: string, requests: Array<{path: string, isConditional: boolean}>) => Promise<T>) {
  const mainUrl = await tests.startPackageServer();
  const requests: Array<{path: string, isConditional: boolean}> = [];

  const server = http.createServer(async (req, res) => {
    const isConditional = typeof req.headers[`if-modified-since`] !== `undefined`;
    requests.push({path: req.url!, isConditional});

    if (isConditional) {
      res.writeHead(304);
      res.end();
      return;
    }

    const body = req.url === `/config.json`
      ? JSON.stringify({dl: dl ?? `${mainUrl}/cargo/api/v1/crates`})
      : files[req.url!] ?? await download(`${mainUrl}/cargo${req.url}`);

    res.writeHead(200, {[`Last-Modified`]: `Mon, 21 Dec 2026 10:00:00 GMT`});
    res.end(body);
  });

  await new Promise<void>(resolve => server.listen(0, `localhost`, resolve));

  try {
    return await fn(`http://localhost:${(server.address() as AddressInfo).port}/`, requests);
  } finally {
    await new Promise(resolve => server.close(resolve));
  }
}

describe(`Features`, () => {
  describe(`Crate installs`, () => {
    test(
      `it should not make the registry of the crates part of the other islands`,
      makeTemporaryMonorepoEnv({
        workspaces: [`packages/*`],
      }, {
        [`packages/web`]: {
          name: `web`,
          dependencies: {
            [`no-deps`]: `1.0.0`,
          },
        },
      }, async ({path, run}) => {
        const unstableIslands = {
          web: {workspaces: [`web`], linker: `node-modules`},
        };

        await yarn.writeConfiguration(path, {unstableIslands});
        await run(`install`);

        await yarn.writeConfiguration(path, {unstableIslands, cargoRegistryServer: `https://example.org/`});
        await run(`install`, `--immutable`);
      }),
    );

    test(
      `it should check the archives of the crates against the registry`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);

        await writeApp(path, `cargo-no-deps = "1"`);

        // The cache of the tests is shared
        const env = {YARN_ENABLE_GLOBAL_CACHE: `0`};

        await run(`install`, {env});
        await run(`install`, `--check-cache`, {env});

        const cachePath = ppath.join(path, `.yarn/cache`);
        const [archive] = (await xfs.readdirPromise(cachePath)).filter(name => name.startsWith(`cargo-no-deps`));

        await xfs.appendFilePromise(ppath.join(cachePath, archive!), `tampered`);

        await expect(run(`install`, `--check-cache`, {env})).rejects.toMatchObject({code: 1});
      }),
    );

    test(
      `it should keep revalidating the index when the registry only answers that nothing changed`,
      makeTemporaryEnv({
        workspaces: [`crates/*`],
      }, async ({path, run}) => {
        await setupCargoIsland(path);
        await writeApp(path, `cargo-no-deps = "1"`);

        await withRegistry({}, async (url, requests) => {
          const env = {YARN_GLOBAL_FOLDER: npath.fromPortablePath(ppath.join(path, `global`)), YARN_CARGO_REGISTRY_SERVER: url};

          for (const isConditional of [false, true, true]) {
            requests.length = 0;

            await run(`install`, {env});
            expect(requests).toContainEqual({path: `/ca/rg/cargo-no-deps`, isConditional});

            await xfs.removePromise(ppath.join(path, Filename.lockfile));
            await xfs.removePromise(ppath.join(path, `Cargo.lock`));
          }
        });
      }),
    );
  });
});
