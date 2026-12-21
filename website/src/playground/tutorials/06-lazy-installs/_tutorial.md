You pull the latest commits, start the app, and hit a missing-module error: a teammate added a dependency and you forgot to run `yarn install`.

Yarn 6 remembers for you. Before running commands that rely on your install—such as package scripts—Yarn checks whether your manifests, lockfile, or configuration changed since the last install, and refreshes the install automatically when needed. That's a *lazy install*.

## Start the app without installing

This repository starts like a fresh clone: nothing is installed yet. Its `start` script runs [app.sh](file:app.sh), a lightweight stand-in for a real app that lists whatever dependencies it finds in `node_modules`. Even though `node_modules` doesn't exist yet, start the app:

```sh
yarn start
```

The app found `ms` inside a `node_modules` directory that just appeared in the file tree. Yarn saw the project hadn't been installed yet and installed it before executing the script. Longer lazy installs display an `Installing dependencies...` spinner; otherwise they stay quiet unless something fails.

> This project sets `nodeLinker: node-modules` in [.yarnrc.yml](file:.yarnrc.yml) so a shell script can inspect installed folders directly. The next tutorial covers linkers—lazy installs work the same with Plug'n'Play.

## Add a dependency by hand

Editing `package.json` directly is another way an install falls out of sync. Add `picocolors` to [package.json](file:package.json):

```diff json
   "dependencies": {
-    "ms": "^2.1.3"
+    "ms": "^2.1.3",
+    "picocolors": "^1.1.1"
   }
```

<!-- check: picocolors-added -->

Now start the app again without running `yarn install`:

```sh
yarn start
```

`picocolors` loaded right away. Yarn detected that [package.json](file:package.json) had changed since the last install, resolved the package, wrote it into `node_modules`, and updated [yarn.lock](file:yarn.lock).

This isn't limited to scripts: `yarn why`, `yarn info`, `yarn exec`, and other commands that read the install perform the same check.

## Revert the change with git

More often, git modifies your project files during a pull, branch switch, or stash. Simulate that with `git stash`:

```sh
git stash
```

[package.json](file:package.json) and [yarn.lock](file:yarn.lock) are back to the committed state, while `node_modules` (which git ignores) still contains `picocolors`—unfold `node_modules` in the file tree to check.

## Start the app once more

`picocolors` is gone from `package.json`, but still sitting in `node_modules`. Start the app again:

```sh
yarn start
```

Only `ms` loads now: Yarn synced `node_modules` back to the manifest before running the script.

On the happy path, this check is virtually free—Yarn compares the modification times of your manifests, `yarn.lock`, and configuration files against the last install state, and skips straight to your command when nothing changed. Even a pull that only updates `yarn.lock` is picked up automatically.

## Keep CI strict

Locally, letting a lazy install update `yarn.lock` is convenient. On CI, silent lockfile edits would mask the exact mistake `--immutable` catches: a `package.json` committed without its matching `yarn.lock`.

Lazy installs respect [`enableImmutableInstalls`](/configuration/yarnrc#field-enableimmutableinstalls), which Yarn turns on automatically on CI environments (or via `YARN_ENABLE_IMMUTABLE_INSTALLS=1`). To simulate CI inside this sandbox, enable it in [.yarnrc.yml](file:.yarnrc.yml):

```diff yaml
 nodeLinker: node-modules
+enableImmutableInstalls: true
```

<!-- check: immutable -->

Make the same edit to [package.json](file:package.json) again:

```diff json
   "dependencies": {
-    "ms": "^2.1.3"
+    "ms": "^2.1.3",
+    "picocolors": "^1.1.1"
   }
```

<!-- check: picocolors-again -->

And try starting the app:

```sh fails
yarn start
```

Same edit, same command, opposite outcome: Yarn printed what would change in `yarn.lock` and exited with an error before starting the app.

> CI jobs should still run `yarn install` (which is immutable by default on CI) as their first step so lockfile mismatches fail fast. See [`enableImmutableInstalls`](/configuration/yarnrc#field-enableimmutableinstalls) and [`lazyInstallMode`](/configuration/yarnrc#field-lazyinstallmode) in the settings reference for more options.
