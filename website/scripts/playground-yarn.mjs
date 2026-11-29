// Builds the Yarn of this checkout for the playground's sandbox, as an
// archive laid out like the ones of a release (`yarn-bin` and `yarn`).
//
//   yarn workspace @yarnpkg/website playground:yarn
//
// To have the playground run it, give the website the archive this prints:
//
//   PLAYGROUND_YARN_ARCHIVE=<archive> yarn workspace @yarnpkg/website dev
//
// The website build does both by itself when PLAYGROUND_YARN_BUILD is set
// (see plugins/playground-yarn.mjs).
//
// The sandbox is an aarch64 musl system, which the machines building the
// website aren't: this is a cross-compilation. It's done by `cargo zigbuild`,
// where Zig stands in for the C compiler and the linker the target needs.
// Both are installed from PyPI into the target folder, which takes neither
// root access nor anything but pip (a Zig that's already there can be used
// through the ZIG variable); rustup provides the target's standard library.
//
// The build uses its own profile: `release` without the debug symbols, which
// make the binaries many times larger, and without the link-time
// optimizations the releases are built with, which take minutes for little
// that matters here.
//
// Requirements: rustup and cargo, python3 with pip, git.

import {spawnSync}                                          from 'node:child_process';
import {existsSync, mkdirSync, readFileSync, writeFileSync} from 'node:fs';
import path                                                 from 'node:path';
import {fileURLToPath}                                      from 'node:url';
import {crc32, deflateRawSync}                              from 'node:zlib';

import {getCommitVersion}                                   from '../plugins/playground-yarn.mjs';

export const TARGET = `aarch64-unknown-linux-musl`;

const PROFILE = `playground`;

const PROFILE_SETTINGS = [
  `profile.${PROFILE}.inherits='release'`,
  `profile.${PROFILE}.debug=false`,
  `profile.${PROFILE}.strip='symbols'`,
];

// Zig releases change how they link often enough for cargo-zigbuild to have
// to follow: the two are pinned together.
const CARGO_ZIGBUILD = `cargo-zigbuild==0.24.1`;
const ZIG = `ziglang==0.16.0`;

// Yarn Switch isn't used to pick a version in the sandbox, but it's what
// starts the daemon tasks run on.
const BINARIES = [`yarn-bin`, `yarn`];

const ROOT = fileURLToPath(new URL(`../../`, import.meta.url));

function run(command, args, options = {}) {
  const result = spawnSync(command, args, {cwd: ROOT, stdio: `inherit`, ...options});

  if (result.error)
    throw new Error(`${command} couldn't be run: ${result.error.message}`);

  if (result.status !== 0) {
    throw new Error(`${command} ${args.join(` `)} failed`);
  }
}

function installTools(toolsDir, tools) {
  const marker = path.join(toolsDir, `installed.txt`);
  const wanted = tools.join(`\n`);

  if (existsSync(marker) && readFileSync(marker, `utf8`) === wanted)
    return;

  // Installing into a folder of our own works whether or not the system
  // lets pip touch its packages. cargo-zigbuild depends on whichever Zig is
  // the latest, hence --no-deps.
  run(process.env.PYTHON || `python3`, [`-m`, `pip`, `install`, `--disable-pip-version-check`, `--no-cache-dir`, `--no-deps`, `--quiet`, `--upgrade`, `--target`, toolsDir, ...tools]);
  writeFileSync(marker, wanted);
}

/**
 * Writes a zip archive of the given files. Its comment says which version of
 * Yarn it holds, which is how the website knows what to call the archive
 * it's given.
 */
function writeArchive(archivePath, files, version) {
  const chunks = [];
  const directory = [];

  let offset = 0;

  for (const {content, mode, name} of files) {
    const nameBytes = Buffer.from(name);
    const compressed = deflateRawSync(content, {level: 9});

    // Version needed, flags, method (deflate), time, date, checksum, sizes,
    // then the lengths of the name and of the extra field.
    const meta = Buffer.alloc(26);
    meta.writeUInt16LE(20, 0);
    meta.writeUInt16LE(0, 2);
    meta.writeUInt16LE(8, 4);
    meta.writeUInt16LE(0, 6);
    meta.writeUInt16LE(0x21, 8);
    meta.writeUInt32LE(crc32(content), 10);
    meta.writeUInt32LE(compressed.length, 14);
    meta.writeUInt32LE(content.length, 18);
    meta.writeUInt16LE(nameBytes.length, 22);
    meta.writeUInt16LE(0, 24);

    const localHeader = Buffer.alloc(4);
    localHeader.writeUInt32LE(0x04034b50);

    // Made on Unix, which is what gives a meaning to the mode stored in the
    // external attributes.
    const centralHeader = Buffer.alloc(6);
    centralHeader.writeUInt32LE(0x02014b50);
    centralHeader.writeUInt16LE((3 << 8) | 20, 4);

    // Comment length, disk number, internal attributes, external
    // attributes, offset of the local header.
    const centralTail = Buffer.alloc(14);
    centralTail.writeUInt32LE(((0o100000 | mode) << 16) >>> 0, 6);
    centralTail.writeUInt32LE(offset, 10);

    chunks.push(localHeader, meta, nameBytes, compressed);
    directory.push(centralHeader, meta, centralTail, nameBytes);

    offset += localHeader.length + meta.length + nameBytes.length + compressed.length;
  }

  const directorySize = directory.reduce((size, chunk) => size + chunk.length, 0);
  const comment = Buffer.from(`yarn@${version}`);

  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50);
  end.writeUInt16LE(files.length, 8);
  end.writeUInt16LE(files.length, 10);
  end.writeUInt32LE(directorySize, 12);
  end.writeUInt32LE(offset, 16);
  end.writeUInt16LE(comment.length, 20);

  writeFileSync(archivePath, Buffer.concat([...chunks, ...directory, end, comment]));
}

/**
 * Builds the archive, and returns where it is. `cargo` and `targetDir` can
 * be set through the CARGO and CARGO_TARGET_DIR variables.
 */
export function buildYarnArchive({log = console.log} = {}) {
  const start = Date.now();

  const cargo = process.env.CARGO || `cargo`;
  const targetDir = path.resolve(ROOT, process.env.CARGO_TARGET_DIR || `target`);
  const toolsDir = path.join(targetDir, `playground-tools`);
  const version = getCommitVersion();

  log(`Building Yarn ${version} for ${TARGET}`);

  mkdirSync(toolsDir, {recursive: true});

  run(`rustup`, [`target`, `add`, TARGET]);
  installTools(toolsDir, process.env.ZIG ? [CARGO_ZIGBUILD] : [CARGO_ZIGBUILD, ZIG]);

  const env = {
    ...process.env,
    CARGO_ZIGBUILD_ZIG_PATH: process.env.ZIG || path.join(toolsDir, `ziglang/zig`),
    // What the binaries report as their version.
    INFRA_VERSION: version,
    PATH: `${path.join(toolsDir, `bin`)}${path.delimiter}${process.env.PATH}`,
    // Zig compiles the C library of the target on first use; keeping the
    // result with the rest of the build lets it be cached along with it.
    ZIG_GLOBAL_CACHE_DIR: process.env.ZIG_GLOBAL_CACHE_DIR || path.join(toolsDir, `zig-cache`),
  };

  run(cargo, [
    `zigbuild`,
    ...PROFILE_SETTINGS.flatMap(setting => [`--config`, setting]),
    `--profile`, PROFILE,
    `--target`, TARGET,
    ...BINARIES.flatMap(name => [`--bin`, name]),
  ], {env});

  const outputDir = path.join(targetDir, TARGET, PROFILE);
  const archivePath = path.join(outputDir, `yarn-${TARGET}.zip`);

  writeArchive(archivePath, [
    ...BINARIES.map(name => ({content: readFileSync(path.join(outputDir, name)), mode: 0o755, name})),
    {content: readFileSync(path.join(ROOT, `LICENSE.md`)), mode: 0o644, name: `LICENSE.md`},
  ], version);

  const size = readFileSync(archivePath).length;
  log(`Built ${archivePath} (${(size / 1024 / 1024).toFixed(1)} MiB) in ${Math.round((Date.now() - start) / 1000)}s`);

  return {archivePath, version};
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const {archivePath} = buildYarnArchive();
    console.log(`\nPLAYGROUND_YARN_ARCHIVE=${archivePath}`);
  } catch (error) {
    console.error(`playground-yarn: ${error.message}`);
    process.exit(1);
  }
}
