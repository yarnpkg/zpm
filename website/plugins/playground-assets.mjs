import {createHash}                 from 'node:crypto';
import {mkdir, readFile, writeFile} from 'node:fs/promises';
import {readFileSync}               from 'node:fs';
import {createRequire}              from 'node:module';

const require = createRequire(import.meta.url);

// The Linux image the playground boots is checked in. It's built by
// scripts/playground-image.mjs out of the `unkernel` release the website
// depends on and of the packages listed in config/playground-image.json;
// alpine.json records what the image at hand was built from.
export const IMAGE_URL = new URL(`../public/playground/alpine.erofs`, import.meta.url);
export const IMAGE_MANIFEST_URL = new URL(`../public/playground/alpine.json`, import.meta.url);
export const IMAGE_CONFIG_URL = new URL(`../config/playground-image.json`, import.meta.url);

const IMAGE_SCRIPT_URL = new URL(`../scripts/playground-image.mjs`, import.meta.url);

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

/** Identifies everything the image is built from; it has to be rebuilt when this changes. */
export function computeImageSources() {
  const {version} = require(`unkernel/package.json`);

  return sha256([
    version,
    readFileSync(IMAGE_CONFIG_URL, `utf8`),
    readFileSync(IMAGE_SCRIPT_URL, `utf8`),
  ].join(`\0`));
}

async function checkImage() {
  const rebuild = `run "yarn workspace @yarnpkg/website playground:image" and commit the result`;

  let manifest;
  try {
    manifest = JSON.parse(await readFile(IMAGE_MANIFEST_URL, `utf8`));
  } catch {
    throw new Error(`The playground image is missing; ${rebuild}`);
  }

  if (manifest.sources !== computeImageSources())
    throw new Error(`The playground image is out of date with what it's built from; ${rebuild}`);

  if (sha256(await readFile(IMAGE_URL)) !== manifest.sha256) {
    throw new Error(`The playground image doesn't match its manifest; ${rebuild}`);
  }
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
        try {
          await copyLicenses(new URL(`./public/playground/`, config.root));
          await checkImage();
        } catch (error) {
          // A production build with a stale image would ship a playground
          // that doesn't match its sources; in dev the rest of the site is
          // still usable.
          if (command === `build`)
            throw error;

          logger.warn(error.message);
        }
      },
    },
  };
}
