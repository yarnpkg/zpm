// Builds the Linux image the playground boots: Unkernel's Alpine image, with
// a few more packages installed (git, bash, bat, and the library Node.js
// needs).
//
//   yarn workspace @yarnpkg/website playground:image
//   yarn workspace @yarnpkg/website playground:image --update-packages
//
// The image is checked in (public/playground/alpine.erofs), along with a
// description of what it was built from (alpine.json): it only has to be
// rebuilt when this script, config/playground-image.json or the `unkernel`
// dependency change, which the website build checks.
//
// The work is done by Unkernel's own build scripts, from a checkout of the
// release the website depends on. Their Alpine build installs a list of
// pinned packages by booting the image; ours are appended to that list.
// `--update-packages` refreshes the pins (config/playground-image.json) from
// Alpine's indexes: they only keep the latest build of each package, so pins
// stop being downloadable over time.
//
// Unkernel only downloads packages from Alpine's main repository. Ours can
// also come from community: those are downloaded here, into the folder
// where its build looks for what it already has.
//
// Requirements: Linux, git, curl, python3, patch, zstd, and Zig 0.16 (on the
// PATH, or through the ZIG variable).

import {execFileSync, spawnSync}                                                     from 'node:child_process';
import {createHash}                                                                  from 'node:crypto';
import {chmodSync, copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync} from 'node:fs';
import {createRequire}                                                               from 'node:module';
import {homedir}                                                                     from 'node:os';
import path                                                                          from 'node:path';
import {fileURLToPath}                                                               from 'node:url';
import {gunzipSync}                                                                  from 'node:zlib';

import {computeImageSources, IMAGE_CONFIG_URL, IMAGE_MANIFEST_URL, IMAGE_URL}        from '../plugins/playground-assets.mjs';

const require = createRequire(import.meta.url);

const UNKERNEL_REPOSITORY = `https://github.com/pithings/unkernel.git`;
const PINS_PATH = `guest/distro/alpine/pins.sh`;
const DOWNLOADS_PATH = `vendor/downloads/alpine-apks`;

// In order of preference when several provide the same thing.
const REPOSITORIES = [`main`, `community`];

function fail(message) {
  console.error(`playground-image: ${message}`);
  process.exit(1);
}

function run(command, args, options = {}) {
  const result = spawnSync(command, args, {stdio: `inherit`, ...options});

  if (result.status !== 0) {
    fail(`${command} ${args.join(` `)} failed`);
  }
}

function sha256(buffer) {
  return createHash(`sha256`).update(buffer).digest(`hex`);
}

async function download(url) {
  const response = await fetch(url);
  if (!response.ok)
    fail(`couldn't download ${url} (HTTP ${response.status})`);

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

    if (entryName === name || entryName === `./${name}`)
      return tar.subarray(offset + 512, offset + 512 + size);

    offset += 512 + Math.ceil(size / 512) * 512;
  }

  return fail(`couldn't find ${name} in the archive`);
}

/** Parses apk's database format, used by both the index and the list of installed packages. */
function parseApkDatabase(database) {
  return database.trim().split(`\n\n`).map(block => {
    const fields = Object.fromEntries(block.split(`\n`).map(line => [line[0], line.slice(2)]));
    const stripConstraint = name => name.split(/[=<>~]/)[0];

    return {
      dependencies: (fields.D ?? ``).split(` `).filter(name => name && !name.startsWith(`!`)).map(stripConstraint),
      file: `${fields.P}-${fields.V}.apk`,
      license: fields.L,
      name: fields.P,
      provides: (fields.p ?? ``).split(` `).filter(Boolean).map(stripConstraint),
      version: fields.V,
    };
  });
}

/** The values of the shell variables Unkernel pins its Alpine inputs with. */
function readUpstreamPins(checkout) {
  const script = `. ./${PINS_PATH}; printf '%s\\n' "$ALPINE_URL" "$ALPINE_APKS_URL" "$ALPINE_APKS"`;
  const [alpineUrl, apksUrl, ...apks] = execFileSync(`bash`, [`-c`, script], {cwd: checkout, encoding: `utf8`}).split(`\n`);

  return {
    alpineUrl,
    apks: apks.filter(Boolean).map(line => line.split(` `)[0]),
    apksUrl,
  };
}

function getRepositoryUrl(pins, repository) {
  return pins.apksUrl.replace(/\/main\//, `/${repository}/`);
}

/**
 * Works out which packages have to be added for `config.packages` to be
 * installable in the image, on top of what Unkernel's build puts in it, and
 * pins them.
 */
async function updatePackages(checkout, config) {
  const pins = readUpstreamPins(checkout);

  const index = [];

  for (const repository of REPOSITORIES) {
    const archive = gunzipSync(await download(`${getRepositoryUrl(pins, repository)}/APKINDEX.tar.gz`));

    for (const entry of parseApkDatabase(findTarEntry(archive, `APKINDEX`).toString())) {
      index.push({...entry, repository});
    }
  }

  const packages = new Map();
  const providers = new Map();

  for (const entry of index) {
    if (!packages.has(entry.name))
      packages.set(entry.name, entry);

    for (const provided of [entry.name, ...entry.provides]) {
      providers.set(provided, [...providers.get(provided) ?? [], entry.name]);
    }
  }

  // What the image has before our packages: the content of Alpine's root
  // file system, and the packages Unkernel adds to it.
  const rootFileSystem = gunzipSync(await download(pins.alpineUrl));

  const baseline = new Set([
    ...parseApkDatabase(findTarEntry(rootFileSystem, `lib/apk/db/installed`).toString()).map(entry => entry.name),
    ...index.filter(entry => entry.repository === `main` && pins.apks.includes(entry.file)).map(entry => entry.name),
  ]);

  const closure = new Map();

  const visit = (name, requiredBy) => {
    if (closure.has(name) || baseline.has(name))
      return;

    const entry = packages.get(name);
    if (!entry)
      fail(`couldn't find ${name} in Alpine's indexes${requiredBy ? ` (required by ${requiredBy})` : ``}`);

    closure.set(name, entry);

    for (const dependency of entry.dependencies) {
      const candidates = providers.get(dependency);
      if (!candidates)
        fail(`nothing provides ${dependency}, required by ${name}`);

      visit(candidates.find(candidate => baseline.has(candidate) || closure.has(candidate)) ?? candidates[0], name);
    }
  };

  for (const name of config.packages)
    visit(name, null);

  const apks = Object.fromEntries(REPOSITORIES.map(repository => [repository, {}]));

  for (const {file, repository} of [...closure.values()].sort((a, b) => a.file.localeCompare(b.file))) {
    console.log(`Pinning ${file} (${repository})`);
    apks[repository][file] = sha256(await download(`${getRepositoryUrl(pins, repository)}/${file}`));
  }

  return {...config, apks};
}

/**
 * Puts the packages Unkernel's build wouldn't find by itself where it looks
 * for the ones it already downloaded.
 */
async function downloadExtraPackages(checkout, config) {
  const pins = readUpstreamPins(checkout);
  const downloadDir = path.join(checkout, DOWNLOADS_PATH);

  mkdirSync(downloadDir, {recursive: true});

  for (const repository of REPOSITORIES.filter(repository => repository !== `main`)) {
    for (const [file, checksum] of Object.entries(config.apks[repository] ?? {})) {
      const target = path.join(downloadDir, file);

      if (existsSync(target) && sha256(readFileSync(target)) === checksum)
        continue;

      const content = await download(`${getRepositoryUrl(pins, repository)}/${file}`);
      if (sha256(content) !== checksum)
        fail(`${file} doesn't match its pin; refresh them with --update-packages`);

      writeFileSync(target, content);
    }
  }
}

function checkRequirements() {
  if (process.platform !== `linux`)
    fail(`the image can only be built on Linux`);

  for (const tool of [`git`, `curl`, `python3`, `patch`, `zstd`, `bash`]) {
    if (spawnSync(`sh`, [`-c`, `command -v ${tool}`]).status !== 0) {
      fail(`${tool} is required to build the image`);
    }
  }

  const zig = process.env.ZIG ?? `zig`;
  const version = spawnSync(zig, [`version`], {encoding: `utf8`});

  if (version.status !== 0 || !version.stdout.startsWith(`0.16.`)) {
    fail(`Zig 0.16 is required to build the image (put it on the PATH, or set ZIG=/path/to/zig)`);
  }
}

async function main() {
  const shouldUpdatePackages = process.argv.includes(`--update-packages`);

  checkRequirements();

  const {version} = require(`unkernel/package.json`);

  const workDir = path.join(process.env.XDG_CACHE_HOME ?? path.join(homedir(), `.cache`), `yarn-playground-image`, `unkernel-${version}`);
  const checkout = path.join(workDir, `source`);
  const outputDir = path.join(workDir, `output`);

  mkdirSync(workDir, {recursive: true});

  if (!existsSync(path.join(checkout, `.git`)))
    run(`git`, [`clone`, `--depth`, `1`, `--branch`, `v${version}`, UNKERNEL_REPOSITORY, checkout]);

  // Undoes what a previous run appended.
  run(`git`, [`checkout`, `--quiet`, `--`, PINS_PATH], {cwd: checkout});

  let config = JSON.parse(readFileSync(IMAGE_CONFIG_URL, `utf8`));

  if (shouldUpdatePackages) {
    config = await updatePackages(checkout, config);
    writeFileSync(IMAGE_CONFIG_URL, `${JSON.stringify(config, null, 2)}\n`);
  }

  await downloadExtraPackages(checkout, config);

  const pinsPath = path.join(checkout, PINS_PATH);
  const extraPins = Object.values(config.apks).flatMap(apks => Object.entries(apks)).map(([file, checksum]) => `${file} ${checksum}\n`).join(``);

  writeFileSync(pinsPath, `${readFileSync(pinsPath, `utf8`)}ALPINE_APKS="\${ALPINE_APKS}${extraPins}"\n`);

  // The build boots the image on the kernel the website ships.
  const baseDir = path.join(workDir, `base`);
  mkdirSync(baseDir, {recursive: true});
  writeFileSync(path.join(baseDir, `unkernel.wasm`), readFileSync(require.resolve(`unkernel/unkernel.wasm`)));

  // It does so with `node`, which needs JSPI; Node.js only enables it by
  // default from its 25th release on.
  const binDir = path.join(workDir, `bin`);
  mkdirSync(binDir, {recursive: true});
  writeFileSync(path.join(binDir, `node`), `#!/bin/sh\nexec "${process.execPath}" --experimental-wasm-jspi "$@"\n`);
  chmodSync(path.join(binDir, `node`), 0o755);

  run(`bash`, [`guest/build.sh`, `distro`, `alpine`], {
    cwd: checkout,
    env: {
      ...process.env,
      KW_BASE_OUT: baseDir,
      KW_DISTRO_FORMATS: `erofs`,
      KW_DISTRO_OUT: outputDir,
      // Yarn's own Node.js options (such as its Plug'n'Play loader) are of
      // no use to Unkernel's scripts.
      NODE_OPTIONS: ``,
      PATH: `${binDir}${path.delimiter}${process.env.PATH}`,
    },
  });

  const imagePath = path.join(outputDir, `alpine.erofs`);
  const image = readFileSync(imagePath);

  const installed = parseApkDatabase(readFileSync(path.join(outputDir, `alpine-root/lib/apk/db/installed`), `utf8`));

  mkdirSync(path.dirname(fileURLToPath(IMAGE_URL)), {recursive: true});
  copyFileSync(imagePath, fileURLToPath(IMAGE_URL));

  writeFileSync(IMAGE_MANIFEST_URL, `${JSON.stringify({
    image: readFileSync(path.join(outputDir, `alpine.id`), `utf8`).trim(),
    sha256: sha256(image),
    size: image.length,
    sources: computeImageSources(),
    unkernel: version,
    packages: installed
      .map(({license, name, version}) => ({license, name, version}))
      .sort((a, b) => a.name.localeCompare(b.name)),
  }, null, 2)}\n`);

  console.log(`\nWrote ${fileURLToPath(IMAGE_URL)} (${(image.length / 1024 / 1024).toFixed(1)} MiB)`);
}

await main();
