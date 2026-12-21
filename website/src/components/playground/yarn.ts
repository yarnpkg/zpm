/** Which Yarn the sandbox runs; decided when the website is built (plugins/playground-yarn.mjs). */
export type PlaygroundYarn =
  /** An archive the website serves itself; its version isn't always known. */
  | {kind: `archive`, url: string, version: string | null}
  /** The build of a commit if it's been published, the latest release otherwise. */
  | {kind: `commit`, release: string | null, version: string}
  /** The latest release; `version` is the one known when the website was built. */
  | {kind: `release`, version: string | null};

/** Builds of a commit carry its full hash in their version, which is a mouthful to display. */
export function formatYarnVersion(version: string) {
  return version.replace(/(\.hash-[0-9a-f]{7})[0-9a-f]+$/, `$1`);
}

/** How the Yarn the sandbox is expected to run is presented, until the runtime settles on one. */
export function formatPlaygroundYarn(yarn: PlaygroundYarn) {
  if (yarn.version)
    return formatYarnVersion(yarn.version);

  return yarn.kind === `archive` ? `(local build)` : `(latest release)`;
}
