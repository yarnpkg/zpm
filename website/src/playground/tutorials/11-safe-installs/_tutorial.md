Supply-chain attacks on npm tend to follow the same pattern: someone compromises a trusted package, publishes a release that runs malicious code on every machine that installs it, and hours pass before anyone notices.

Yarn's defaults push back at each stage: it only fetches code from approved sources, it blocks dependency install scripts by default, and it ignores newly published releases until they've been public for a while. This older project runs into all three.

## Install the project

[package.json](file:package.json) lists two dependencies. One of them, `left-pad`, doesn't come from the npm registry: `github:left-pad/left-pad` asks for whatever is currently in that git repository.

```sh fails
yarn install
```

Yarn refused to contact GitHub: the request `has been blocked because it doesn't match any of the patterns in 'approvedSources'`.

Code pulled straight from a repository or a tarball URL skips registry guarantees—starting with immutability, since published versions can't be silently rewritten. Yarn therefore only fetches git and tarball URL dependencies matching [`approvedSources`](/configuration/yarnrc#field-approvedsources) anywhere in the dependency tree, and that list starts empty.

## Use the published release

You could approve the repository by adding a pattern like `https://github.com/left-pad/*` to `approvedSources`, though that only controls *where* code comes from, not whether it's safe. Since this project doesn't need unreleased commits, switch to the published npm release instead:

```diff json
   "dependencies": {
     "core-js": "2.6.10",
-    "left-pad": "github:left-pad/left-pad"
+    "left-pad": "^1.3.0"
   }
```

<!-- check: left-pad-release -->

```sh
yarn install
```

The install succeeds and prints a line you haven't seen in earlier tutorials: `core-js@npm:2.6.10 lists build scripts, but its build has been explicitly disabled through configuration`.

A package can declare *install scripts* (`preinstall`, `install`, `postinstall`) that run automatically on your machine during install—often to compile native addons, but also the easiest path for a malicious release to steal tokens or SSH keys. Yarn blocks dependency build scripts by default via [`enableScripts`](/configuration/yarnrc#field-enablescripts), which starts `false`.

## Allow one package to build

Some packages genuinely need their install script to work. Rather than turning `enableScripts` on for the entire tree, opt in one package at a time via [`dependenciesMeta`](/configuration/manifest#field-dependenciesmeta) in [package.json](file:package.json).

Let's allow `core-js`. Its `postinstall` script (`node postinstall || echo "ignore"`) runs a script that prints a message asking users to support the project:

```diff json
     "left-pad": "^1.3.0"
-  }
+  },
+  "dependenciesMeta": {
+    "core-js": {
+      "built": true
+    }
+  }
 }
```

<!-- check: core-js-built -->

Install with `--inline-builds` so Yarn prints the script's output instead of hiding it (this takes several seconds the first time while Yarn lazily downloads Node.js from [.node-version](file:.node-version)):

```sh
yarn install --inline-builds
```

This time Yarn ran the script: `core-js@npm:2.6.10 must be built because it never has been before`. Under `STDOUT`, you see `core-js`'s funding banner printed by `node postinstall`.

This script is harmless, but nothing sandboxes what an install script can do. Allowing packages one by one in `package.json` ensures every new build script shows up in code review.

## Make releases wait

Blocking install scripts isn't enough on its own—a compromised package can wait until your app imports it. Time helps here, because malicious releases are usually spotted and unpublished within hours or days. Yarn ignores releases published too recently—less than a day ago by default, controlled by [`npmMinimalAgeGate`](/configuration/yarnrc#field-npmminimalagegate).

Brand-new releases are hard to summon on demand. To see the gate in action, stretch the delay to 2000 days (about five and a half years) in [.yarnrc.yml](file:.yarnrc.yml):

```diff yaml
 # The settings of the project.
+
+npmMinimalAgeGate: 2000d
```

<!-- check: age-gate -->

Now add `lodash`, which still receives new releases:

```sh
yarn add lodash
```

Nothing unusual shows up in the output: the age gate doesn't fail an install outright, it filters which versions are eligible.

## Check what was picked

See which version of `lodash` Yarn resolved:

```sh
yarn why lodash
```

`4.17.21`, a release from February 2021, even though newer releases exist on the registry. As far as this project is concerned, releases younger than 2000 days don't exist yet.

> In a real project, keep the 1-day default or raise it to a few days: the longer the window, the more time the ecosystem has to catch a compromised release before it reaches you.

## Audit what was picked

Old doesn't automatically mean safe. [`yarn npm audit`](/cli/npm/audit) checks your resolved versions against the registry's security advisories:

```sh fails
yarn npm audit
```

The `lodash` entries report vulnerabilities discovered in `4.17.21` since it was released; `Vulnerable Versions` shows that newer releases fixed them—the exact ones your 2000-day gate held back. The remaining entries aren't vulnerabilities: those versions of `core-js` and `left-pad` were deprecated by their authors, which `yarn npm audit` flags too (pass `--no-deprecations` to hide them).

## Ask for a recent release

Try requesting `4.18.1`, which includes the fixes:

```sh fails
yarn add lodash@4.18.1
```

Yarn finds no matching candidate: the release exists, but it's too young for the age gate—just like requesting a version published an hour ago under the default 1-day gate.

## Approve that release

A gate that delays attacks also delays urgent security fixes. For a one-off install, `yarn add` and `yarn up` accept `--no-time-gate`. To record an exception in the project itself, list the package in [`npmPreapprovedPackages`](/configuration/yarnrc#field-npmpreapprovedpackages):

```diff yaml
 npmMinimalAgeGate: 2000d
+npmPreapprovedPackages:
+  - lodash@4.18.1
```

<!-- check: preapproved -->

```sh
yarn add lodash@4.18.1
```

That release installs cleanly while every other package still waits out the gate. Entries can also be version ranges or patterns such as `@my-company/*` for internal packages you publish yourself.

The age gate only runs during version resolution. Once a version is recorded in [yarn.lock](file:yarn.lock), Yarn installs it without re-checking its age—so teammates and CI get `4.18.1` straight from the lockfile.

## Reject trust downgrades

How a release was published says something too. Many packages now publish from their CI with a [provenance attestation](https://docs.npmjs.com/generating-provenance-statements), which links each release to the source commit and workflow that built it, or through [trusted publishing](https://docs.npmjs.com/trusted-publishers), which doesn't involve a long-lived token that could leak. Someone who stole a maintainer's token can publish from their own machine, but can't produce that evidence—so a release lacking the evidence its predecessors had deserves suspicion.

Yarn doesn't check this by default. Turn on [`npmTrustPolicy`](/configuration/yarnrc#field-npmtrustpolicy) in [.yarnrc.yml](file:.yarnrc.yml):

```diff yaml
 npmPreapprovedPackages:
   - lodash@4.18.1
+npmTrustPolicy: no-downgrade
```

<!-- check: trust-policy -->

`chokidar` 4.0.1 was published with a provenance attestation, but the next two releases, 4.0.2 and 4.0.3, weren't. Ask for 4.0.3, with `--no-time-gate` since all of them are younger than the 2000-day gate:

```sh fails
yarn add chokidar@4.0.3 --no-time-gate
```

Yarn refuses it: `chokidar@4.0.3, was published without trust evidence, whereas chokidar@4.0.1 was published with a provenance attestation before it`. Nothing says that this release is malicious—a maintainer publishing from their own machine looks the same—but a stolen token would look exactly like this.

## Install a trusted release

Like the age gate, the trust policy only filters which versions are eligible. Ask for any 4.x release instead:

```sh
yarn add chokidar@^4.0.0 --no-time-gate
```

This time the install succeeds: Yarn skipped 4.0.3 and 4.0.2, and installed 4.0.1, the newest release that didn't lose the evidence of the ones before it (run `yarn why chokidar` to check).

The trust policy follows the same rules as the age gate: [`npmPreapprovedPackages`](/configuration/yarnrc#field-npmpreapprovedpackages) lets the releases you vetted through, `yarn add` and `yarn up` accept `--no-trust-gate` for a one-off install, and the versions already recorded in [yarn.lock](file:yarn.lock) aren't checked again.
