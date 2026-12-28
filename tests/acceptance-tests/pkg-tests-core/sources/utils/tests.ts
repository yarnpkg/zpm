import {miscUtils, semverUtils}                    from '@yarnpkg/core';
import {PortablePath, npath, xfs, ppath, Filename} from '@yarnpkg/fslib';
import {LibZipImpl, ZIP_UNIX, makeEmptyArchive}    from '@yarnpkg/libzip';
import {npmAuditTypes}                             from '@yarnpkg/plugin-npm-cli';
import assert                                      from 'assert';
import crypto                                      from 'crypto';
import finalhandler                                from 'finalhandler';
import https                                       from 'https';
import {IncomingMessage, ServerResponse}           from 'http';
import http                                        from 'http';
import invariant                                   from 'invariant';
import {AddressInfo}                               from 'net';
import net                                         from 'net';
import os                                          from 'os';
import pem                                         from 'pem';
import semver                                      from 'semver';
import serveStatic                                 from 'serve-static';
import * as sigstore                               from 'sigstore';
import stream                                      from 'stream';
import tarStream                                   from 'tar-stream';
import * as t                                      from 'typanion';
import {isDeepStrictEqual, promisify}              from 'util';
import {v5 as uuidv5}                              from 'uuid';
import zlib, {Gzip}                                from 'zlib';

import {ExecResult, compileWindowsProgram}         from './exec';
import * as fsUtils                                from './fs';

const deepResolve = require(`super-resolve`);
const staticServer = serveStatic(npath.fromPortablePath(require(`pkg-tests-fixtures`)));
const pypiRepositoryDir = npath.toPortablePath(`${require(`pkg-tests-fixtures`)}/repositories/pypi`);

const fakeYarnBinaries = new Map<string, Promise<Buffer>>();

/**
 * The program shipped by the fake Yarn 6.x releases the test registry serves
 * to Yarn Switch: it prints its version and exits.
 *
 * A shell script does the job on POSIX systems. Yarn Switch installs the
 * releases as `yarn-bin.exe` on Windows, which only runs real executables,
 * so we build one there.
 */
const getFakeYarnBinary = (version: string): Promise<Buffer> => {
  return miscUtils.getFactoryWithDefault(fakeYarnBinaries, version, async () => {
    const output = `Fake Yarn ${version}`;

    if (process.platform !== `win32`)
      return Buffer.from(`#!/usr/bin/env bash\necho "${output}"\nexit 0\n`);

    // JSON strings are valid C# string literals
    const binaryPath = compileWindowsProgram(`fake-yarn-${version}`, `class FakeYarn { static int Main() { System.Console.Out.Write(${JSON.stringify(`${output}\n`)}); return 0; } }\n`);

    return await xfs.readFilePromise(binaryPath);
  });
};

const ZIP_FIXED_DATE = new Date(`2000-01-01T00:00:00.000Z`);

// The python-build-standalone releases served by the test registry; the
// last one is the latest. Like the real releases, they contain a
// prerelease that isn't valid semver.
const PYTHON_RELEASES: Record<string, Array<string>> = {
  [`20240101`]: [`3.11.8`, `3.12.1`],
  // Not in the latest release, so only reachable by pinning the build
  [`20240201`]: [`3.13.1`],
  [`20240301`]: [`3.11.9`, `3.12.2`, `3.13.0a4`],
};

const PYTHON_LATEST_TAG = `20240301`;

const PYTHON_TRIPLES = [
  `x86_64-unknown-linux-gnu`,
  `aarch64-unknown-linux-gnu`,
  `x86_64-unknown-linux-musl`,
  `aarch64-unknown-linux-musl`,
  `x86_64-apple-darwin`,
  `aarch64-apple-darwin`,
  `x86_64-pc-windows-msvc`,
  `aarch64-pc-windows-msvc`,
];

const fakePythonTarballs = new Map<string, Promise<Buffer>>();

// The fake builds only print their name; they must be generated the same
// way each time, since their checksums are listed in the SHA256SUMS files.
const getFakePythonTarball = (version: string, triple: string) => {
  return miscUtils.getFactoryWithDefault(fakePythonTarballs, `${version}-${triple}`, async () => {
    const [major, minor] = version.split(`.`);
    const name = `cpython-${version}-${triple}`;

    const tar = tarStream.pack();

    if (triple.includes(`windows`)) {
      tar.entry({name: `python/python.exe`, mode: 0o755, mtime: ZIP_FIXED_DATE}, name);
    } else {
      tar.entry({name: `python/bin/python${major}.${minor}`, mode: 0o755, mtime: ZIP_FIXED_DATE}, `#!/usr/bin/env bash\necho "${name}"\n`);
      tar.entry({name: `python/bin/python3`, type: `symlink`, linkname: `python${major}.${minor}`, mtime: ZIP_FIXED_DATE});
    }

    tar.entry({name: `python/lib/python${major}.${minor}/os.py`, mode: 0o644, mtime: ZIP_FIXED_DATE}, `# ${name}\n`);
    tar.finalize();

    const data = await new Promise<Buffer>((resolve, reject) => {
      const chunks: Array<Buffer> = [];

      tar.on(`data`, (chunk: Buffer) => chunks.push(Buffer.from(chunk)));
      tar.on(`end`, () => resolve(Buffer.concat(chunks)));
      tar.on(`error`, reject);
    });

    return zlib.gzipSync(data);
  });
};

const nodeDistDownloadCounts = new Map<string, number>();

/** How many times the given Node.js build (`node-v22.0.0-linux-x64`) got downloaded from the test registry. */
export const getNodeDistDownloadCount = (name: string) => {
  return nodeDistDownloadCounts.get(name) ?? 0;
};

type ZipEntry = {
  data: Buffer;
  mode: number;
  name: PortablePath;
};

async function collectWheelEntries(directory: PortablePath): Promise<Array<ZipEntry>> {
  const entries: Array<ZipEntry> = [];

  const visit = async (current: PortablePath) => {
    const listing = await xfs.readdirPromise(current);

    for (const name of listing) {
      const path = ppath.join(current, name);
      const stat = await xfs.lstatPromise(path);

      if (stat.isDirectory()) {
        await visit(path);
        continue;
      }

      if (!stat.isFile())
        continue;

      const relativePath = ppath.relative(directory, path);

      entries.push({
        name: relativePath,
        data: await xfs.readFilePromise(path),
        mode: stat.mode & 0xffff,
      });
    }
  };

  await visit(directory);

  entries.sort((a, b) => a.name.localeCompare(b.name));

  return entries;
}

function buildZipFromEntries(entries: Array<ZipEntry>) {
  const zipImpl = new LibZipImpl({
    buffer: makeEmptyArchive(),
    readOnly: false,
  });
  const mtime = Math.floor(ZIP_FIXED_DATE.getTime() / 1000);

  try {
    for (const entry of entries) {
      const file = zipImpl.setFileSource(entry.name, null, entry.data);
      zipImpl.setExternalAttributes(file, ZIP_UNIX, (entry.mode & 0xffff) << 16);
      zipImpl.setMtime(file, mtime);
    }

    return zipImpl.getBufferAndClose();
  } catch (error) {
    zipImpl.discard();
    throw error;
  }
}

function findPypiFixtureFile(filename: string) {
  for (const [name, releases] of Object.entries(PYPI_FIXTURES)) {
    for (const [version, release] of Object.entries(releases)) {
      for (const file of release.files) {
        if (file.filename === filename) {
          return {name, version, release, file};
        }
      }
    }
  }

  return null;
}

function generatePypiMetadata(name: string, version: string, release: PypiFixtureRelease) {
  const lines = [`Metadata-Version: 2.1`, `Name: ${name}`, `Version: ${version}`];

  if (release.requiresPython)
    lines.push(`Requires-Python: ${release.requiresPython}`);

  for (const requirement of release.requiresDist ?? [])
    lines.push(`Requires-Dist: ${requirement}`);

  lines.push(...release.metadata ?? []);

  return `${lines.join(`\n`)}\n`;
}

// Wheels are generated on the fly: the files from the fixture folder of the
// same name when it exists (or a minimal module exposing VALUE otherwise),
// with a METADATA file generated from PYPI_FIXTURES.
async function buildPypiWheel(filename: string): Promise<Buffer | null> {
  const fixture = findPypiFixtureFile(filename);
  if (fixture === null)
    return null;

  const {name, version, release, file} = fixture;
  const moduleName = name.replace(/-/g, `_`);
  const distInfo = `${moduleName}-${version}.dist-info`;

  const wheelDir = ppath.join(pypiRepositoryDir, filename as Filename);

  let entries: Array<ZipEntry> = [];
  if (await xfs.existsPromise(wheelDir))
    entries = await collectWheelEntries(wheelDir);

  if (!entries.some(entry => entry.name.endsWith(`.py`))) {
    const tag = filename.replace(/\.whl$/, ``).split(`-`).slice(2).join(`-`);
    entries.push({name: `${moduleName}/__init__.py` as PortablePath, data: Buffer.from(`VALUE = '${version}'\nTAG = '${tag}'\n`), mode: 0o644});
  }

  entries = entries.filter(entry => !entry.name.endsWith(`.dist-info/METADATA`));
  entries.push({name: `${distInfo}/METADATA` as PortablePath, data: Buffer.from(generatePypiMetadata(name, version, release)), mode: 0o644});

  if (!entries.some(entry => entry.name.endsWith(`.dist-info/WHEEL`)))
    entries.push({name: `${distInfo}/WHEEL` as PortablePath, data: Buffer.from(`Wheel-Version: 1.0\nGenerator: fixture\nRoot-Is-Purelib: true\nTag: ${file.filename.replace(/\.whl$/, ``).split(`-`).slice(2).join(`-`)}\n`), mode: 0o644});

  entries.sort((a, b) => a.name.localeCompare(b.name));

  return buildZipFromEntries(entries);
}

// Source distributions are generated on the fly too: the source tree from
// the fixture folder of the same name, under the `<name>-<version>/` folder
// sdists use, with a PKG-INFO file generated from PYPI_FIXTURES.
async function buildPypiSdist(filename: string): Promise<Buffer | null> {
  const fixture = findPypiFixtureFile(filename);
  if (fixture === null)
    return null;

  const sourceDir = ppath.join(pypiRepositoryDir, filename as Filename);
  if (!await xfs.existsPromise(sourceDir))
    return null;

  const {name, version, release} = fixture;
  const root = filename.replace(/\.tar\.gz$/, ``);

  const entries = await collectWheelEntries(sourceDir);
  entries.push({name: `PKG-INFO` as PortablePath, data: Buffer.from(generatePypiMetadata(name, version, release)), mode: 0o644});
  entries.sort((a, b) => a.name.localeCompare(b.name));

  const tar = tarStream.pack();
  for (const entry of entries)
    tar.entry({name: `${root}/${entry.name}`, mode: entry.mode & 0o777, mtime: ZIP_FIXED_DATE}, entry.data);
  tar.finalize();

  const chunks: Array<Buffer> = [];
  await new Promise<void>((resolve, reject) => {
    tar.on(`data`, (chunk: Buffer) => chunks.push(chunk));
    tar.on(`end`, resolve);
    tar.on(`error`, reject);
  });

  return zlib.gzipSync(Buffer.concat(chunks));
}

async function buildPypiArtifact(filename: string): Promise<Buffer | null> {
  return filename.endsWith(`.tar.gz`)
    ? buildPypiSdist(filename)
    : buildPypiWheel(filename);
}

// The hash of a fixture file, as the index advertises it; null for files
// the fixture server doesn't know how to produce
async function getPypiFileSha256(file: PypiFixtureDistribution): Promise<string | null> {
  let data = await buildPypiArtifact(file.filename);

  if (data === null) {
    const staticPath = ppath.join(npath.toPortablePath(require(`pkg-tests-fixtures`)), file.path.replace(/^\//, ``) as PortablePath);
    if (await xfs.existsPromise(staticPath) && (await xfs.statPromise(staticPath)).isFile()) {
      data = await xfs.readFilePromise(staticPath);
    }
  }

  return data !== null ? crypto.createHash(`sha256`).update(data).digest(`hex`) : null;
}

async function serveDynamicPypiArtifact(request: IncomingMessage, response: ServerResponse) {
  const pathname = new URL(request.url ?? `/`, `http://localhost`).pathname;
  const match = pathname.match(/^(\/auth)?\/repositories\/pypi\/([^/]+\.(?:whl|tar\.gz))(\.metadata)?$/);

  if (match === null)
    return false;

  if (match[1] && request.headers.authorization !== `Bearer ${PYPI_AUTH_TOKEN}`) {
    response.writeHead(401, {[`Content-Type`]: `text/plain`});
    response.end(`Unauthorized`);
    return true;
  }

  const wheelFileName = decodeURIComponent(match[2]!);
  if (wheelFileName.includes(`/`) || wheelFileName.includes(`\\`))
    return false;

  if (match[3]) {
    const fixture = findPypiFixtureFile(wheelFileName);
    if (fixture === null)
      return false;

    pypiMetadataRequests.push(wheelFileName);

    response.writeHead(200, {[`Content-Type`]: `text/plain`});
    response.end(generatePypiMetadata(fixture.name, fixture.version, fixture.release));
    return true;
  }

  const artifact = await buildPypiArtifact(wheelFileName);
  if (artifact === null)
    return false;

  pypiWheelRequests.push(wheelFileName);

  response.writeHead(200, {
    [`Content-Type`]: `application/octet-stream`,
    [`Content-Length`]: artifact.length.toString(),
  });

  response.end(artifact);

  return true;
}

export const pypiWheelRequests: Array<string> = [];
export const pypiMetadataRequests: Array<string> = [];

const TEST_MAJOR = process.env.TEST_MAJOR
  ? parseInt(process.env.TEST_MAJOR, 10)
  : 5;

function majorCheck(test: (major: number) => boolean) {
  return TEST_MAJOR === null || test(TEST_MAJOR);
}

export const FEATURE_CHECKS = {
  // Berry gates `yarn workspaces foreach --worktree` to 4.x and older; zpm
  // supports it again, so it's available whatever the major under test
  forEachWorktree: true,
  forEachVerboseDone: majorCheck(major => major >= 5),
  jsonLockfile: majorCheck(major => major >= 5),
  prologConstraints: majorCheck(major => major <= 4),
  mergeConflictTheirs: majorCheck(major => major >= 5),
  // The venv linker only creates Unix virtualenvs for now (`bin/`,
  // `lib/pythonX.Y/site-packages`, symlinked interpreter); see the
  // "Limitations" section of the pypi protocol documentation
  venvLinker: process.platform !== `win32`,
  // Windows has nothing like SIGTERM: Ctrl-C events (see `exec.interrupt`)
  // are the only way to ask a console program to stop, and Node's `kill`
  // terminates the target right away without letting it react
  sigterm: process.platform !== `win32`,
  // Shell scripts can't be spawned as programs on Windows (os error 193)
  executableShellScripts: process.platform !== `win32`,
} as const;

// Testing things inside a big-endian container takes forever
export const TEST_TIMEOUT = os.endianness() === `BE`
  ? 300000
  : 75000;

export type PackageEntry = Map<string, {path: string, packageJson: Record<string, any>, releaseDate: string | undefined}>;
export type PackageRegistry = Map<string, PackageEntry>;

interface RunDriverOptions extends Record<string, any> {
  cwd?: PortablePath;
  projectFolder?: PortablePath;
  registryUrl: string;
  env?: Record<string, string | undefined>;
  stdin?: string;
}

export type PackageRunDriver = (
  path: PortablePath,
  args: Array<string>,
  opts: RunDriverOptions,
) => Promise<ExecResult>;

export enum RequestType {
  Login = `login`,
  PackageInfo = `packageInfo`,
  PackageTarball = `packageTarball`,
  PackageVersion = `packageVersion`,
  PypiProjectInfo = `pypiProjectInfo`,
  PypiVersionInfo = `pypiVersionInfo`,
  PypiSimpleProject = `pypiSimpleProject`,
  Whoami = `whoami`,
  Repository = `repository`,
  Publish = `publish`,
  BulkAdvisories = `bulkAdvisories`,
  StageList = `stageList`,
  StageApprove = `stageApprove`,
  StageReject = `stageReject`,
  StagePublish = `stagePublish`,
  DistTagList = `distTagList`,
  DistTagAdd = `distTagAdd`,
  DistTagRemove = `distTagRemove`,
  PackumentGet = `packumentGet`,
  PackumentUpdate = `packumentUpdate`,
  PackageUnpublish = `packageUnpublish`,
  TarballDelete = `tarballDelete`,
  NodeDistIndex = `nodeDistIndex`,
  NodeDistTarball = `nodeDistTarball`,
  PythonLatestRelease = `pythonLatestRelease`,
  PythonSums = `pythonSums`,
  PythonTarball = `pythonTarball`,
  OtelTraces = `otelTraces`,
  YarnSwitchInfo = `yarnSwitchInfo`,
  YarnSwitchTarball = `yarnSwitchTarball`,
  CargoIndexConfig = `cargoIndexConfig`,
  CargoIndexFile = `cargoIndexFile`,
  CargoCrateDownload = `cargoCrateDownload`,
}

export type Request = {
  registry?: string;
  type: RequestType.Login;
  username: string;
} | {
  registry?: string;
  type: RequestType.PackageInfo;
  scope?: string;
  localName: string;
} | {
  registry?: string;
  type: RequestType.PackageVersion;
  scope?: string;
  localName: string;
  version: string;
} | {
  registry?: string;
  type: RequestType.PackageTarball;
  scope?: string;
  localName: string;
  version?: string;
} | {
  type: RequestType.PypiProjectInfo;
  packageName: string;
} | {
  type: RequestType.PypiVersionInfo;
  packageName: string;
  version: string;
} | {
  type: RequestType.PypiSimpleProject;
  flavor: string;
  packageName: string;
} | {
  registry?: string;
  type: RequestType.Whoami;
  login: Login;
} | {
  type: RequestType.Repository;
} | {
  registry?: string;
  type: RequestType.Publish;
  scope?: string;
  localName: string;
} | {
  registry?: string;
  type: RequestType.BulkAdvisories;
} | {
  registry?: string;
  type: RequestType.StageList;
  packageFilter?: string;
  page: number;
  perPage: number;
} | {
  registry?: string;
  type: RequestType.StageApprove;
  stageId: string;
} | {
  registry?: string;
  type: RequestType.StageReject;
  stageId: string;
} | {
  registry?: string;
  type: RequestType.StagePublish;
  scope?: string;
  localName: string;
} | {
  registry?: string;
  type: RequestType.DistTagList;
  scope?: string;
  localName: string;
} | {
  registry?: string;
  type: RequestType.DistTagAdd;
  scope?: string;
  localName: string;
  tag: string;
} | {
  registry?: string;
  type: RequestType.DistTagRemove;
  scope?: string;
  localName: string;
  tag: string;
} | {
  registry?: string;
  type: RequestType.PackumentGet;
  scope?: string;
  localName: string;
} | {
  registry?: string;
  type: RequestType.PackumentUpdate;
  scope?: string;
  localName: string;
  rev: string;
} | {
  registry?: string;
  type: RequestType.PackageUnpublish;
  scope?: string;
  localName: string;
  rev: string;
} | {
  registry?: string;
  type: RequestType.TarballDelete;
  scope?: string;
  localName: string;
  filename: string;
  rev: string;
} | {
  type: RequestType.NodeDistIndex;
  unofficial: boolean;
} | {
  type: RequestType.NodeDistTarball;
  name: string;
  version: string;
  unofficial: boolean;
  zip: boolean;
} | {
  type: RequestType.PythonLatestRelease;
} | {
  type: RequestType.PythonSums;
  tag: string;
} | {
  type: RequestType.PythonTarball;
  tag: string;
  filename: string;
} | {
  type: RequestType.OtelTraces;
  body?: unknown;
} | {
  type: RequestType.YarnSwitchInfo;
  platform: string;
} | {
  type: RequestType.YarnSwitchTarball;
  platform: string;
  version: string;
} | {
  type: RequestType.CargoIndexConfig;
} | {
  type: RequestType.CargoIndexFile;
  name: string;
} | {
  type: RequestType.CargoCrateDownload;
  name: string;
  version: string;
};

export class Login {
  username: string;
  password: string;

  npmOtpToken: string | null;
  npmOtpNotice: string | null;
  npmAuthToken: string | null;

  npmAuthIdent: {
    decoded: string;
    encoded: string;
  };

  constructor(username: string, {otp, notice}: {otp?: boolean, notice?: boolean} = {}) {
    this.username = username;
    this.password = crypto.createHash(`sha1`).update(username).digest(`hex`);

    this.npmOtpToken = otp ? Buffer.from(this.password, `hex`).slice(0, 4).join(``) : null;
    this.npmAuthToken = uuidv5(this.password, `06030d6c-8c43-412a-ad0a-787f1fb9e31e`);
    this.npmOtpNotice = otp && notice ? `You're looking handsome today` : null;

    const authIdent = `${this.username}:${this.password}`;

    this.npmAuthIdent = {
      decoded: authIdent,
      encoded: Buffer.from(authIdent).toString(`base64`),
    };
  }
}

export const ADVISORIES = new Map<string, Array<npmAuditTypes.AuditMetadata>>([
  [`vulnerable`, [{
    id: 1,
    url: `https://example.com/advisories/1`,
    title: `Something is wrong`,
    severity: npmAuditTypes.Severity.High,
    vulnerable_versions: `<1.1.0`,
  }]],
  [`vulnerable-peer-deps`, [{
    id: 2,
    url: `https://example.com/advisories/2`,
    title: `Something else is wrong`,
    severity: npmAuditTypes.Severity.High,
    vulnerable_versions: `<1.1.0`,
  }]],
  [`vulnerable-many`, [{
    id: 3,
    url: `https://example.com/advisories/3`,
    title: `Something is wrong`,
    severity: npmAuditTypes.Severity.High,
    vulnerable_versions: `<1.1.0`,
  }, {
    id: 4,
    url: `https://example.com/advisories/4`,
    title: `Something is still wrong`,
    severity: npmAuditTypes.Severity.High,
    vulnerable_versions: `<1.1.0`,
  }, {
    id: 5,
    url: `https://example.com/advisories/5`,
    title: `Something is always wrong`,
    severity: npmAuditTypes.Severity.High,
    vulnerable_versions: `<1.1.0`,
  }]],
]);

const RELEASE_DATE_PACKAGES: Record<string, Record<string, number | string>> = {
  "release-date": {
    "1.0.0": new Date(new Date().getTime() - /* 10 days */ 1000 * 60 * 60 * 24 * 10).toISOString(),
    "1.1.0": new Date(new Date().getTime() - /* 5 days */ 1000 * 60 * 60 * 24 * 5).toISOString(),
    "1.1.1-beta": new Date(new Date().getTime() - /* 3 days */ 1000 * 60 * 60 * 24 * 3).toISOString(),
    "1.1.1": new Date().toISOString(),
  },
  "release-date-transitive": {
    "1.0.0": new Date(new Date().getTime() - /* 10 days */ 1000 * 60 * 60 * 24 * 10).toISOString(),
    "1.1.0": new Date(new Date().getTime() - /* 5 days */ 1000 * 60 * 60 * 24 * 5).toISOString(),
    "1.1.1": new Date().toISOString(),
  },
  "@scoped/release-date": {
    "1.0.0": new Date(new Date().getTime() - /* 10 days */ 1000 * 60 * 60 * 24 * 10).toISOString(),
    "1.1.0": new Date(new Date().getTime() - /* 5 days */ 1000 * 60 * 60 * 24 * 5).toISOString(),
    "1.1.1": new Date().toISOString(),
    "1.1.2": new Date(new Date().getTime() - /* 5 days */ 1000 * 60 * 60 * 24 * 5).toISOString(),
  },
  // Its newest version is old enough for a gate counted in seconds and too
  // new for one counted in minutes or more, which lets tests tell the units apart
  "release-date-hours": {
    "1.0.0": new Date(new Date().getTime() - /* 2 days */ 1000 * 60 * 60 * 24 * 2).toISOString(),
    "1.1.0": new Date(new Date().getTime() - /* 2 hours */ 1000 * 60 * 60 * 2).toISOString(),
  },
  // The packages of TRUST_EVIDENCE_PACKAGES
  "trust-downgrade": {
    "1.0.0": new Date(new Date().getTime() - /* 10 days */ 1000 * 60 * 60 * 24 * 10).toISOString(),
    "1.1.0": new Date(new Date().getTime() - /* 8 days */ 1000 * 60 * 60 * 24 * 8).toISOString(),
    "1.2.0": new Date(new Date().getTime() - /* 6 days */ 1000 * 60 * 60 * 24 * 6).toISOString(),
  },
  "trust-provenance": {
    "1.0.0": new Date(new Date().getTime() - /* 10 days */ 1000 * 60 * 60 * 24 * 10).toISOString(),
    "1.1.0": new Date(new Date().getTime() - /* 8 days */ 1000 * 60 * 60 * 24 * 8).toISOString(),
    "1.2.0": new Date(new Date().getTime() - /* 6 days */ 1000 * 60 * 60 * 24 * 6).toISOString(),
  },
  "trust-prerelease": {
    "1.0.0": new Date(new Date().getTime() - /* 10 days */ 1000 * 60 * 60 * 24 * 10).toISOString(),
    "2.0.0-beta.1": new Date(new Date().getTime() - /* 8 days */ 1000 * 60 * 60 * 24 * 8).toISOString(),
    "1.1.0": new Date(new Date().getTime() - /* 6 days */ 1000 * 60 * 60 * 24 * 6).toISOString(),
    "2.0.0-beta.2": new Date(new Date().getTime() - /* 4 days */ 1000 * 60 * 60 * 24 * 4).toISOString(),
  },
  "trust-staged": {
    "1.0.0": new Date(new Date().getTime() - /* 10 days */ 1000 * 60 * 60 * 24 * 10).toISOString(),
    "1.1.0": new Date(new Date().getTime() - /* 8 days */ 1000 * 60 * 60 * 24 * 8).toISOString(),
  },
};

type TrustEvidence = `provenance` | `trustedPublisher` | `stagedPublish`;

// The trust evidence of the versions of some packages (see npmTrustPolicy),
// which the registry exposes as npm does; their other versions don't have any.
const TRUST_EVIDENCE_PACKAGES: Record<string, Record<string, TrustEvidence>> = {
  // Trusted publisher, then provenance only, then nothing
  "trust-downgrade": {
    "1.0.0": `trustedPublisher`,
    "1.1.0": `provenance`,
  },
  // Provenance, then nothing, then a trusted publisher
  "trust-provenance": {
    "1.0.0": `provenance`,
    "1.2.0": `trustedPublisher`,
  },
  // Only a prerelease has trust evidence
  "trust-prerelease": {
    "2.0.0-beta.1": `trustedPublisher`,
  },
  // A staged publish, then a trusted publisher
  "trust-staged": {
    "1.0.0": `stagedPublish`,
    "1.1.0": `trustedPublisher`,
  },
};

const getTrustEvidenceFields = (name: string, version: string) => {
  const packageEvidence = TRUST_EVIDENCE_PACKAGES[name];
  if (typeof packageEvidence === `undefined`)
    return {npmUser: undefined, attestations: undefined};

  const evidence = packageEvidence[version];

  const maintainer = {
    name: `maintainer`,
    email: `maintainer@example.org`,
  };

  const trustedPublisher = {
    name: `GitHub Actions`,
    email: `npm-oidc-no-reply@github.com`,
    trustedPublisher: {id: `github`, oidcConfigId: `oidc:00000000-0000-0000-0000-000000000000`},
  };

  const npmUser = evidence === `stagedPublish`
    ? {...trustedPublisher, approver: maintainer}
    : evidence === `trustedPublisher`
      ? trustedPublisher
      : maintainer;

  const attestations = typeof evidence !== `undefined` ? {
    url: `https://registry.example.org/-/npm/v1/attestations/${name}@${version}`,
    provenance: {predicateType: `https://slsa.dev/provenance/v1`},
  } : undefined;

  return {npmUser, attestations};
};

const DEFAULT_PACKAGE_TIME = `1984-01-01T00:00:00.000Z`;

type PypiFixtureDistribution = {
  filename: string;
  packagetype: `bdist_wheel` | `sdist`;
  path: string;
  uploadTime: string;
  requiresPython?: string;
  yanked?: boolean;
  // Overrides the sha256 advertised by the index (defaults to the real one)
  sha256?: string;
};

export const PYPI_AUTH_TOKEN = `pypi-secret-token`;

type PypiFixtureRelease = {
  requiresDist?: Array<string>;
  requiresPython?: string;
  // Extra core metadata fields (`License-Expression: MIT`, ...)
  metadata?: Array<string>;
  files: Array<PypiFixtureDistribution>;
};

type CargoFixtureDependency = {
  name: string;
  req: string;
  features?: Array<string>;
  optional?: boolean;
  defaultFeatures?: boolean;
  target?: string;
  kind?: `normal` | `build` | `dev`;
  package?: string;
};

type CargoFixtureVersion = {
  deps?: Array<CargoFixtureDependency>;
  features?: Record<string, Array<string>>;
  links?: string;
  pubtime?: string;
  rustVersion?: string;
  yanked?: boolean;
  // Lists another checksum in the index than the one of the archive
  badChecksum?: boolean;
  // Path of an additional file, too long for the header of a tar member
  longPath?: string;
};

export const CARGO_LONG_PATH = `src/${`nested/`.repeat(20)}file.rs`;

// The crates of the mock crates.io: their index files are generated from
// this table, and their archives hold a manifest and an empty library.
const CARGO_FIXTURES: Record<string, Record<string, CargoFixtureVersion>> = {
  [`cargo-bad-checksum`]: {
    [`1.0.0`]: {badChecksum: true},
  },
  [`cargo-no-deps`]: {
    [`1.0.0`]: {features: {std: []}},
    [`1.1.0`]: {features: {std: []}},
    [`1.2.0`]: {features: {std: []}, yanked: true},
    [`2.0.0-beta.1`]: {},
  },
  [`cargo-one-dep`]: {
    [`1.0.0`]: {
      deps: [
        {name: `cargo-no-deps`, req: `^1.0`, features: [`std`], defaultFeatures: false},
        {name: `cargo-no-deps`, req: `^1.0`, kind: `build`},
        {name: `cargo-dev-only`, req: `^1.0`, kind: `dev`},
        {name: `cargo-optional`, req: `^1.0`, optional: true},
      ],
      features: {
        extra: [`dep:cargo-optional`],
      },
    },
  },
  [`cargo-renamed-dep`]: {
    [`1.0.0`]: {
      deps: [
        {name: `renamed`, package: `cargo-no-deps`, req: `=1.0.0`, target: `cfg(unix)`},
      ],
    },
  },
  [`cargo-build-metadata`]: {
    [`300.5.0+3.5.0`]: {},
  },
  [`cargo-dev-only`]: {
    [`1.0.0`]: {},
  },
  [`cargo-optional`]: {
    [`1.0.0`]: {},
  },
  // Every version line can be installed next to the others
  [`cargo-lines`]: {
    [`0.8.4`]: {},
    [`0.8.5`]: {},
    [`0.9.0`]: {},
    [`1.0.0`]: {},
    [`1.5.0`]: {},
    [`2.0.0-rc.1`]: {},
  },
  [`cargo-uses-old-line`]: {
    [`1.0.0`]: {deps: [{name: `cargo-lines`, req: `^0.8`}]},
  },
  [`cargo-uses-many-lines`]: {
    [`1.0.0`]: {deps: [{name: `cargo-lines`, req: `>=0.8, <1`}]},
  },
  // Three dependencies known by the same name
  [`cargo-shares-names`]: {
    [`1.0.0`]: {deps: [
      {name: `cargo-lines`, req: `^0.8`, package: `cargo-wide-lines`},
      {name: `cargo-lines`, req: `^0.8`},
      {name: `cargo-lines`, req: `^0.9`},
    ]},
  },
  // The highest line isn't the last one alphabetically
  [`cargo-wide-lines`]: {
    [`0.8.0`]: {},
    [`0.10.0`]: {},
    [`0.11.0`]: {},
  },
  [`cargo-long-path`]: {
    [`1.0.0`]: {longPath: CARGO_LONG_PATH},
  },
  // The registry has a few of those
  [`cargo-empty-feature`]: {
    [`1.0.0`]: {deps: [{name: `cargo-no-deps`, req: `^1.0`, features: [``]}]},
  },
  // Cargo can't use the last version, whose feature doesn't lead to anything
  [`cargo-invalid-latest`]: {
    [`1.0.0`]: {},
    [`1.1.0`]: {features: {broken: [`missing`]}},
  },
  // The last version needs a crate that isn't in the index
  [`cargo-missing-dep`]: {
    [`1.0.0`]: {},
    [`1.1.0`]: {deps: [{name: `cargo-does-not-exist`, req: `^1.0`}]},
  },
  [`cargo-large-version`]: {
    [`0.1.20261222101530123`]: {},
  },
  // Also the name of an npm package
  [`no-deps`]: {
    [`1.0.0`]: {},
    [`1.1.0`]: {},
  },
  [`cargo-features`]: {
    [`1.0.0`]: {
      deps: [
        {name: `cargo-optional`, req: `^1.0`, optional: true},
        {name: `cargo-dev-only`, req: `^1.0`, optional: true},
        {name: `cargo-lines`, req: `^1.0`, optional: true},
        {name: `cargo-nested-features`, req: `^1.0`, defaultFeatures: false},
      ],
      features: {
        default: [`std`],
        std: [`cargo-dev-only`],
        json: [`dep:cargo-optional`],
        nested: [`cargo-nested-features/extra`],
        old: [],
      },
    },
    [`1.1.0`]: {
      deps: [
        {name: `cargo-optional`, req: `^1.0`, optional: true},
        {name: `cargo-dev-only`, req: `^1.0`, optional: true},
        {name: `cargo-lines`, req: `^1.0`, optional: true},
        {name: `cargo-nested-features`, req: `^1.0`, defaultFeatures: false},
      ],
      features: {
        default: [`std`],
        std: [`cargo-dev-only`],
        json: [`dep:cargo-optional`],
        nested: [`cargo-nested-features/extra`],
      },
    },
  },
  [`cargo-nested-features`]: {
    [`1.0.0`]: {
      deps: [
        {name: `cargo-no-deps`, req: `^1.0`, optional: true},
      ],
      features: {
        extra: [`dep:cargo-no-deps`],
      },
    },
  },
  [`cargo-links`]: {
    [`0.1.0`]: {links: `native`},
    [`0.2.0`]: {links: `native`},
  },
  [`cargo-uses-links`]: {
    [`1.0.0`]: {deps: [{name: `cargo-links`, req: `^0.1`}]},
    [`1.1.0`]: {deps: [{name: `cargo-links`, req: `^0.2`}]},
  },
  [`cargo-rust-version`]: {
    [`1.0.0`]: {rustVersion: `1.60`},
    [`1.1.0`]: {rustVersion: `1.90.0`},
  },
  // The last one is always too recent for an age gate
  [`cargo-published`]: {
    [`1.0.0`]: {pubtime: `2020-01-01T00:00:00Z`},
    [`1.1.0`]: {pubtime: `2099-01-01T00:00:00Z`},
  },
};

export const cargoDownloadRequests: Array<string> = [];

const cargoCrateCache = new Map<string, Promise<Buffer>>();

function getCargoCrate(name: string, version: string) {
  const key = `${name}@${version}`;

  let crate = cargoCrateCache.get(key);
  if (typeof crate === `undefined`)
    cargoCrateCache.set(key, crate = buildCargoCrate(name, version));

  return crate;
}

// Cargo refuses the crates whose manifest doesn't match the index
function generateCargoManifest(name: string, version: string) {
  const release = CARGO_FIXTURES[name]![version]!;

  let manifest = `[package]\nname = "${name}"\nversion = "${version}"\nedition = "2021"\n`;

  if (release.links)
    manifest += `links = "${release.links}"\n`;
  if (release.rustVersion)
    manifest += `rust-version = "${release.rustVersion}"\n`;

  const tables = new Map<string, Array<string>>();

  for (const dep of release.deps ?? []) {
    const prefix = dep.target ? `target.'${dep.target}'.` : ``;
    const table = `${prefix}${dep.kind && dep.kind !== `normal` ? `${dep.kind}-` : ``}dependencies`;

    const features = dep.features?.filter(feature => feature !== ``);

    const fields = [
      `version = "${dep.req}"`,
      ...dep.package ? [`package = "${dep.package}"`] : [],
      ...features?.length ? [`features = ${JSON.stringify(features)}`] : [],
      ...dep.optional ? [`optional = true`] : [],
      ...dep.defaultFeatures === false ? [`default-features = false`] : [],
    ];

    tables.set(table, [...tables.get(table) ?? [], `${dep.name} = { ${fields.join(`, `)} }`]);
  }

  if (release.features)
    tables.set(`features`, Object.entries(release.features).map(([feature, effects]) => `${feature} = ${JSON.stringify(effects)}`));

  for (const [table, lines] of tables)
    manifest += `\n[${table}]\n${lines.join(`\n`)}\n`;

  return manifest;
}

// A member named after a longer path than what tar headers can hold, the way
// Cargo writes them: the path is in a member of its own, before the file
function makeGnuLongMember(path: string, content: string) {
  const makeMember = (name: string, type: string, data: Buffer) => {
    const header = Buffer.alloc(512);

    header.write(name.slice(0, 100), 0);
    header.write(`0000644\0`, 100);
    header.write(`${data.length.toString(8).padStart(11, `0`)}\0`, 124);
    header.write(`        `, 148);
    header.write(type, 156);
    header.write(`ustar  \0`, 257);

    const checksum = header.reduce((sum, byte) => sum + byte, 0);
    header.write(`${checksum.toString(8).padStart(6, `0`)}\0 `, 148);

    return Buffer.concat([header, data, Buffer.alloc((512 - data.length % 512) % 512)]);
  };

  return Buffer.concat([
    makeMember(`././@LongLink`, `L`, Buffer.from(`${path}\0`)),
    makeMember(path, `0`, Buffer.from(content)),
  ]);
}

// Crates are generated on the fly, the same each time so that their
// checksum is stable
async function buildCargoCrate(name: string, version: string) {
  const root = `${name}-${version}`;

  const tar = tarStream.pack();
  tar.entry({name: `${root}/Cargo.toml`, mode: 0o644, mtime: ZIP_FIXED_DATE}, generateCargoManifest(name, version));
  tar.entry({name: `${root}/src/lib.rs`, mode: 0o644, mtime: ZIP_FIXED_DATE}, `pub const NAME: &str = "${name}@${version}";\n`);
  if (CARGO_FIXTURES[name]![version]!.links)
    tar.entry({name: `${root}/build.rs`, mode: 0o644, mtime: ZIP_FIXED_DATE}, `fn main() {}\n`);
  tar.finalize();

  const chunks: Array<Buffer> = [];
  await new Promise((resolve, reject) => {
    tar.on(`data`, (chunk: Buffer) => chunks.push(chunk));
    tar.on(`end`, resolve);
    tar.on(`error`, reject);
  });

  const longPath = CARGO_FIXTURES[name]![version]!.longPath;
  if (longPath)
    chunks.unshift(makeGnuLongMember(`${root}/${longPath}`, `// long\n`));

  return zlib.gzipSync(Buffer.concat(chunks));
}

async function generateCargoIndexFile(name: string) {
  const versions = CARGO_FIXTURES[name];
  if (typeof versions === `undefined`)
    return null;

  const lines = await Promise.all(Object.entries(versions).map(async ([version, release]) => {
    const archive = release.badChecksum ? `not the archive` : await getCargoCrate(name, version);
    const cksum = crypto.createHash(`sha256`).update(archive).digest(`hex`);

    return JSON.stringify({
      name,
      vers: version,
      deps: (release.deps ?? []).map(dep => ({
        name: dep.name,
        req: dep.req,
        features: dep.features ?? [],
        optional: dep.optional ?? false,
        default_features: dep.defaultFeatures ?? true,
        target: dep.target ?? null,
        kind: dep.kind ?? `normal`,
        registry: null,
        package: dep.package ?? null,
      })),
      cksum,
      features: release.features ?? {},
      yanked: release.yanked ?? false,
      links: release.links ?? null,
      ...release.pubtime ? {pubtime: release.pubtime} : {},
      ...release.rustVersion ? {rust_version: release.rustVersion} : {},
    });
  }));

  return `${lines.join(`\n`)}\n`;
}

const PYPI_FIXTURES: Record<string, Record<string, PypiFixtureRelease>> = {
  [`pypi-no-deps`]: {
    [`1.0.0`]: {
      files: [{
        filename: `pypi_no_deps-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_no_deps-1.0.0-py3-none-any.whl`,
        uploadTime: `2023-01-01T00:00:00Z`,
      }, {
        // Deliberately newer than the wheel to ensure wheel selection takes precedence over sdist recency.
        filename: `pypi_no_deps-1.0.0.tar.gz`,
        packagetype: `sdist`,
        path: `/repositories/pypi/pypi_no_deps-1.0.0.tar.gz`,
        uploadTime: `2025-01-01T00:00:00Z`,
      }],
    },
    [`1.1.0`]: {
      files: [{
        filename: `pypi_no_deps-1.1.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_no_deps-1.1.0-py3-none-any.whl`,
        uploadTime: `2024-01-01T00:00:00Z`,
      }],
    },
  },
  [`pypi-one-dep`]: {
    [`1.0.0`]: {
      requiresDist: [
        `pypi-no-deps (>=1.0.0)`,
        `marker-only-dep (>=1.0.0); python_version < "3.0"`,
      ],
      files: [{
        filename: `pypi_one_dep-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_one_dep-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-06-01T00:00:00Z`,
      }],
    },
  },
  [`pypi-extra-provider`]: {
    [`1.0.0`]: {
      requiresDist: [
        `pypi-no-deps (>=1.0.0); extra == "feature"`,
        `pypi-entry-points (>=1.0.0); extra == "tools"`,
        `pypi-entry-points (>=1.0.0); extra == "Feature_Name"`,
      ],
      files: [{
        filename: `pypi_extra_provider-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_extra_provider-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-08-01T00:00:00Z`,
      }],
    },
  },
  [`pypi-extra-forwarder`]: {
    [`1.0.0`]: {
      requiresDist: [
        `pypi-extra-provider[feature] (>=1.0.0)`,
      ],
      files: [{
        filename: `pypi_extra_forwarder-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_extra_forwarder-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-08-02T00:00:00Z`,
      }],
    },
  },
  [`pypi-base-with-base-forwarder`]: {
    [`1.0.0`]: {
      requiresDist: [
        `pypi-extra-with-base (>=1.0.0)`,
      ],
      files: [{
        filename: `pypi_base_with_base_forwarder-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_base_with_base_forwarder-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-08-05T00:00:00Z`,
      }],
    },
  },
  [`pypi-extra-with-base-forwarder`]: {
    [`1.0.0`]: {
      requiresDist: [
        `pypi-extra-with-base[feature] (>=1.0.0)`,
      ],
      files: [{
        filename: `pypi_extra_with_base_forwarder-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_extra_with_base_forwarder-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-08-06T00:00:00Z`,
      }],
    },
  },
  [`pypi-extra-with-base-chain-forwarder`]: {
    [`1.0.0`]: {
      requiresDist: [
        `pypi-extra-with-base-forwarder (>=1.0.0)`,
      ],
      files: [{
        filename: `pypi_extra_with_base_chain_forwarder-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_extra_with_base_chain_forwarder-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-08-07T00:00:00Z`,
      }],
    },
  },
  [`pypi-extra-overrides-base`]: {
    [`1.0.0`]: {
      requiresDist: [
        `pypi-no-deps (==1.0.0)`,
        `pypi-no-deps (>=1.1.0); extra == "feature"`,
      ],
      files: [{
        filename: `pypi_extra_overrides_base-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_extra_overrides_base-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-08-03T00:00:00Z`,
      }],
    },
  },
  [`pypi-extra-narrows-base`]: {
    [`1.0.0`]: {
      requiresDist: [
        `pypi-no-deps (>=1.0.0)`,
        `pypi-no-deps (==1.0.0); extra == "feature"`,
      ],
      files: [{
        filename: `pypi_extra_narrows_base-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_extra_narrows_base-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-08-08T00:00:00Z`,
      }],
    },
  },
  [`pypi-extra-with-base`]: {
    [`1.0.0`]: {
      requiresDist: [
        `pypi-entry-points (>=1.0.0)`,
        `pypi-no-deps (>=1.0.0); extra == "feature"`,
      ],
      files: [{
        filename: `pypi_extra_with_base-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_extra_with_base-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-08-04T00:00:00Z`,
      }],
    },
  },
  [`pypi-platform-specific`]: {
    [`1.0.0`]: {
      files: [`cp312-cp312-macosx_11_0_arm64`, `cp312-cp312-macosx_10_12_x86_64`, `cp312-cp312-manylinux_2_17_x86_64.manylinux2014_x86_64`, `cp312-cp312-manylinux_2_17_aarch64.manylinux2014_aarch64`, `cp311-cp311-macosx_11_0_arm64`, `cp311-cp311-manylinux_2_17_x86_64`, `cp313-cp313-macosx_11_0_arm64`, `cp313-cp313-manylinux_2_17_x86_64`].map(tag => ({
        filename: `pypi_platform_specific-1.0.0-${tag}.whl`,
        packagetype: `bdist_wheel` as const,
        path: `/repositories/pypi/pypi_platform_specific-1.0.0-${tag}.whl`,
        uploadTime: `2024-01-01T00:00:00Z`,
      })),
    },
  },
  // Like charset-normalizer: one macOS wheel serving both arm64 and x64
  [`pypi-universal2`]: {
    [`1.0.0`]: {
      files: [`cp38-abi3-macosx_10_9_universal2`, `cp38-abi3-manylinux_2_17_x86_64.manylinux2014_x86_64`, `cp38-abi3-manylinux_2_17_aarch64.manylinux2014_aarch64`, `cp38-abi3-win_amd64`].map(tag => ({
        filename: `pypi_universal2-1.0.0-${tag}.whl`,
        packagetype: `bdist_wheel` as const,
        path: `/repositories/pypi/pypi_universal2-1.0.0-${tag}.whl`,
        uploadTime: `2024-01-01T00:00:00Z`,
      })),
    },
  },
  // Like pywin32: only Windows wheels, required behind a win32 marker
  [`pypi-windows-only`]: {
    [`1.0.0`]: {
      files: [`cp38-abi3-win_amd64`].map(tag => ({
        filename: `pypi_windows_only-1.0.0-${tag}.whl`,
        packagetype: `bdist_wheel` as const,
        path: `/repositories/pypi/pypi_windows_only-1.0.0-${tag}.whl`,
        uploadTime: `2024-01-01T00:00:00Z`,
      })),
    },
  },
  [`pypi-windows-dep`]: {
    [`1.0.0`]: {
      requiresDist: [
        `pypi-windows-only (>=1.0.0); sys_platform == "win32"`,
        `pypi-no-deps (>=1.0.0)`,
      ],
      files: [{
        filename: `pypi_windows_dep-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_windows_dep-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-01-01T00:00:00Z`,
      }],
    },
  },
  [`pypi-python-dep`]: {
    [`1.0.0`]: {
      requiresDist: [
        `pypi-no-deps (==1.0.0); python_version >= "3.13"`,
      ],
      files: [{
        filename: `pypi_python_dep-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_python_dep-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-01-01T00:00:00Z`,
      }],
    },
  },
  [`pypi-marker-deps`]: {
    [`1.0.0`]: {
      requiresDist: [
        `pypi-no-deps (==1.0.0); sys_platform == "darwin"`,
        `pypi-entry-points; sys_platform == "linux"`,
        `pypi-never (>=1.0.0); sys_platform == "win32"`,
        `pypi-old-python; python_version < "3.0"`,
      ],
      files: [{
        filename: `pypi_marker_deps-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_marker_deps-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-01-01T00:00:00Z`,
      }],
    },
  },
  [`pypi-age-gated`]: Object.fromEntries([[`1.0.0`, 30], [`1.1.0`, 10], [`1.2.0`, 0]].map(([version, days]) => [version, {
    files: [{
      filename: `pypi_age_gated-${version}-py3-none-any.whl`,
      packagetype: `bdist_wheel` as const,
      path: `/repositories/pypi/pypi_age_gated-${version}-py3-none-any.whl`,
      uploadTime: new Date(Date.now() - (days as number) * 24 * 3600 * 1000).toISOString(),
    }],
  }])),
  [`pypi-yanked`]: {
    [`1.0.0`]: {
      files: [{filename: `pypi_yanked-1.0.0-py3-none-any.whl`, packagetype: `bdist_wheel`, path: `/repositories/pypi/pypi_yanked-1.0.0-py3-none-any.whl`, uploadTime: `2024-01-01T00:00:00Z`}],
    },
    [`1.1.0`]: {
      files: [{filename: `pypi_yanked-1.1.0-py3-none-any.whl`, packagetype: `bdist_wheel`, path: `/repositories/pypi/pypi_yanked-1.1.0-py3-none-any.whl`, uploadTime: `2024-01-01T00:00:00Z`, yanked: true}],
    },
    [`2.0.0`]: {
      files: [{filename: `pypi_yanked-2.0.0-py3-none-any.whl`, packagetype: `bdist_wheel`, path: `/repositories/pypi/pypi_yanked-2.0.0-py3-none-any.whl`, uploadTime: `2024-01-01T00:00:00Z`, requiresPython: `<3.0`}],
    },
  },
  [`pypi-conflict-a`]: {
    [`1.0.0`]: {
      requiresDist: [`pypi-no-deps (==1.0.0)`],
      files: [{filename: `pypi_conflict_a-1.0.0-py3-none-any.whl`, packagetype: `bdist_wheel`, path: `/repositories/pypi/pypi_conflict_a-1.0.0-py3-none-any.whl`, uploadTime: `2024-01-01T00:00:00Z`}],
    },
    [`2.0.0`]: {
      requiresDist: [`pypi-no-deps (==1.1.0)`],
      files: [{filename: `pypi_conflict_a-2.0.0-py3-none-any.whl`, packagetype: `bdist_wheel`, path: `/repositories/pypi/pypi_conflict_a-2.0.0-py3-none-any.whl`, uploadTime: `2024-01-01T00:00:00Z`}],
    },
  },
  [`pypi-entry-points`]: {
    [`1.0.0`]: {
      files: [{
        filename: `pypi_entry_points-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_entry_points-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-07-01T00:00:00Z`,
      }],
    },
  },
  [`pypi-sdist-only`]: {
    [`1.0.0`]: {
      requiresDist: [`pypi-no-deps (>=1.0.0)`],
      files: [{
        filename: `pypi_sdist_only-1.0.0.tar.gz`,
        packagetype: `sdist`,
        path: `/repositories/pypi/pypi_sdist_only-1.0.0.tar.gz`,
        uploadTime: `2024-01-01T00:00:00Z`,
      }],
    },
  },
  [`pypi-sbom-licensed`]: {
    [`1.0.0`]: {
      metadata: [
        `Summary: A PyPI package with the metadata an SBOM reports`,
        `License-Expression: BSD-3-Clause`,
        `Project-URL: Homepage, https://example.org/pypi-sbom-licensed`,
      ],
      files: [{
        filename: `pypi_sbom_licensed-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_sbom_licensed-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-01-01T00:00:00Z`,
      }],
    },
  },
  [`pypi-bad-hash`]: {
    [`1.0.0`]: {
      files: [{
        filename: `pypi_bad_hash-1.0.0-py3-none-any.whl`,
        packagetype: `bdist_wheel`,
        path: `/repositories/pypi/pypi_bad_hash-1.0.0-py3-none-any.whl`,
        uploadTime: `2024-01-01T00:00:00Z`,
        sha256: `0000000000000000000000000000000000000000000000000000000000000000`,
      }],
    },
  },
};

export const validLogins = {
  fooUser: new Login(`foo-user`),
  barUser: new Login(`bar-user`),
  otpUser: new Login(`otp-user`, {otp: true}),
  otpUserWithNotice: new Login(`otp-user-with-notice`, {otp: true, notice: true}),
} as const;

let whitelist = new Map();
let recording: Array<Request> | null = null;

export function sortJson<T>(data: Iterable<T>): Array<T> {
  return miscUtils.sortMap(data, request => {
    return JSON.stringify(request);
  });
}

function serializeJsonWithEscapedAngles(data: unknown): string {
  return JSON.stringify(data)
    .replace(/</g, `\\u003c`)
    .replace(/>/g, `\\u003e`);
}

export const startRegistryRecording = async (
  fn: () => Promise<void>,
) => {
  const currentRecording: Array<Request> = [];
  recording = currentRecording;

  try {
    await fn();
    return currentRecording;
  } finally {
    recording = null;
  }
};

export const setPackageWhitelist = async (
  packages: Map<string, Set<string>>,
  fn: () => Promise<void>,
) => {
  whitelist = packages;
  try {
    await fn();
  } finally {
    whitelist = new Map();
  }
};

let packageRegistryPromise: Promise<PackageRegistry> | null = null;

export const getPackageRegistry = (): Promise<PackageRegistry> => {
  if (packageRegistryPromise)
    return packageRegistryPromise;

  return (packageRegistryPromise = (async () => {
    const packageRegistry = new Map();
    const packagesDir = npath.toPortablePath(`${require(`pkg-tests-fixtures`)}/packages`);

    for (const packageName of (await xfs.readdirPromise(packagesDir))) {
      const packageFile = ppath.join(packagesDir, packageName, Filename.manifest);
      const packageJson = await xfs.readJsonPromise(packageFile);

      const {name, version}: {name: string, version: string} = packageJson;
      if (name.startsWith(`git-`))
        continue;

      let packageEntry = packageRegistry.get(name);
      if (!packageEntry)
        packageRegistry.set(name, (packageEntry = new Map()));

      packageEntry.set(version, {
        path: ppath.dirname(packageFile),
        packageJson,
      });
    }

    return packageRegistry;
  })());
};

export const getPackageEntry = async (name: string): Promise<PackageEntry | undefined> => {
  const packageRegistry = await getPackageRegistry();

  return packageRegistry.get(name);
};

export const getPackageArchiveStream = async (name: string, version: string): Promise<Gzip> => {
  const packageEntry = await getPackageEntry(name);
  if (!packageEntry)
    throw new Error(`Unknown package "${name}"`);

  const packageVersionEntry = packageEntry.get(version);
  if (!packageVersionEntry)
    throw new Error(`Unknown version "${version}" for package "${name}"`);

  return fsUtils.packToStream(npath.toPortablePath(packageVersionEntry.path), {
    virtualPath: npath.toPortablePath(`/package`),
  });
};

export const getPackageArchivePath = async (name: string, version: string): Promise<PortablePath> => {
  const packageEntry = await getPackageEntry(name);
  if (!packageEntry)
    throw new Error(`Unknown package "${name}"`);

  const packageVersionEntry = packageEntry.get(version);
  if (!packageVersionEntry)
    throw new Error(`Unknown version "${version}" for package "${name}"`);

  const tmpDir = await xfs.mktempPromise();
  const archivePath = ppath.join(tmpDir, `${name}-${version}.tar.gz`);

  await fsUtils.packToFile(archivePath, npath.toPortablePath(packageVersionEntry.path), {
    virtualPath: npath.toPortablePath(`/package`),
  });

  return archivePath;
};

export const getPackageArchiveHash = async (
  name: string,
  version: string,
): Promise<string | Buffer> => {
  const archiveStream = await getPackageArchiveStream(name, version);
  const hash = crypto.createHash(`sha1`);

  await stream.promises.pipeline(archiveStream, hash);

  return hash.digest(`hex`);
};

export const getPackageHttpArchivePath = async (
  name: string,
  version: string,
): Promise<string> => {
  const packageEntry = await getPackageEntry(name);
  if (!packageEntry)
    throw new Error(`Unknown package "${name}"`);

  const packageVersionEntry = packageEntry.get(version);
  if (!packageVersionEntry)
    throw new Error(`Unknown version "${version}" for package "${name}"`);

  const localName = name.replace(/^@[^/]+\//, ``);

  const serverUrl = await startPackageServer();
  const archiveUrl = `${serverUrl}/${name}/-/${localName}-${version}.tgz`;

  return archiveUrl;
};

export const getPackageDirectoryPath = async (
  name: string,
  version: string,
): Promise<string> => {
  const packageEntry = await getPackageEntry(name);
  if (!packageEntry)
    throw new Error(`Unknown package "${name}"`);

  const packageVersionEntry = packageEntry.get(version);
  if (!packageVersionEntry)
    throw new Error(`Unknown version "${version}" for package "${name}"`);

  return packageVersionEntry.path;
};

interface StagedPackageEntry {
  id: string;
  packageName: string;
  version: string;
  tag: string;
  createdAt: string;
  actor: string;
  actorType: string;
  access: string;
  shasum: string;
}

const stagedPackages = new Map<string, StagedPackageEntry>();

// Dist-tags changed through the `/-/package/:name/dist-tags` endpoints, keyed
// by registry and package name. They only affect these endpoints (not the
// package metadata), so that tests changing them don't affect other tests.
const distTagOverrides = new Map<string, Record<string, string>>();

const getDistTagsKey = (registry: string | undefined, name: string) => {
  return `${registry ?? ``}:${name}`;
};

// Packuments changed through the requests `yarn npm deprecate` and `yarn npm
// unpublish` send (`null` once the whole package has been unpublished), keyed
// like the dist-tag overrides. Like them, they only affect the write endpoints
// (the packument fetched with `?write=true`, the requests modifying it) and the
// dist-tags endpoints, so that tests changing them don't affect other tests.
const packumentOverrides = new Map<string, Record<string, any> | null>();

// The tarballs deleted by `yarn npm unpublish`, keyed by registry and path
const deletedTarballs = new Set<string>();

const getDistTags = async (registry: string | undefined, name: string): Promise<Record<string, string> | null> => {
  const key = getDistTagsKey(registry, name);

  const override = distTagOverrides.get(key);
  if (typeof override !== `undefined`)
    return override;

  const packumentOverride = packumentOverrides.get(key);
  if (packumentOverride === null)
    return null;
  if (typeof packumentOverride !== `undefined`)
    return packumentOverride[`dist-tags`] ?? {};

  const packageEntry = await getPackageEntry(name);
  if (!packageEntry)
    return null;

  const versions = Array.from(packageEntry.keys());
  const firstVersionEntry = packageEntry.get(versions[0]!);

  return {
    latest: semver.maxSatisfying(versions, `*`)!,
    ...firstVersionEntry?.packageJson[`dist-tags`],
  };
};

const getPublishedVersions = async (registry: string | undefined, name: string): Promise<Array<string> | null> => {
  const packumentOverride = packumentOverrides.get(getDistTagsKey(registry, name));
  if (packumentOverride === null)
    return null;
  if (typeof packumentOverride !== `undefined`)
    return Object.keys(packumentOverride.versions ?? {});

  const packageEntry = await getPackageEntry(name);
  if (!packageEntry)
    return null;

  return Array.from(packageEntry.keys());
};

// The manifest of a package version, as listed in its packument
const getRegistryVersionManifest = async (name: string, version: string, packageJson: Record<string, any>) => {
  const localName = name.replace(/^@[^/]+\//, ``);
  const {npmUser, attestations} = getTrustEvidenceFields(name, version);

  return Object.assign({}, packageJson, {
    ...npmUser && {_npmUser: npmUser},
    dist: {
      shasum: await getPackageArchiveHash(name, version),
      tarball: (localName === `unconventional-tarball` || localName === `private-unconventional-tarball`)
        ? (await getPackageHttpArchivePath(name, version)).replace(`/-/`, `/tralala/`)
        : await getPackageHttpArchivePath(name, version),
      ...attestations && {attestations},
    },
  });
};

// Revisions follow the CouchDB format (`<number of updates>-<hash>`), and are
// deterministic so that tests can tell which one a request was sent with
const getPackumentRevision = (key: string, generation: number) => {
  return `${generation}-${crypto.createHash(`md5`).update(`${key}:${generation}`).digest(`hex`)}`;
};

// The packument as stored by the registry, which is what it returns to the
// `?write=true` requests: with its revision, and including the changes made
// through the write and dist-tags endpoints.
const getWritePackument = async (registry: string | undefined, name: string): Promise<Record<string, any> | null> => {
  const key = getDistTagsKey(registry, name);

  const distTags = await getDistTags(registry, name);
  if (distTags === null)
    return null;

  const packumentOverride = packumentOverrides.get(key);
  if (packumentOverride)
    return {...packumentOverride, [`dist-tags`]: distTags};

  const packageEntry = await getPackageEntry(name);
  invariant(packageEntry, `This can only exist`);

  const versions = Array.from(packageEntry.keys());

  return {
    _id: name,
    _rev: getPackumentRevision(key, 1),
    name,
    [`dist-tags`]: distTags,
    versions: Object.fromEntries(await Promise.all(versions.map(async version => {
      return [version, await getRegistryVersionManifest(name, version, packageEntry.get(version)!.packageJson)];
    }))),
    time: {
      created: DEFAULT_PACKAGE_TIME,
      modified: DEFAULT_PACKAGE_TIME,
      ...Object.fromEntries(versions.map(version => [version, DEFAULT_PACKAGE_TIME])),
      ...RELEASE_DATE_PACKAGES[name],
    },
  };
};

// Stores a new revision of the packument (`null` to unpublish the package);
// its dist-tags replace those changed through the dist-tags endpoints
const setWritePackument = (registry: string | undefined, name: string, packument: Record<string, any> | null) => {
  const key = getDistTagsKey(registry, name);

  packumentOverrides.set(key, packument && {
    ...packument,
    _rev: getPackumentRevision(key, parseInt(packument._rev, 10) + 1),
  });

  distTagOverrides.delete(key);
};

const packageServerUrls: {
  http: Promise<string> | null;
  https: Promise<string> | null;
} = {http: null, https: null};

export const startPackageServer = ({type}: {type: keyof typeof packageServerUrls} = {type: `http`}): Promise<string> => {
  const serverUrl = packageServerUrls[type];
  if (serverUrl !== null)
    return serverUrl;

  const applyOtpValidation = (req: IncomingMessage, res: ServerResponse, user: Login) => {
    const otp = req.headers[`npm-otp`];
    if (user.npmOtpToken === null || otp === user.npmOtpToken)
      return true;

    res.writeHead(401, {
      [`Content-Type`]: `application/json`,
      [`www-authenticate`]: `OTP`,
      ...user.npmOtpNotice && {
        [`npm-notice`]: user.npmOtpNotice,
      },
    });

    res.end();
    return false;
  };

  const processors: {[requestType in RequestType]: (parsedRequest: Request, request: IncomingMessage, response: ServerResponse) => Promise<void>} = {
    async [RequestType.PackageInfo](parsedRequest, _, response) {
      if (parsedRequest.type !== RequestType.PackageInfo)
        throw new Error(`Assertion failed: Invalid request type`);

      const {scope, localName} = parsedRequest;
      const name = scope ? `${scope}/${localName}` : localName;

      const packageEntry = await getPackageEntry(name);
      if (!packageEntry) {
        processError(response, 404, `Package not found: ${name}`);
        return;
      }

      let versions = Array.from(packageEntry.keys());

      const whitelistedVersions = whitelist.get(name);
      if (whitelistedVersions)
        versions = versions.filter(version => whitelistedVersions.has(version));

      const allDistTags = versions.map(version => {
        const packageVersionEntry = packageEntry.get(version);
        invariant(packageVersionEntry, `This can only exist`);

        return packageVersionEntry!.packageJson[`dist-tags`];
      });

      const distTags = allDistTags[0];

      // If a package defines dist-tags, all of its versions must define the same dist-tags
      for (const versionDistTags of allDistTags.slice(1))
        assert.deepStrictEqual(versionDistTags, distTags);

      if (typeof distTags === `object` && distTags !== null && !Object.hasOwn(distTags, `latest`))
        throw new Error(`Assertion failed: The package "${name}" must define a "latest" dist-tag too if it defines any dist-tags`);

      const serialize = localName.endsWith(`-escaped`)
        ? serializeJsonWithEscapedAngles
        : JSON.stringify;

      const time = {
        created: DEFAULT_PACKAGE_TIME,
        modified: DEFAULT_PACKAGE_TIME,
        ...Object.fromEntries(versions.map(version => [version, DEFAULT_PACKAGE_TIME])),
        ...RELEASE_DATE_PACKAGES[name],
      };

      const data = serialize({
        name,
        versions: Object.assign(
          {},
          ...(await Promise.all(
            versions.map(async version => {
              const packageVersionEntry = packageEntry.get(version);
              invariant(packageVersionEntry, `This can only exist`);

              return {
                [version as string]: await getRegistryVersionManifest(name, version, packageVersionEntry!.packageJson),
              };
            }),
          )),
        ),
        ...(!name.startsWith(`no-time-`) ? {time} : {}),
        [`dist-tags`]: {
          latest: semver.maxSatisfying(versions, `*`),
          ...distTags,
        },
      });

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(data);
    },

    async [RequestType.PackageVersion](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.PackageVersion)
        throw new Error(`Assertion failed: Invalid request type`);

      const {scope, localName, version} = parsedRequest;
      const name = scope ? `${scope}/${localName}` : localName;

      if (parsedRequest.registry === `jsr` && scope !== `jsr`) {
        processError(response, 404, `Package not found: ${name}`);
        return;
      }

      if (parsedRequest.registry !== `jsr` && scope === `jsr`) {
        processError(response, 404, `Package not found: ${name}`);
        return;
      }

      const packageEntry = await getPackageEntry(name);
      if (!packageEntry) {
        processError(response, 404, `Package not found: ${name}`);
        return;
      }

      const packageVersionEntry = packageEntry.get(version);
      invariant(packageVersionEntry, `This can only exist`);

      const serialize = localName.endsWith(`-escaped`)
        ? serializeJsonWithEscapedAngles
        : JSON.stringify;

      const data = serialize(await getRegistryVersionManifest(name, version, packageVersionEntry!.packageJson));

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(data);
    },

    async [RequestType.PypiSimpleProject](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.PypiSimpleProject)
        throw new Error(`Assertion failed: Invalid request type`);

      if (parsedRequest.flavor === `simple-auth` && request.headers.authorization !== `Bearer ${PYPI_AUTH_TOKEN}`) {
        processError(response, 401, `Unauthorized`);
        return;
      }

      const name = parsedRequest.packageName.toLowerCase().replace(/[-_.]+/g, `-`);
      const project = PYPI_FIXTURES[name];
      if (!project) {
        processError(response, 404, `PyPI package not found: ${name}`);
        return;
      }

      const serverUrl = await startPackageServer();
      const authPrefix = parsedRequest.flavor === `simple-auth` ? `/auth` : ``;
      const withMetadata = parsedRequest.flavor !== `simple-nometa`;

      const files = await Promise.all(Object.values(project).flatMap(release => release.files.map(async file => ({
        filename: file.filename,
        url: `${serverUrl}${authPrefix}${file.path}`,
        requiresPython: file.requiresPython ?? null,
        uploadTime: file.uploadTime,
        yanked: file.yanked ?? false,
        metadata: withMetadata && file.packagetype === `bdist_wheel`,
        sha256: file.sha256 ?? await getPypiFileSha256(file),
      }))));

      const accept = request.headers.accept ?? ``;

      if (parsedRequest.flavor !== `simple-html` && accept.includes(`application/vnd.pypi.simple.v1+json`)) {
        response.writeHead(200, {[`Content-Type`]: `application/vnd.pypi.simple.v1+json`});
        response.end(JSON.stringify({
          meta: {[`api-version`]: `1.1`},
          name,
          files: files.map(file => ({
            filename: file.filename,
            url: file.url,
            hashes: file.sha256 ? {sha256: file.sha256} : {},
            [`requires-python`]: file.requiresPython,
            [`upload-time`]: file.uploadTime,
            yanked: file.yanked,
            [`core-metadata`]: file.metadata ? {} : false,
          })),
        }));
        return;
      }

      const escape = (value: string) => value.replace(/&/g, `&amp;`).replace(/</g, `&lt;`).replace(/>/g, `&gt;`).replace(/"/g, `&quot;`);

      const anchors = files.map(file => {
        const href = file.sha256 ? `${file.url}#sha256=${file.sha256}` : file.url;
        const attributes = [`href="${escape(href)}"`];
        if (file.requiresPython)
          attributes.push(`data-requires-python="${escape(file.requiresPython)}"`);
        if (file.yanked)
          attributes.push(`data-yanked=""`);
        if (file.metadata)
          attributes.push(`data-core-metadata="true"`);
        return `<a ${attributes.join(` `)}>${escape(file.filename)}</a><br/>`;
      });

      response.writeHead(200, {[`Content-Type`]: `text/html`});
      response.end(`<!DOCTYPE html><html><body><h1>Links for ${name}</h1>${anchors.join(`\n`)}</body></html>`);
    },

    async [RequestType.PypiProjectInfo](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.PypiProjectInfo)
        throw new Error(`Assertion failed: Invalid request type`);

      const project = PYPI_FIXTURES[parsedRequest.packageName];
      if (!project) {
        processError(response, 404, `PyPI package not found: ${parsedRequest.packageName}`);
        return;
      }

      const serverUrl = await startPackageServer();

      const releases = Object.fromEntries(Object.entries(project).map(([version, release]) => {
        return [version, release.files.map(file => ({
          filename: file.filename,
          packagetype: file.packagetype,
          url: `${serverUrl}${file.path}`,
          upload_time_iso_8601: file.uploadTime,
        }))];
      }));

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(JSON.stringify({
        info: {
          name: parsedRequest.packageName,
        },
        releases,
      }));
    },

    async [RequestType.PypiVersionInfo](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.PypiVersionInfo)
        throw new Error(`Assertion failed: Invalid request type`);

      const project = PYPI_FIXTURES[parsedRequest.packageName];
      const release = project?.[parsedRequest.version];

      if (!project || !release) {
        processError(response, 404, `PyPI package not found: ${parsedRequest.packageName}@${parsedRequest.version}`);
        return;
      }

      const serverUrl = await startPackageServer();

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(JSON.stringify({
        info: {
          name: parsedRequest.packageName,
          version: parsedRequest.version,
          requires_dist: release.requiresDist,
        },
        urls: release.files.map(file => ({
          filename: file.filename,
          packagetype: file.packagetype,
          url: `${serverUrl}${file.path}`,
          upload_time_iso_8601: file.uploadTime,
        })),
      }));
    },

    async [RequestType.PackageTarball](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.PackageTarball)
        throw new Error(`Assertion failed: Invalid request type`);

      const {scope, localName, version} = parsedRequest;
      const name = scope ? `${scope}/${localName}` : localName;

      const packageEntry = await getPackageEntry(name);
      if (!packageEntry) {
        processError(response, 404, `Package not found: ${name}`);
        return;
      }

      const packageVersionEntry = packageEntry.get(version!);
      if (!packageVersionEntry) {
        processError(response, 404, `Package not found: ${name}@${version}`);
        return;
      }

      response.writeHead(200, {
        [`Content-Type`]: `application/octet-stream`,
        [`Transfer-Encoding`]: `chunked`,
      });

      await stream.promises.pipeline(
        fsUtils.packToStream(npath.toPortablePath(packageVersionEntry.path), {virtualPath: npath.toPortablePath(`/package`)}),
        response,
      );
    },

    async [RequestType.Whoami](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.Whoami)
        throw new Error(`Assertion failed: Invalid request type`);

      const data = JSON.stringify({
        username: parsedRequest.login.username,
      });

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(data);
    },

    async [RequestType.Login](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.Login)
        throw new Error(`Assertion failed: Invalid request type`);

      const user = [...Object.values(validLogins)].find(user => {
        return user.username === parsedRequest.username;
      });

      if (typeof user === `undefined`) {
        processError(response, 401, `Unauthorized`);
        return;
      }

      if (!applyOtpValidation(request, response, user))
        return;

      let rawData = ``;

      request.on(`data`, chunk => rawData += chunk);
      request.on(`end`, () => {
        let body;
        try {
          body = JSON.parse(rawData);
        } catch {
          return processError(response, 401, `Unauthorized`);
        }

        if (body.name !== user.username || body.password !== user.password)
          return processError(response, 401, `Unauthorized`);

        const data = JSON.stringify({token: user.npmAuthToken});

        response.writeHead(200, {[`Content-Type`]: `application/json`});

        return response.end(data);
      });
    },

    async [RequestType.Repository](parsedRequest, request, response) {
      if (await serveDynamicPypiArtifact(request, response))
        return;

      staticServer(request as any, response as any, finalhandler(request, response));
    },

    async [RequestType.Publish](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.Publish)
        throw new Error(`Assertion failed: Invalid request type`);

      const {registry, scope, localName} = parsedRequest;
      const name = scope ? `${scope}/${localName}` : localName;

      let rawData = ``;

      request.on(`data`, chunk => rawData += chunk);
      request.on(`end`, () => {
        let body;
        try {
          body = JSON.parse(rawData);
        } catch {
          return processError(response, 401, `Invalid`);
        }

        // Like on the npm registry, the publish endpoint also takes updates
        // of the packument (such as `yarn npm deprecate` sends): they come
        // with the revision they update, and without tarballs
        if (typeof body._rev === `string` && typeof body._attachments === `undefined`)
          return void updatePackument(registry, name, body._rev, body, response);

        if (typeof body.readme !== `string` && name === `readme-required`)
          return processError(response, 400, `Missing readme`);

        const [version] = Object.keys(body.versions);
        if (!body.versions[version!].gitHead && name === `githead-required`)
          return processError(response, 400, `Missing gitHead`);

        if (typeof body.versions[version!].gitHead !== `undefined` && name === `githead-forbidden`)
          return processError(response, 400, `Unexpected gitHead`);

        if (name === `provenance-required`) {
          try {
            const bundle = JSON.parse(body._attachments[`${name}-${version}.sigstore`].data);
            sigstore.verify(bundle);
          } catch (error) {
            return processError(response, 400, (error as Error).message);
          }
        }

        response.writeHead(200, {[`Content-Type`]: `application/json`});
        return response.end(rawData);
      });
    },

    async [RequestType.StageList](parsedRequest, _, response) {
      if (parsedRequest.type !== RequestType.StageList)
        throw new Error(`Assertion failed: Invalid request type`);

      const {packageFilter, page, perPage} = parsedRequest;

      let items = [...stagedPackages.values()];
      if (packageFilter)
        items = items.filter(item => item.packageName === packageFilter);

      const total = items.length;
      const paginatedItems = items.slice(page * perPage, (page + 1) * perPage);

      const data = JSON.stringify({items: paginatedItems, page, perPage, total});
      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(data);
    },

    async [RequestType.StageApprove](parsedRequest, _, response) {
      if (parsedRequest.type !== RequestType.StageApprove)
        throw new Error(`Assertion failed: Invalid request type`);

      const {stageId} = parsedRequest;

      if (!stagedPackages.has(stageId)) {
        processError(response, 404, `Stage ID not found: ${stageId}`);
        return;
      }

      stagedPackages.delete(stageId);

      const data = JSON.stringify({message: `Package version approved and published successfully.`});
      response.writeHead(201, {[`Content-Type`]: `application/json`});
      response.end(data);
    },

    async [RequestType.StageReject](parsedRequest, _, response) {
      if (parsedRequest.type !== RequestType.StageReject)
        throw new Error(`Assertion failed: Invalid request type`);

      const {stageId} = parsedRequest;

      if (!stagedPackages.has(stageId)) {
        processError(response, 404, `Stage ID not found: ${stageId}`);
        return;
      }

      stagedPackages.delete(stageId);

      response.writeHead(204);
      response.end();
    },

    async [RequestType.StagePublish](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.StagePublish)
        throw new Error(`Assertion failed: Invalid request type`);

      const {scope, localName} = parsedRequest;
      const name = scope ? `${scope}/${localName}` : localName;

      let rawData = ``;

      request.on(`data`, chunk => rawData += chunk);
      request.on(`end`, () => {
        let body;
        try {
          body = JSON.parse(rawData);
        } catch {
          return processError(response, 400, `Invalid JSON`);
        }

        const [version] = Object.keys(body.versions);
        if (!version)
          return processError(response, 400, `Missing package version`);

        const tag = Object.keys(body[`dist-tags`])[0] || `latest`;
        const shasum = body.versions[version]?.dist?.shasum || ``;

        const stageId = uuidv5(`${name}-${version}-${Date.now()}`, `06030d6c-8c43-412a-ad0a-787f1fb9e31e`);

        stagedPackages.set(stageId, {
          id: stageId,
          packageName: name,
          version,
          tag,
          createdAt: new Date().toISOString(),
          actor: `test-user`,
          actorType: `user`,
          access: body.access || `public`,
          shasum,
        });

        const data = JSON.stringify({message: `Package version staged successfully.`, stageId});
        response.writeHead(201, {[`Content-Type`]: `application/json`});
        return response.end(data);
      });
    },

    async [RequestType.DistTagList](parsedRequest, _, response) {
      if (parsedRequest.type !== RequestType.DistTagList)
        throw new Error(`Assertion failed: Invalid request type`);

      const {registry, scope, localName} = parsedRequest;
      const name = scope ? `${scope}/${localName}` : localName;

      const distTags = await getDistTags(registry, name);
      if (distTags === null) {
        processError(response, 404, `Package not found: ${name}`);
        return;
      }

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(JSON.stringify(distTags));
    },

    async [RequestType.DistTagAdd](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.DistTagAdd)
        throw new Error(`Assertion failed: Invalid request type`);

      const {registry, scope, localName, tag} = parsedRequest;
      const name = scope ? `${scope}/${localName}` : localName;

      let rawData = ``;

      request.on(`data`, chunk => rawData += chunk);
      request.on(`end`, () => void (async () => {
        let version;
        try {
          version = JSON.parse(rawData);
        } catch {
          return processError(response, 400, `Invalid`);
        }

        const distTags = await getDistTags(registry, name);
        if (distTags === null)
          return sendJsonError(response, 404, `Package not found: ${name}`);

        const publishedVersions = await getPublishedVersions(registry, name);
        if (typeof version !== `string` || !publishedVersions?.includes(version))
          return sendJsonError(response, 404, `Version not found: ${name}@${version}`);

        distTagOverrides.set(getDistTagsKey(registry, name), {...distTags, [tag]: version});

        response.writeHead(200, {[`Content-Type`]: `application/json`});
        return response.end(JSON.stringify({ok: `dist-tags updated`}));
      })());
    },

    async [RequestType.DistTagRemove](parsedRequest, _, response) {
      if (parsedRequest.type !== RequestType.DistTagRemove)
        throw new Error(`Assertion failed: Invalid request type`);

      const {registry, scope, localName, tag} = parsedRequest;
      const name = scope ? `${scope}/${localName}` : localName;

      const distTags = await getDistTags(registry, name);
      if (distTags === null) {
        processError(response, 404, `Package not found: ${name}`);
        return;
      }

      if (!Object.hasOwn(distTags, tag)) {
        processError(response, 404, `Tag not found: ${tag}`);
        return;
      }

      const {[tag]: _removed, ...remainingDistTags} = distTags;
      distTagOverrides.set(getDistTagsKey(registry, name), remainingDistTags);

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(JSON.stringify({ok: `dist-tags updated`}));
    },

    async [RequestType.PackumentGet](parsedRequest, _, response) {
      if (parsedRequest.type !== RequestType.PackumentGet)
        throw new Error(`Assertion failed: Invalid request type`);

      const {registry, scope, localName} = parsedRequest;
      const name = scope ? `${scope}/${localName}` : localName;

      const packument = await getWritePackument(registry, name);
      if (packument === null) {
        processError(response, 404, `Package not found: ${name}`);
        return;
      }

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(JSON.stringify(packument));
    },

    async [RequestType.PackumentUpdate](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.PackumentUpdate)
        throw new Error(`Assertion failed: Invalid request type`);

      const {registry, scope, localName, rev} = parsedRequest;
      const name = scope ? `${scope}/${localName}` : localName;

      let rawData = ``;

      request.on(`data`, chunk => rawData += chunk);
      request.on(`end`, () => {
        let body;
        try {
          body = JSON.parse(rawData);
        } catch {
          return sendJsonError(response, 400, `Invalid JSON`);
        }

        return void updatePackument(registry, name, rev, body, response);
      });
    },

    async [RequestType.PackageUnpublish](parsedRequest, _, response) {
      if (parsedRequest.type !== RequestType.PackageUnpublish)
        throw new Error(`Assertion failed: Invalid request type`);

      const {registry, scope, localName, rev} = parsedRequest;
      const name = scope ? `${scope}/${localName}` : localName;

      const packument = await getWritePackument(registry, name);
      if (packument === null) {
        sendJsonError(response, 404, `Package not found: ${name}`);
        return;
      }

      if (rev !== packument._rev) {
        sendJsonError(response, 409, `Document update conflict`);
        return;
      }

      setWritePackument(registry, name, null);

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(JSON.stringify({ok: `package unpublished`}));
    },

    async [RequestType.TarballDelete](parsedRequest, _, response) {
      if (parsedRequest.type !== RequestType.TarballDelete)
        throw new Error(`Assertion failed: Invalid request type`);

      const {registry, scope, localName, filename, rev} = parsedRequest;
      const name = scope ? `${scope}/${localName}` : localName;

      const packument = await getWritePackument(registry, name);
      if (packument === null) {
        sendJsonError(response, 404, `Package not found: ${name}`);
        return;
      }

      if (rev !== packument._rev) {
        sendJsonError(response, 409, `Document update conflict`);
        return;
      }

      const tarballKey = `${getDistTagsKey(registry, name)}/${filename}`;
      const version = filename.startsWith(`${localName}-`) && filename.endsWith(`.tgz`)
        ? filename.slice(localName.length + 1, -`.tgz`.length)
        : null;

      const packageEntry = await getPackageEntry(name);
      if (version === null || !packageEntry?.has(version) || deletedTarballs.has(tarballKey)) {
        sendJsonError(response, 404, `Tarball not found: ${filename}`);
        return;
      }

      // Clients must remove the version from the packument first
      if (Object.hasOwn(packument.versions ?? {}, version)) {
        sendJsonError(response, 400, `The tarball of ${name}@${version} can't be deleted while this version is published`);
        return;
      }

      deletedTarballs.add(tarballKey);
      setWritePackument(registry, name, packument);

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(JSON.stringify({ok: `tarball deleted`}));
    },

    async [RequestType.BulkAdvisories](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.BulkAdvisories)
        throw new Error(`Assertion failed: Invalid request type`);

      let rawData = ``;

      request.on(`data`, chunk => rawData += chunk);
      request.on(`end`, () => {
        let body;
        try {
          body = JSON.parse(rawData);
        } catch {
          return processError(response, 401, `Invalid`);
        }

        t.assertWithErrors(body, t.isRecord(t.isArray(t.isString())));

        const result = Object.create(null);
        for (const [packageName, versions] of Object.entries(body)) {
          const advisories = [];

          for (const advisory of ADVISORIES.get(packageName) ?? [])
            if (versions.some(version => semverUtils.satisfiesWithPrereleases(version, advisory.vulnerable_versions)))
              advisories.push(advisory);

          if (advisories.length > 0) {
            result[packageName] = advisories;
          }
        }

        response.writeHead(200, {[`Content-Type`]: `application/json`});
        return response.end(JSON.stringify(result));
      });
    },

    async [RequestType.NodeDistIndex](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.NodeDistIndex)
        throw new Error(`Assertion failed: Invalid request type`);

      // The unofficial builds lag behind the releases: the latest one hasn't
      // been built for musl systems yet.
      const data = parsedRequest.unofficial ? [
        {version: `22.0.0`, files: [`linux-x64-glibc-217`]},
        {version: `21.0.0`, files: [`linux-arm64-musl`, `linux-x64-musl`]},
        {version: `20.0.0`, files: [`linux-arm64-musl`, `linux-x64-musl`]},
      ] : [
        {version: `22.0.0`},
        {version: `21.0.0`},
        {version: `20.0.0`},
      ];

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(JSON.stringify(data));
    },

    async [RequestType.NodeDistTarball](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.NodeDistTarball)
        throw new Error(`Assertion failed: Invalid request type`);

      if (parsedRequest.unofficial && parsedRequest.version === `22.0.0`) {
        response.writeHead(404);
        response.end();
        return;
      }

      nodeDistDownloadCounts.set(parsedRequest.name, getNodeDistDownloadCount(parsedRequest.name) + 1);

      response.writeHead(200, {[`Content-Type`]: `application/octet-stream`});

      // The Windows builds are only distributed as zip archives; they're
      // only installed, never run, so their binary is just a placeholder
      if (parsedRequest.zip) {
        response.end(buildZipFromEntries([{
          name: `${parsedRequest.name}/node.exe` as PortablePath,
          data: Buffer.from(parsedRequest.name),
          mode: 0o755,
        }]));
        return;
      }

      const tar = tarStream.pack();
      tar.entry({name: `${parsedRequest.name}/bin/node`, mode: 0o755}, `#!/usr/bin/env bash\necho "${parsedRequest.name}"\n`);
      tar.finalize();

      const gzip = zlib.createGzip();

      stream.pipeline(tar, gzip, response, () => {});
    },

    async [RequestType.PythonLatestRelease](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.PythonLatestRelease)
        throw new Error(`Assertion failed: Invalid request type`);

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(JSON.stringify({
        version: 1,
        tag: PYTHON_LATEST_TAG,
        release_url: `https://example.org/releases/tag/${PYTHON_LATEST_TAG}`,
        asset_url_prefix: `https://example.org/releases/download/${PYTHON_LATEST_TAG}`,
      }));
    },

    async [RequestType.CargoIndexConfig](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.CargoIndexConfig)
        throw new Error(`Assertion failed: Invalid request type`);

      const serverUrl = await startPackageServer();

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(JSON.stringify({dl: `${serverUrl}/cargo/api/v1/crates`, api: serverUrl}));
    },

    async [RequestType.CargoIndexFile](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.CargoIndexFile)
        throw new Error(`Assertion failed: Invalid request type`);

      const indexFile = await generateCargoIndexFile(parsedRequest.name);
      if (indexFile === null) {
        processError(response, 404, `Crate not found: ${parsedRequest.name}`);
        return;
      }

      const etag = `"${crypto.createHash(`sha256`).update(indexFile).digest(`hex`)}"`;
      if (request.headers[`if-none-match`] === etag) {
        response.writeHead(304, {[`ETag`]: etag});
        response.end();
        return;
      }

      response.writeHead(200, {[`Content-Type`]: `text/plain`, [`ETag`]: etag});
      response.end(indexFile);
    },

    async [RequestType.CargoCrateDownload](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.CargoCrateDownload)
        throw new Error(`Assertion failed: Invalid request type`);

      if (typeof CARGO_FIXTURES[parsedRequest.name]?.[parsedRequest.version] === `undefined`) {
        processError(response, 404, `Crate not found: ${parsedRequest.name}@${parsedRequest.version}`);
        return;
      }

      cargoDownloadRequests.push(`${parsedRequest.name}@${parsedRequest.version}`);

      response.writeHead(200, {[`Content-Type`]: `application/gzip`});
      response.end(await getCargoCrate(parsedRequest.name, parsedRequest.version));
    },

    async [RequestType.PythonSums](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.PythonSums)
        throw new Error(`Assertion failed: Invalid request type`);

      const versions = PYTHON_RELEASES[parsedRequest.tag];
      if (typeof versions === `undefined`) {
        processError(response, 404, `Python release not found: ${parsedRequest.tag}`);
        return;
      }

      const lines: Array<string> = [];

      for (const version of versions) {
        for (const triple of PYTHON_TRIPLES) {
          const filename = `cpython-${version}+${parsedRequest.tag}-${triple}-install_only_stripped.tar.gz`;
          const checksum = crypto.createHash(`sha256`).update(await getFakePythonTarball(version, triple)).digest(`hex`);

          lines.push(`${checksum}  ${filename}\n`);
        }
      }

      response.writeHead(200, {[`Content-Type`]: `text/plain`});
      response.end(lines.join(``));
    },

    async [RequestType.PythonTarball](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.PythonTarball)
        throw new Error(`Assertion failed: Invalid request type`);

      const match = parsedRequest.filename.match(/^cpython-([^+]+)\+([0-9]+)-(.+)-install_only_stripped\.tar\.gz$/);
      if (!match || match[2] !== parsedRequest.tag || !PYTHON_RELEASES[parsedRequest.tag]?.includes(match[1]!) || !PYTHON_TRIPLES.includes(match[3]!)) {
        processError(response, 404, `Python build not found: ${parsedRequest.filename}`);
        return;
      }

      response.writeHead(200, {[`Content-Type`]: `application/octet-stream`});
      response.end(await getFakePythonTarball(match[1]!, match[3]!));
    },

    async [RequestType.OtelTraces](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.OtelTraces)
        throw new Error(`Assertion failed: Invalid request type`);

      const chunks: Array<Buffer> = [];

      request.on(`data`, chunk => {
        chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
      });

      request.on(`end`, () => {
        const body = Buffer.concat(chunks).toString();

        try {
          parsedRequest.body = JSON.parse(body);
        } catch {
          parsedRequest.body = body;
        }

        response.writeHead(200, {[`Content-Type`]: `application/json`});
        response.end(`{}`);
      });
    },

    async [RequestType.YarnSwitchInfo](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.YarnSwitchInfo)
        throw new Error(`Assertion failed: Invalid request type`);

      const {platform} = parsedRequest;
      const name = `@yarnpkg/yarn-${platform}`;
      const serverUrl = await startPackageServer();

      // Return package info with available versions
      const data = JSON.stringify({
        name,
        versions: {
          [`6.0.0`]: {
            name,
            version: `6.0.0`,
            bin: {yarn: `yarn-bin`},
            dist: {
              shasum: `fake-shasum-6.0.0`,
              tarball: `${serverUrl}/@yarnpkg/yarn-${platform}/-/yarn-${platform}-6.0.0.tgz`,
            },
          },
        },
        [`dist-tags`]: {
          latest: `6.0.0`,
        },
      });

      response.writeHead(200, {[`Content-Type`]: `application/json`});
      response.end(data);
    },

    async [RequestType.YarnSwitchTarball](parsedRequest, request, response) {
      if (parsedRequest.type !== RequestType.YarnSwitchTarball)
        throw new Error(`Assertion failed: Invalid request type`);

      const {platform, version} = parsedRequest;

      const fakeYarnBin = await getFakeYarnBinary(version);

      response.writeHead(200, {
        [`Content-Type`]: `application/octet-stream`,
        [`Transfer-Encoding`]: `chunked`,
      });

      // Create a fake yarn binary tarball that contains:
      // - package/package.json with bin entry
      // - package/yarn-bin (executable that outputs version info)
      const tar = tarStream.pack();

      // Add package.json
      const packageJson = JSON.stringify({
        name: `@yarnpkg/yarn-${platform}`,
        version,
        bin: {yarn: `yarn-bin`},
      });
      tar.entry({name: `package/package.json`}, packageJson);

      tar.entry({name: `package/yarn-bin`, mode: 0o755}, fakeYarnBin);

      tar.finalize();

      const gzip = zlib.createGzip();
      stream.pipeline(tar, gzip, response, () => {});
    },
  };

  const sendError = (res: ServerResponse, statusCode: number, errorMessage: string): void => {
    res.writeHead(statusCode);
    res.end(errorMessage);
  };

  const processError = (res: ServerResponse, statusCode: number, errorMessage: string): void => {
    if (statusCode !== 404 && statusCode !== 401)
      console.error(errorMessage);

    sendError(res, statusCode, errorMessage);
  };

  const sendJsonError = (res: ServerResponse, statusCode: number, error: string): void => {
    res.writeHead(statusCode, {[`Content-Type`]: `application/json`});
    res.end(JSON.stringify({error}));
  };

  // Stores a packument sent back by `yarn npm deprecate` or `yarn npm
  // unpublish`, once checked that it only changes what the registry lets
  // clients change: the deprecation of the versions, which versions remain
  // (as long as their tarballs are deleted afterwards), and the dist-tags.
  const updatePackument = async (registry: string | undefined, name: string, rev: string, body: any, response: ServerResponse) => {
    try {
      const packument = await getWritePackument(registry, name);
      if (packument === null)
        return sendJsonError(response, 404, `Package not found: ${name}`);

      if (rev !== packument._rev || body._rev !== packument._rev)
        return sendJsonError(response, 409, `Document update conflict`);

      if (body.name !== name)
        return sendJsonError(response, 400, `Unexpected package name: ${body.name}`);

      const versions: Record<string, any> = {};

      for (const [version, manifest] of Object.entries<any>(body.versions ?? {})) {
        if (!Object.hasOwn(packument.versions, version))
          return sendJsonError(response, 400, `New versions must be published with their tarball: ${name}@${version}`);

        const {deprecated: _currentDeprecated, ...current} = packument.versions[version];
        const {deprecated, ...next} = manifest;

        if (!isDeepStrictEqual(next, current))
          return sendJsonError(response, 400, `Published versions can't be modified: ${name}@${version}`);

        // Like on the npm registry, an empty message removes the deprecation
        versions[version] = deprecated ? manifest : next;
      }

      for (const [tag, version] of Object.entries<any>(body[`dist-tags`] ?? {}))
        if (!Object.hasOwn(versions, version))
          return sendJsonError(response, 400, `The ${tag} tag points to a version that isn't published: ${name}@${version}`);

      setWritePackument(registry, name, {...body, versions});

      response.writeHead(201, {[`Content-Type`]: `application/json`});
      return response.end(JSON.stringify({ok: `packument updated`}));
    } catch (error: any) {
      return processError(response, 500, error.stack);
    }
  };

  const parseRequest = (url: string, method: string): Request | null => {
    let match: RegExpMatchArray | null;

    url = url.replace(/%2f/gi, `/`);

    if ((match = url.match(/^(\/auth)?\/repositories\//))) {
      return {
        type: RequestType.Repository,
      };
    } else if ((match = url.match(/^\/node\/(dist|unofficial)\/index.json$/))) {
      return {
        type: RequestType.NodeDistIndex,
        unofficial: match[1] === `unofficial`,
      };
    } else if ((match = url.match(/^\/node\/(dist|unofficial)\/v([0-9]+\.[0-9]+\.[0-9]+)\/(node-v(\2)-[a-z0-9-]+)\.(tar\.gz|zip)$/))) {
      return {
        type: RequestType.NodeDistTarball,
        name: match[3]!,
        version: match[2]!,
        unofficial: match[1] === `unofficial`,
        zip: match[5] === `zip`,
      };
    } else if (url === `/python/latest-release.json`) {
      return {
        type: RequestType.PythonLatestRelease,
      };
    } else if ((match = url.match(/^\/python\/download\/([0-9]+)\/SHA256SUMS$/))) {
      return {
        type: RequestType.PythonSums,
        tag: match[1]!,
      };
    } else if ((match = url.match(/^\/python\/download\/([0-9]+)\/(cpython-[^/]+\.tar\.gz)$/))) {
      return {
        type: RequestType.PythonTarball,
        tag: match[1]!,
        filename: match[2]!,
      };
    } else if (url === `/cargo/config.json`) {
      return {
        type: RequestType.CargoIndexConfig,
      };
    } else if ((match = url.match(/^\/cargo\/api\/v1\/crates\/([^/]+)\/([^/]+)\/download$/))) {
      return {
        type: RequestType.CargoCrateDownload,
        name: decodeURIComponent(match[1]!),
        version: decodeURIComponent(match[2]!),
      };
    } else if ((match = url.match(/^\/cargo\/(?:1|2|3\/[^/]|[^/]{2}\/[^/]{2})\/([^/]+)$/))) {
      return {
        type: RequestType.CargoIndexFile,
        name: match[1]!,
      };
    } else if (url === `/v1/traces`) {
      return {
        type: RequestType.OtelTraces,
      };
    } else if ((match = url.match(/^\/@yarnpkg\/yarn-([^/]+)\/-\/yarn-\1-([^/]+)\.tgz$/))) {
      // Yarn Switch tarball: /@yarnpkg/yarn-{platform}/-/yarn-{platform}-{version}.tgz
      return {
        type: RequestType.YarnSwitchTarball,
        platform: match[1]!,
        version: match[2]!,
      };
    } else if ((match = url.match(/^\/@yarnpkg\/yarn-([^/]+)$/))) {
      // Yarn Switch package info: /@yarnpkg/yarn-{platform}
      return {
        type: RequestType.YarnSwitchInfo,
        platform: match[1]!,
      };
    } else if ((match = url.match(/^\/(simple|simple-html|simple-auth|simple-nometa)\/([^/]+)\/?$/))) {
      return {
        type: RequestType.PypiSimpleProject,
        flavor: match[1]!,
        packageName: decodeURIComponent(match[2]!),
      };
    } else if ((match = url.match(/^\/pypi\/([^/]+)\/([^/]+)\/json$/))) {
      return {
        type: RequestType.PypiVersionInfo,
        packageName: decodeURIComponent(match[1]!),
        version: decodeURIComponent(match[2]!),
      };
    } else if ((match = url.match(/^\/pypi\/([^/]+)\/json$/))) {
      return {
        type: RequestType.PypiProjectInfo,
        packageName: decodeURIComponent(match[1]!),
      };
    } else {
      let registry: {registry: string} | undefined;
      if ((match = url.match(/^\/registry\/([a-z]+)\//))) {
        url = url.slice(match[0].length - 1);
        registry = {registry: match[1]!};
      }

      if ((match = url.match(/^\/-\/user\/org\.couchdb\.user:(.+)/))) {
        const [, username] = match;

        return {
          ...registry,
          type: RequestType.Login,
          username: username!,
        };
      } else if (url === `/-/whoami`) {
        return {
          ...registry,
          type: RequestType.Whoami,
          // Set later when login is parsed
          login: null as any,
        };
      } else if (url === `/-/npm/v1/security/advisories/bulk`) {
        return {
          ...registry,
          type: RequestType.BulkAdvisories,
        };
      } else if (url.match(/^\/-\/stage(\?|$)/) && method === `GET`) {
        const urlObj = new URL(url, `http://localhost`);
        return {
          ...registry,
          type: RequestType.StageList,
          packageFilter: urlObj.searchParams.get(`package`) ?? undefined,
          page: parseInt(urlObj.searchParams.get(`page`) ?? `0`, 10),
          perPage: parseInt(urlObj.searchParams.get(`perPage`) ?? `100`, 10),
        };
      } else if ((match = url.match(/^\/-\/stage\/([0-9a-f-]+)\/approve$/)) && method === `POST`) {
        return {
          ...registry,
          type: RequestType.StageApprove,
          stageId: match[1]!,
        };
      } else if ((match = url.match(/^\/-\/stage\/([0-9a-f-]+)$/)) && method === `DELETE`) {
        return {
          ...registry,
          type: RequestType.StageReject,
          stageId: match[1]!,
        };
      } else if ((match = url.match(/^\/-\/stage\/package\/(?:(@[^/]+)\/)?([^@/][^/]*)$/)) && method === `POST`) {
        const [, scope, localName] = match;
        return {
          ...registry,
          type: RequestType.StagePublish,
          scope,
          localName: localName!,
        };
      } else if ((match = url.match(/^\/-\/package\/(?:(@[^/]+)\/)?([^@/][^/]*)\/dist-tags(?:\/([^/]+))?$/))) {
        const [, scope, localName, tag] = match;

        if (typeof tag === `undefined`) {
          if (method !== `GET`)
            return null;

          return {
            ...registry,
            type: RequestType.DistTagList,
            scope,
            localName: localName!,
          };
        }

        if (method !== `PUT` && method !== `DELETE`)
          return null;

        return {
          ...registry,
          type: method === `PUT` ? RequestType.DistTagAdd : RequestType.DistTagRemove,
          scope,
          localName: localName!,
          tag: decodeURIComponent(tag),
        };
      } else if ((match = url.match(/^\/(?:(@[^/]+)\/)?([^@/][^/?]*)\?write=true$/)) && method === `GET`) {
        const [, scope, localName] = match;

        return {
          ...registry,
          type: RequestType.PackumentGet,
          scope,
          localName: localName!,
        };
      } else if ((match = url.match(/^\/(?:(@[^/]+)\/)?([^@/][^/]*)\/-rev\/([^/]+)$/)) && (method === `PUT` || method === `DELETE`)) {
        const [, scope, localName, rev] = match;

        return {
          ...registry,
          type: method === `PUT` ? RequestType.PackumentUpdate : RequestType.PackageUnpublish,
          scope,
          localName: localName!,
          rev: decodeURIComponent(rev!),
        };
      } else if ((match = url.match(/^\/(?:(@[^/]+)\/)?([^@/][^/]*)\/-\/([^/]+)\/-rev\/([^/]+)$/)) && method === `DELETE`) {
        const [, scope, localName, filename, rev] = match;

        return {
          ...registry,
          type: RequestType.TarballDelete,
          scope,
          localName: localName!,
          filename: decodeURIComponent(filename!),
          rev: decodeURIComponent(rev!),
        };
      } else if ((match = url.match(/^\/(?:(@[^/]+)\/)?([^@/][^/]*)$/)) && method == `PUT`) {
        const [, scope, localName] = match;

        return {
          ...registry,
          type: RequestType.Publish,
          scope,
          localName: localName!,
        };
      } else if ((match = url.match(/^\/(?:(@[^/]+)\/)?([^@/][^/]*)$/))) {
        const [, scope, localName] = match;

        return {
          ...registry,
          type: RequestType.PackageInfo,
          scope,
          localName: localName!,
        };
      } else if ((match = url.match(/^\/(?:(@[^/]+)\/)?([^@/][^/]*)\/([0-9]+\.[0-9]+\.[0-9]+(?:-[^/]+)?)$/))) {
        const [, scope, localName, version] = match;

        return {
          ...registry,
          type: RequestType.PackageVersion,
          scope,
          localName: localName!,
          version: version!,
        };
      } else if ((match = url.match(/^\/(?:(@[^/]+)\/)?([^@/][^/]*)\/(-|tralala)\/\2-(.*)\.tgz(\?.*)?$/))) {
        const [, scope, localName, split, version] = match;

        if ((localName === `unconventional-tarball` || localName === `private-unconventional-tarball`) && split === `-`)
          return null;

        return {
          ...registry,
          type: RequestType.PackageTarball,
          scope,
          localName: localName!,
          version: version!,
        };
      }
    }

    return null;
  };

  const needsAuth = (parsedRequest: Request): boolean => {
    switch (parsedRequest.type) {
      case RequestType.StageList:
      case RequestType.StageApprove:
      case RequestType.StageReject:
      case RequestType.StagePublish:
      case RequestType.Publish:
      case RequestType.Whoami:
      case RequestType.DistTagAdd:
      case RequestType.DistTagRemove:
      case RequestType.PackumentGet:
      case RequestType.PackumentUpdate:
      case RequestType.PackageUnpublish:
      case RequestType.TarballDelete:
        return true;

      case RequestType.PackageInfo:
      case RequestType.PackageTarball:
      case RequestType.DistTagList: {
        if (parsedRequest.scope && parsedRequest.scope.startsWith(`@private`)) {
          return true;
        } else {
          return parsedRequest.localName.startsWith(`private`);
        }
      }

      default: {
        return false;
      }
    }
  };

  const validAuthorizations = new Map<string, Login>();

  for (const user of Object.values(validLogins)) {
    validAuthorizations.set(`Bearer ${user.npmAuthToken}`, user);
    validAuthorizations.set(`Basic ${user.npmAuthIdent.encoded}`, user);
  }

  return packageServerUrls[type] = new Promise((resolve, reject) => {
    const listener: http.RequestListener = (req, res) =>
      void (async () => {
        try {
          const parsedRequest = parseRequest(req.url!, req.method!);
          if (parsedRequest == null) {
            processError(res, 404, `Invalid route: ${req.url}`);
            return;
          }

          if (recording !== null)
            recording.push(parsedRequest);

          const {authorization} = req.headers;
          const isPypiRequest = parsedRequest.type === RequestType.PypiSimpleProject
            || (parsedRequest.type === RequestType.Repository && req.url!.startsWith(`/auth/`));

          if (authorization != null && !isPypiRequest) {
            const user = validAuthorizations.get(authorization);
            if (!user) {
              sendError(res, 401, `Invalid token`);
              return;
            }

            const skipOtp = parsedRequest.type === RequestType.StageList
              || parsedRequest.type === RequestType.StagePublish
              || parsedRequest.type === RequestType.DistTagList
              || parsedRequest.type === RequestType.PackumentGet;

            if (!skipOtp && !applyOtpValidation(req, res, user))
              return;

            if (parsedRequest.type === RequestType.Whoami) {
              parsedRequest.login = user;
            }
          } else if (needsAuth(parsedRequest)) {
            sendError(res, 401, `Authentication required`);
            return;
          }

          await processors[parsedRequest.type](parsedRequest, req, res);
        } catch (error: any) {
          processError(res, 500, error.stack);
        }
      })();

    (async () => {
      let server: https.Server | http.Server;

      if (type === `https`) {
        const certs = await getHttpsCertificates();

        server = https.createServer({
          cert: certs.server.certificate,
          key: certs.server.clientKey,
          ca: certs.ca.certificate,
        }, listener);
      } else if (type === `http`) {
        server = http.createServer(listener);
      } else {
        throw new Error(`Invalid server type: ${type}`);
      }

      // We don't want the server to prevent the process from exiting
      server.unref();
      server.listen(() => {
        const {port} = server.address() as AddressInfo;
        resolve(`${type}://localhost:${port}`);
      });
    })();
  });
};

const proxyServerUrls: {
  http: Promise<string> | null;
  https: Promise<string> | null;
} = {http: null, https: null};

export const startProxyServer = ({type = `http`}: {type?: keyof typeof proxyServerUrls} = {}): Promise<string> => {
  const serverUrl = proxyServerUrls[type];
  if (serverUrl !== null)
    return serverUrl;

  const sendError = (res: ServerResponse, statusCode: number, errorMessage: string): void => {
    res.writeHead(statusCode);
    res.end(errorMessage);
  };

  return proxyServerUrls[type] = new Promise((resolve, reject) => {
    const listener: http.RequestListener = (req, res) => {
      void (async () => {
        try {
          if (!req.url) {
            sendError(res, 400, `Missing URL in request`);
            return;
          }

          const url = new URL(req.url);
          const options = {
            hostname: url.hostname,
            port: url.port || (url.protocol === `https:` ? 443 : 80),
            path: `${url.pathname}${url.search}`,
            method: req.method,
            headers: {...req.headers},
          };

          delete options.headers[`proxy-authorization`];
          delete options.headers[`proxy-connection`];
          options.headers.connection = `close`;

          const proxyReq = (url.protocol === `https:` ? https : http).request(options, proxyRes => {
            res.writeHead(proxyRes.statusCode || 500, proxyRes.headers);
            proxyRes.pipe(res);
          });

          req.pipe(proxyReq);

          proxyReq.on(`error`, err => {
            sendError(res, 502, `Proxy error: ${err.message}`);
          });
        } catch (error: any) {
          sendError(res, 500, `Proxy server error: ${error.message}`);
        }
      })();
    };

    (async () => {
      let server: https.Server | http.Server;

      if (type === `https`) {
        const certs = await getHttpsCertificates();

        server = https.createServer({
          cert: certs.server.certificate,
          key: certs.server.clientKey,
          ca: certs.ca.certificate,
        }, listener);
      } else {
        server = http.createServer(listener);
      }

      // Handle the CONNECT method using the 'connect' event
      server.on(`connect`, (req, clientSocket, head) => {
        // Parse the target and establish the connection
        const [targetHost, targetPort] = (req.url || ``).split(`:`);
        const port = parseInt(targetPort!) || 443;

        const serverSocket = net.connect(port, targetHost, () => {
          clientSocket.write(
            `HTTP/1.1 200 Connection Established\r\n` +
            `\r\n`,
          );

          serverSocket.write(head);

          serverSocket.pipe(clientSocket);
          clientSocket.pipe(serverSocket);
        });

        serverSocket.on(`error`, () => {
          clientSocket.end();
        });
        clientSocket.on(`error`, () => {
          serverSocket.end();
        });
      });

      // We don't want the server to prevent the process from exiting
      server.unref();
      server.listen(() => {
        const {port} = server.address() as AddressInfo;
        resolve(`${type}://localhost:${port}`);
      });
    })();
  });
};

export interface PackageDriver {
  (packageJson: Record<string, any>, subDefinition: Record<string, any> | RunFunction, fn?: RunFunction): any;
  getPackageManagerName: () => string;
  withConfig: (definition: Record<string, any>) => PackageDriver;
}

export type Run = (...args: Array<string> | [...Array<string>, Partial<RunDriverOptions>]) => Promise<ExecResult>;
export type Source = (script: string, callDefinition?: Record<string, any>) => Promise<Record<string, any>>;

export type RunFunction = (
  {path, run, runSwitch, source, yarnBinary}:
  {
    path: PortablePath;
    run: Run;
    runSwitch: Run;
    source: Source;
    yarnBinary: string;
  }
) => Promise<void>;

export const generatePkgDriver = ({
  getName,
  runDriver,
  runSwitchDriver,
  getYarnBinary,
}: {
  getName: () => string;
  runDriver: PackageRunDriver;
  runSwitchDriver?: PackageRunDriver;
  getYarnBinary?: () => string;
}): PackageDriver => {
  const withConfig = (definition: Record<string, any>): PackageDriver => {
    const makeTemporaryEnv: PackageDriver = (packageJson, subDefinition, fn) => {
      if (typeof subDefinition === `function`) {
        fn = subDefinition as RunFunction;
        subDefinition = {};
      }

      if (typeof fn !== `function`) {
        throw new Error(
          `Invalid test function (got ${typeof fn}) - you probably put the closing parenthesis of the "makeTemporaryEnv" utility at the wrong place`,
        );
      }

      return Object.assign(async (): Promise<void> => {
        const homePath = await xfs.mktempPromise();

        const path = ppath.join(homePath, `test`);
        await xfs.mkdirPromise(path);

        const registryUrl = await startPackageServer();

        function cleanup(content: string) {
          return content.replace(/(https?):\/\/localhost:\d+/g, `$1://registry.example.org`);
        }

        function cleanupPackageJson(packageJson: Record<string, any>) {
          for (const key in packageJson) {
            if (typeof packageJson[key] === `object`) {
              packageJson[key] = cleanupPackageJson(packageJson[key]);
            } else if (typeof packageJson[key] === `string`) {
              packageJson[key] = packageJson[key].replace(/https?:\/\/registry.example.org/, registryUrl);
            }
          }
          return packageJson;
        }

        // Writes a new package.json file into our temporary directory
        await xfs.writeJsonPromise(npath.toPortablePath(`${path}/package.json`), await deepResolve(cleanupPackageJson(packageJson)));

        const run = async (...args: Array<any>) => {
          let callDefinition = {};

          if (args.length > 0 && typeof args[args.length - 1] === `object`)
            callDefinition = args.pop();

          const {stdout, stderr, ...rest} = await runDriver(path, args, {
            registryUrl,
            ...definition,
            ...subDefinition,
            ...callDefinition,
          });

          return {
            stdout: cleanup(stdout),
            stderr: cleanup(stderr),
            ...rest,
          };
        };

        const runSwitch = async (...args: Array<any>) => {
          if (!runSwitchDriver)
            throw new Error(`runSwitch is not available - no runSwitchDriver was provided`);

          let callDefinition = {};

          if (args.length > 0 && typeof args[args.length - 1] === `object`)
            callDefinition = args.pop();

          const {stdout, stderr, ...rest} = await runSwitchDriver(path, args, {
            registryUrl,
            ...definition,
            ...subDefinition,
            ...callDefinition,
          });

          return {
            stdout: cleanup(stdout),
            stderr: cleanup(stderr),
            ...rest,
          };
        };

        const source = async (script: string, callDefinition: Record<string, any> = {}): Promise<Record<string, any>> => {
          const scriptWrapper = `
            Promise.resolve().then(async () => ${script}).then(result => {
              return {type: 'success', result};
            }, err => {
              if (!(err instanceof Error))
                return err;

              const copy = {message: err.message};
              if (err.code)
                copy.code = err.code;
              if (err.pnpCode)
                copy.pnpCode = err.pnpCode;

              return {type: 'failure', result: copy};
            }).then(payload => {
              console.log(JSON.stringify(payload));
            })
          `.replace(/\n/g, ``);

          const result = await run(`node`, `-e`, scriptWrapper, callDefinition);
          const content = result.stdout.toString();

          let data;
          try {
            data = JSON.parse(content);
          } catch {
            throw new Error(`Error when parsing JSON payload (${content})`);
          }

          if (data.type === `failure`) {
            throw {externalException: data.result};
          } else {
            return data.result;
          }
        };

        const yarnBinary = getYarnBinary?.() ?? ``;

        try {
          await fn!({path, run, runSwitch, source, yarnBinary});
        } catch (error: any) {
          error.message = `Temporary fixture folder: ${npath.fromPortablePath(path)}\n\n${error.message}`;
          throw error;
        }
      });
    };

    makeTemporaryEnv.getPackageManagerName = () => {
      return getName();
    };

    makeTemporaryEnv.withConfig = (subDefinition: Record<string, any>) => {
      return withConfig({...definition, ...subDefinition});
    };

    return makeTemporaryEnv;
  };

  return withConfig({});
};

export const testIf = (condition: (() => boolean) | keyof typeof FEATURE_CHECKS | boolean, name: string, execute?: jest.ProvidesCallback | undefined, timeout?: number | undefined) => {
  const isConditionMet = typeof condition === `function`
    ? condition()
    : typeof condition === `boolean`
      ? condition
      : FEATURE_CHECKS[condition];

  const testFn = isConditionMet
    ? test
    : test.skip;

  testFn(name, execute, timeout);
};

let httpsCertificates: {
  server: pem.CertificateCreationResult;
  ca: pem.CertificateCreationResult;
};

export const getHttpsCertificates = async () => {
  if (httpsCertificates)
    return httpsCertificates;

  const createCSR = promisify<pem.CSRCreationOptions, {csr: string, clientKey: string}>(pem.createCSR);
  const createCertificate = promisify<pem.CertificateCreationOptions, pem.CertificateCreationResult>(pem.createCertificate);

  const {csr, clientKey} = await createCSR({commonName: `yarn`});
  const caCertificate = await createCertificate({
    csr,
    clientKey,
    selfSigned: true,
    config: [`[v3_req]`, `basicConstraints = critical,CA:TRUE\``].join(`\n`),
  });

  const serverCSRResult = await createCSR({
    commonName: `localhost`,
    altNames: [`localhost`],
  });

  const serverCertificate = await createCertificate({
    csr: serverCSRResult.csr,
    clientKey: serverCSRResult.clientKey,
    serviceKey: caCertificate.clientKey,
    serviceCertificate: caCertificate.certificate,
    days: 365,
  });

  return (httpsCertificates = {server: serverCertificate, ca: caCertificate});
};
