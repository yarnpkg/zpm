import {createHash}                         from 'node:crypto';
import {mkdir, readFile, rename, writeFile} from 'node:fs/promises';
import {createRequire}                      from 'node:module';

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
  logger.info(`Downloading ${source}`);

  const response = await fetch(source);
  if (!response.ok)
    throw new Error(`Failed to download ${source} (HTTP ${response.status})`);

  const image = Buffer.from(await response.arrayBuffer());

  const checksum = sha256(image);
  if (checksum !== ALPINE_IMAGE.sha256)
    throw new Error(`Checksum mismatch for ${source}: expected ${ALPINE_IMAGE.sha256}, got ${checksum}`);

  const temporary = new URL(`${ALPINE_IMAGE.file}.tmp`, targetDir);
  await writeFile(temporary, image);
  await rename(temporary, target);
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
