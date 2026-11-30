You pull the latest changes, start the app, and it crashes on a module it can't find: someone added a dependency, and you forgot to run `yarn install`. Again.

Yarn 6 does the remembering for you. Before a command that needs the project to be installed — running a script, most of the time — it checks whether the manifest changed since the last install, and installs first when it did. That's a *lazy install*.

## Start the app without installing

This project is in the state of a fresh clone: nothing is installed. Its `start` script runs [app.sh](file:app.sh), a stand-in for a real app, which lists the dependencies it finds in `node_modules`. There's no such folder yet; start the app anyway.

```sh
yarn start
```

The app found `ms`, in a `node_modules` folder that just appeared in the file tree. Yarn saw that the project had never been installed, and took care of it before running the script. An install that takes a while shows an `Installing dependencies...` spinner; other than that, a lazy install prints nothing unless it fails.

> This project is set up to install its packages into `node_modules` — that's the one line of [.yarnrc.yml](file:.yarnrc.yml) — so that a shell script can look at them. The next tutorial is about that setting; lazy installs work the same without it.

## Add a dependency by hand

Editing the manifest yourself is another way to end up with an install that's out of date. Add `picocolors` to [package.json](file:package.json):

```diff json
   "dependencies": {
-    "ms": "^2.1.3"
+    "ms": "^2.1.3",
+    "picocolors": "^1.1.1"
   }
```

<!-- check: picocolors-added -->

Then start the app again, without installing anything.

```sh
yarn start
```

`picocolors` is loaded. Yarn noticed that [package.json](file:package.json) had changed since the last install, and ran a complete one: the package was resolved, written to `node_modules`, and locked in [yarn.lock](file:yarn.lock) — have a look.

Scripts aren't special here: `yarn why`, `yarn info`, `yarn exec` and the other commands that rely on the install start with the same check.

## Put the change aside

More often than not, it's git that changes the manifest: a pull, a switch to another branch, or a stash, which takes uncommitted changes away. Try that one.

```sh
git stash
```

[package.json](file:package.json) and [yarn.lock](file:yarn.lock) are back to what was committed. But git doesn't track `node_modules`, where `picocolors` still is: unfold the folder in the file tree to see it. That's the state a project is in after a switch to a branch with other dependencies.

## Start the app once more

`picocolors` is gone from the manifest, but not from `node_modules`. So what does the app load now?

```sh
yarn start
```

Only `ms`: Yarn brought `node_modules` back in line with the manifest before starting the app. Whatever you check out, scripts run with the dependencies it declares.

The check itself costs next to nothing. Yarn compares when the manifest and the settings were last modified with when the last install ran: nothing more recent, nothing to do.

> It also means that a change to `yarn.lock` alone goes unnoticed. After a pull that only brings a new lockfile (a colleague upgraded the dependency of a dependency, say), `yarn install` is still yours to run.

## Keep CI strict

On your machine, an install that updates the lockfile by itself is convenient. On CI it would hide the very mistake that `--immutable` reported in the previous tutorial: a manifest committed without the lockfile that goes with it.

Lazy installs follow the `enableImmutableInstalls` setting. A CI would turn it on through the `YARN_ENABLE_IMMUTABLE_INSTALLS` environment variable; here, add it to [.yarnrc.yml](file:.yarnrc.yml):

```diff yaml
 nodeLinker: node-modules
+enableImmutableInstalls: true
```

<!-- check: immutable -->

Then make the same change as before to [package.json](file:package.json):

```diff json
   "dependencies": {
-    "ms": "^2.1.3"
+    "ms": "^2.1.3",
+    "picocolors": "^1.1.1"
   }
```

<!-- check: picocolors-again -->

And start the app.

```sh fails
yarn start
```

Same edit, same command, opposite result: Yarn printed what the install would change in the lockfile, and stopped there. The app didn't start.

> CI jobs should still begin with `yarn install --immutable`: it fails for the same reason, before anything else runs. More about [`enableImmutableInstalls`](/configuration/yarnrc#field-enableimmutableinstalls) in the settings reference, along with [`lazyInstallMode`](/configuration/yarnrc#field-lazyinstallmode), which narrows lazy installs down to the part of a monorepo you're working in.
