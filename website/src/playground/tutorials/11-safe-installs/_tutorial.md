Attacks on the npm ecosystem tend to look alike: someone gets hold of the right to publish a package that people trust, pushes a release that runs something of theirs on every machine that installs it, and a few hours go by before anybody notices.

Yarn's defaults get in the way at each step: it only fetches code from places you approved, it doesn't let dependencies run commands during an install, and it leaves new releases alone until they've been public for a while. This project is a few years old, and runs into all three.

## Install the project

[package.json](file:package.json) lists two dependencies. One of them, `left-pad`, doesn't come from the npm registry: `github:left-pad/left-pad` asks for whatever that repository contains at the moment.

```sh fails
yarn install
```

Yarn refused to contact the repository: the request `has been blocked because it doesn't match any of the patterns in 'approvedGitRepositories'`.

Code taken from a repository skips what a registry guarantees, starting with the fact that a published release can't be modified afterwards. Yarn thus only fetches git dependencies from the repositories listed in the [`approvedGitRepositories`](/configuration/yarnrc#field-approvedgitrepositories) setting, wherever in the dependency tree they're asked for, and that list starts empty.

## Use the published release

The project could approve the repository, with a pattern such as `https://github.com/left-pad/*`. That would only say where code may come from, though, not that it can be trusted. Since nothing here needs unreleased code, the better fix is to depend on a release from the registry:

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

The install goes through, and ends with a line the previous tutorials never showed: `core-js@npm:2.6.10 lists build scripts, but its build has been explicitly disabled through configuration`.

A package can declare *install scripts* (`preinstall`, `install`, `postinstall`): commands to run on your machine once it's installed, usually to compile native code. It's also the shortest path for a malicious release, since those commands can do anything you can, reading your tokens and SSH keys included. So Yarn doesn't run the scripts of dependencies; the configuration the message refers to is [`enableScripts`](/configuration/yarnrc#field-enablescripts), which is off by default.

## Allow one package to build

Some packages don't work without their script. Rather than turning `enableScripts` on for the whole tree, allow them one at a time, in the [`dependenciesMeta`](/configuration/manifest#field-dependenciesmeta) field of [package.json](file:package.json).

Let's do it for core-js. Its `postinstall` script is `node postinstall || echo "ignore"`, which runs a file that prints a message asking to support the project.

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

Then install with `--inline-builds`, to see what the scripts print (it's hidden otherwise).

```sh
yarn install --inline-builds
```

This time Yarn ran the script: `core-js@npm:2.6.10 must be built because it never has been before`. The log that follows shows its two halves. `node` isn't available in this sandbox, hence the line under `STDERR`; the script then fell back on `echo`, hence the `ignore` under `STDOUT`.

This one is harmless, but nothing restricts what an install script does. Listing the packages allowed to run one in `package.json` means that each addition shows up in a diff, for someone to review.

## Make releases wait

Install scripts aren't the only way in: a malicious release can also wait for your application to load it. What works against it is time, as compromised releases tend to be noticed and removed within hours or days. Yarn therefore ignores releases that are too recent — published less than a day ago by default, a delay set by [`npmMinimalAgeGate`](/configuration/yarnrc#field-npmminimalagegate).

Releases that young are hard to come by on demand. For the sake of the demonstration, stretch the delay to 2000 days, about five and a half years, in [.yarnrc.yml](file:.yarnrc.yml):

```diff yaml
 # The settings of the project.
+
+npmMinimalAgeGate: 2000d
```

<!-- check: age-gate -->

Then add lodash, a package that still gets new releases.

```sh
yarn add lodash
```

Nothing unusual in the output: the gate doesn't make installs fail, it changes what they pick.

## Check what was picked

See which lodash the project ended up with.

```sh
yarn why lodash
```

4.17.21, a release from February 2021, although the registry has more recent ones. They're too young for this project; as far as it's concerned, they don't exist yet.

> A real project would keep the default, or stretch it to a few days: the longer the delay, the more time others have to catch a bad release before you get it.

## Audit what was picked

Old doesn't mean safe, though. [`yarn npm audit`](/cli/npm/audit) asks the registry which advisories are known for the versions the project depends on.

```sh fails
yarn npm audit
```

The entries about lodash are vulnerabilities found in 4.17.21 since it came out; `Vulnerable Versions` shows that later releases fixed them, the very ones the gate keeps away. The other entries aren't vulnerabilities: these releases of core-js and left-pad were marked as deprecated by their authors, which the audit reports as well (`--no-deprecations` leaves them out).

## Ask for a recent release

Ask for one of the releases that have the fixes, 4.18.1.

```sh fails
yarn add lodash@4.18.1
```

Yarn finds no candidate: the release exists, but it's too recent for this project. That's also what you would get with the default delay when asking for a version published an hour ago.

## Approve that release

A gate that delays attacks delays fixes just as much. For a one-off, `yarn add` and `yarn up` accept a `--no-time-gate` flag. To make the exception part of the project instead, list the release in [`npmPreapprovedPackages`](/configuration/yarnrc#field-npmpreapprovedpackages):

```diff yaml
 npmMinimalAgeGate: 2000d
+npmPreapprovedPackages:
+  - lodash@4.18.1
```

<!-- check: preapproved -->

```sh
yarn add lodash@4.18.1
```

It goes through, for that release only: every other one still has to wait. Entries can also be ranges or name patterns, such as `@my-company/*` for packages you publish yourself.

The gate only matters when Yarn picks a version. What's recorded in [yarn.lock](file:yarn.lock) gets installed without being checked against it again: your teammates and your CI get 4.18.1 from the lockfile, whatever its age.
