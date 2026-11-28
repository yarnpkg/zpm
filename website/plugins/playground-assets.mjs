import {createHash}                             from 'node:crypto';
import {mkdir, readFile, rename, rm, writeFile} from 'node:fs/promises';
import {createRequire}                          from 'node:module';
import {gunzipSync, gzipSync}                   from 'node:zlib';

const require = createRequire(import.meta.url);

// The playground boots the Alpine image published alongside the `unkernel`
// release we depend on. It isn't part of the npm package, so it's fetched
// here (once) and served from `public/playground/`, which is gitignored.
//
// The checksum pins the image content; bump it together with the `unkernel`
// version in package.json (the value is listed in the release's
// `distros.json`).
const ALPINE_IMAGE = {
  file: `alpine.erofs`,
  sha256: `4253fdcaf3fe289f6a48eb565b5ca1eb43e147e6b9d9985ffbca865b3984a9a8`,
};

// The sandbox has no Node.js until the user asks Yarn for one (through the
// `@yarnpkg/node` package). Yarn would normally download it from nodejs.org,
// which a page isn't allowed to do: the release below is republished here for
// the playground to serve instead (see `nodeRoute` in the runtime).
//
// The image runs on musl, so this is the build from the Node.js project's
// "unofficial builds"; the checksum comes from its `SHASUMS256.txt`.
export const NODE_RUNTIME = {
  sha256: `248c96a84f6c8338646b9fd73bf125124678f8fb08db5f23023f462055e0eedc`,
  version: `24.22.3`,
};

// The archive is trimmed down to the `node` binary, the only file Yarn keeps,
// and split so that no part gets near the file size limits of static hosts.
const NODE_PART_SIZE = 16 * 1024 * 1024;

// What gets installed on top of the image when the sandbox starts: git, and
// the one library that build of Node.js needs. They're served as the packages
// Alpine distributes: the sandbox installs them with `apk`, which checks
// their signature against the keys of the (pinned) image.
const ALPINE_REPOSITORY = `https://dl-cdn.alpinelinux.org/alpine/v3.24/main/aarch64`;
const ALPINE_PACKAGES = [`git`, `libgcc`];

// The packages the image already has (`apk info`), which don't have to be
// served again when something depends on them. Tied to ALPINE_IMAGE.
const IMAGE_PACKAGES = new Set([
  `alpine-baselayout`,
  `alpine-baselayout-data`,
  `alpine-keys`,
  `alpine-release`,
  `apk-tools`,
  `busybox`,
  `busybox-binsh`,
  `ca-certificates-bundle`,
  `doas`,
  `doas-sudo-shim`,
  `libapk`,
  `libcrypto3`,
  `libssl3`,
  `musl`,
  `musl-utils`,
  `scanelf`,
  `ssl_client`,
  `zlib`,
]);

// Unkernel ships a Linux kernel and a busybox-based base system, so their
// license notices are republished next to the assets we serve.
const LICENSE_FILES = [
  [`LICENSE`, `unkernel-LICENSE.txt`],
  [`LICENSE-MIT`, `unkernel-LICENSE-MIT.txt`],
  [`THIRD-PARTY.md`, `unkernel-THIRD-PARTY.md`],
];

function sha256(buffer) {
  return createHash(`sha256`).update(buffer).digest(`hex`);
}

async function readIfExists(url) {
  try {
    return await readFile(url);
  } catch (error) {
    if (error?.code === `ENOENT`)
      return null;

    throw error;
  }
}

async function ensureImage(targetDir, version, logger) {
  const target = new URL(ALPINE_IMAGE.file, targetDir);

  const existing = await readIfExists(target);
  if (existing && sha256(existing) === ALPINE_IMAGE.sha256)
    return;

  const source = `https://github.com/pithings/unkernel/releases/download/v${version}/${ALPINE_IMAGE.file}`;
  const image = await download(source, logger);

  const checksum = sha256(image);
  if (checksum !== ALPINE_IMAGE.sha256)
    throw new Error(`Checksum mismatch for ${source}: expected ${ALPINE_IMAGE.sha256}, got ${checksum}`);

  const temporary = new URL(`${ALPINE_IMAGE.file}.tmp`, targetDir);
  await writeFile(temporary, image);
  await rename(temporary, target);
}

async function download(source, logger) {
  logger.info(`Downloading ${source}`);

  const response = await fetch(source);
  if (!response.ok)
    throw new Error(`Failed to download ${source} (HTTP ${response.status})`);

  return Buffer.from(await response.arrayBuffer());
}

function findTarEntry(tar, name) {
  for (let offset = 0; offset + 512 <= tar.length;) {
    const header = tar.subarray(offset, offset + 512);
    if (header.every(byte => byte === 0))
      break;

    const field = (start, length) => header.subarray(start, start + length).toString().replace(/\0.*$/, ``);

    const prefix = field(345, 155);
    const entryName = prefix ? `${prefix}/${field(0, 100)}` : field(0, 100);
    const size = parseInt(field(124, 12).trim(), 8);

    if (entryName === name)
      return tar.subarray(offset + 512, offset + 512 + size);

    offset += 512 + Math.ceil(size / 512) * 512;
  }

  throw new Error(`Couldn't find ${name} in the archive`);
}

function createTar(name, content) {
  const header = Buffer.alloc(512);

  const field = (value, start, length) => header.write(value, start, length);

  field(name, 0, 100);
  field(`0000755\0`, 100, 8);
  field(`0000000\0`, 108, 8);
  field(`0000000\0`, 116, 8);
  field(`${content.length.toString(8).padStart(11, `0`)}\0`, 124, 12);
  field(`00000000000\0`, 136, 12);
  field(`        `, 148, 8);
  field(`0`, 156, 1);
  field(`ustar\x0000`, 257, 8);

  const checksum = header.reduce((sum, byte) => sum + byte, 0);
  field(`${checksum.toString(8).padStart(6, `0`)}\0 `, 148, 8);

  const padding = Buffer.alloc((512 - content.length % 512) % 512 + 1024);
  return Buffer.concat([header, content, padding]);
}

async function ensureNode(targetDir, logger) {
  const {sha256: expectedChecksum, version} = NODE_RUNTIME;

  const nodeDir = new URL(`node/`, targetDir);
  const manifestUrl = new URL(`manifest.json`, nodeDir);

  const existing = await readIfExists(manifestUrl);
  if (existing && JSON.parse(existing.toString()).source === expectedChecksum)
    return;

  const archive = await download(`https://unofficial-builds.nodejs.org/download/release/v${version}/node-v${version}-linux-arm64-musl.tar.gz`, logger);

  const checksum = sha256(archive);
  if (checksum !== expectedChecksum)
    throw new Error(`Checksum mismatch for Node.js ${version}: expected ${expectedChecksum}, got ${checksum}`);

  // Yarn looks for `bin/node` in an archive laid out like the official ones.
  const release = gunzipSync(archive);
  const binary = findTarEntry(release, `node-v${version}-linux-arm64-musl/bin/node`);
  const trimmed = gzipSync(createTar(`node-v${version}-linux-arm64/bin/node`, binary), {level: 9});

  await rm(nodeDir, {force: true, recursive: true});
  await mkdir(nodeDir, {recursive: true});

  const parts = [];

  for (let offset = 0; offset < trimmed.length; offset += NODE_PART_SIZE) {
    const part = `node-v${version}.tar.gz.${parts.length}`;

    await writeFile(new URL(part, nodeDir), trimmed.subarray(offset, offset + NODE_PART_SIZE));
    parts.push(part);
  }

  // The binary is redistributed without the rest of its release; its license
  // has to follow.
  await writeFile(new URL(`LICENSE`, nodeDir), findTarEntry(release, `node-v${version}-linux-arm64-musl/LICENSE`));

  // Written last: its presence means that all the parts are there.
  await writeFile(manifestUrl, `${JSON.stringify({parts, size: trimmed.length, source: expectedChecksum, version}, null, 2)}\n`);
}

function parseApkIndex(index) {
  const packages = new Map();
  const providers = new Map();

  const stripConstraint = name => name.split(/[=<>~]/)[0];

  for (const block of index.trim().split(`\n\n`)) {
    const fields = Object.fromEntries(block.split(`\n`).map(line => [line[0], line.slice(2)]));

    const entry = {
      dependencies: (fields.D ?? ``).split(` `).filter(name => name && !name.startsWith(`!`)).map(stripConstraint),
      file: `${fields.P}-${fields.V}.apk`,
      name: fields.P,
    };

    packages.set(entry.name, entry);

    for (const provided of [entry.name, ...(fields.p ?? ``).split(` `).filter(Boolean).map(stripConstraint)]) {
      providers.set(provided, [...providers.get(provided) ?? [], entry.name]);
    }
  }

  return {packages, providers};
}

/** The packages to install for `roots` to work, on top of what the image has. */
function resolveApkClosure({packages, providers}, roots) {
  const closure = new Map();
  const seen = new Set();

  const visit = name => {
    if (seen.has(name) || IMAGE_PACKAGES.has(name))
      return;

    seen.add(name);

    const entry = packages.get(name);
    if (!entry)
      throw new Error(`Couldn't find ${name} in the Alpine package index`);

    closure.set(name, entry);

    for (const dependency of entry.dependencies) {
      const candidates = providers.get(dependency);
      if (!candidates)
        throw new Error(`Nothing provides ${dependency}, required by ${name}`);

      visit(candidates.find(candidate => IMAGE_PACKAGES.has(candidate)) ?? candidates[0]);
    }
  };

  for (const root of roots)
    visit(root);

  return [...closure.values()];
}

async function ensurePackages(targetDir, logger) {
  const packagesDir = new URL(`packages/`, targetDir);
  const manifestUrl = new URL(`index.json`, packagesDir);

  const existing = await readIfExists(manifestUrl);
  if (existing && JSON.parse(existing.toString()).roots.join() === ALPINE_PACKAGES.join())
    return;

  // Alpine only keeps the latest build of each package, so what to download
  // has to be worked out from the index.
  const index = gunzipSync(await download(`${ALPINE_REPOSITORY}/APKINDEX.tar.gz`, logger));
  const closure = resolveApkClosure(parseApkIndex(findTarEntry(index, `APKINDEX`).toString()), ALPINE_PACKAGES);

  await rm(packagesDir, {force: true, recursive: true});
  await mkdir(packagesDir, {recursive: true});

  for (const {file} of closure)
    await writeFile(new URL(file, packagesDir), await download(`${ALPINE_REPOSITORY}/${file}`, logger));

  // Written last: its presence means that all the packages are there.
  await writeFile(manifestUrl, `${JSON.stringify({files: closure.map(({file}) => file), roots: ALPINE_PACKAGES}, null, 2)}\n`);
}

async function copyLicenses(targetDir) {
  const packageRoot = new URL(`./`, `file://${require.resolve(`unkernel/package.json`)}`);
  const licenseDir = new URL(`licenses/`, targetDir);

  await mkdir(licenseDir, {recursive: true});

  for (const [source, target] of LICENSE_FILES) {
    await writeFile(new URL(target, licenseDir), await readFile(new URL(source, packageRoot)));
  }
}

export default function playgroundAssets() {
  return {
    name: `playground-assets`,
    hooks: {
      'astro:config:setup': async ({command, config, logger}) => {
        const targetDir = new URL(`./public/playground/`, config.root);
        const {version} = require(`unkernel/package.json`);

        try {
          await mkdir(targetDir, {recursive: true});
          await copyLicenses(targetDir);
          await ensureImage(targetDir, version, logger);
          await ensurePackages(targetDir, logger);
          await ensureNode(targetDir, logger);
        } catch (error) {
          // A production build without the image would ship a playground
          // that can't boot; in dev the rest of the site is still usable.
          if (command === `build`)
            throw error;

          logger.warn(`The playground won't be able to boot: ${error.message}`);
        }
      },
    },
  };
}
