Workspaces in a monorepo share a single install. That's convenient until a repository holds dozens of apps and services and you only work on one: every clone, CI job, and Docker image ends up downloading dependencies for everything else. A *focused* install covers only the workspaces you name and the workspaces they depend on.

This repository has four workspaces: `@acme/app` (which depends on `@acme/utils`) and two unrelated ones, `@acme/docs` and `@acme/admin`. It uses the `node-modules` linker so you can inspect installed packages in a directory—focused installs work identically with Plug'n'Play.

## Focus on one workspace

Suppose you just cloned the repository to work on `@acme/app`. Instead of `yarn install`, focus on just that workspace:

```sh
yarn workspaces focus @acme/app
```

Yarn fetched only three packages (about 75 KiB total): `minimist` and `@types/minimist` for `@acme/app`, plus `camelcase` for `@acme/utils`, which `@acme/app` depends on.

[yarn.lock](file:yarn.lock) also includes `slugify` (for `@acme/docs`) and `lodash` (for `@acme/admin`, weighing ~1.5 MiB on its own). Neither was downloaded—expand `node_modules` in the file tree to verify they aren't there.

## Run a script

`@acme/app` has an `installed` script that lists top-level entries in `node_modules` (see [packages/app/package.json](file:packages/app/package.json)). Run it:

```sh
yarn workspace @acme/app run installed
```

Suddenly `lodash` and `slugify` are present (`monorepo` and `@acme/*` are links to the local workspaces, and `@yarnpkg` holds the lazy Node.js runtime).

That happened because of a lazy install: before running a script, Yarn checks whether the install is complete, and by default that means the *entire* project. Seeing a partial focus, Yarn quietly installed the remaining workspaces. Under default settings, a focused install doesn't survive the first `yarn run`.

## Keep lazy installs focused

The [`lazyInstallMode`](/configuration/yarnrc#field-lazyinstallmode) setting controls what lazy installs cover: `all` (default) or `focused`. Set it in [.yarnrc.yml](file:.yarnrc.yml):

```diff yaml
 nodeLinker: node-modules
+lazyInstallMode: focused
```

<!-- check: lazy-focused -->

Focus on `@acme/app` again:

```sh
yarn workspaces focus @acme/app
```

Every package was already cached, so the command finished quickly and trimmed `node_modules` back down to `@acme/app` and `@acme/utils`.

## Run the script again

Run the same script as before:

```sh
yarn workspace @acme/app run installed
```

This time Yarn left the focused install alone: it already covers `@acme/app` and its dependencies.

## Step into another workspace

What happens when you run a command in a workspace outside the current focus? `@acme/docs` has the same `installed` script—run it:

```sh
yarn workspace @acme/docs run installed
```

`slugify` (`@acme/docs`'s dependency) appeared, because Yarn extended the focus on demand to include `@acme/docs`. `lodash` is still absent since nothing touched `@acme/admin`.

Focus once on what you came for, and the install expands only to the workspaces you actually touch.

> Lazy installs *extend* an existing focus—they don't start one. On a fresh clone, the first lazy install still installs the whole repository regardless of `lazyInstallMode`, so begin with `yarn workspaces focus`.

## Strip development dependencies

Focused installs are also ideal for building a Docker image for a single service. Pass `--production` to drop `devDependencies` too:

```sh
yarn workspaces focus @acme/app --production
```

Top-level `node_modules` lost two entries: `@types` (`@acme/app`'s only dev dependency) and `slugify` (since a new `yarn workspaces focus` replaces the previous focus rather than adding to it). Only `@acme/app`'s runtime dependencies remain.

To install *every* workspace without dev dependencies, pass `--all`: `yarn workspaces focus --all --production` replaces older `yarn install --production` workflows.

## Run the script one last time

Does running a script pull the other workspaces or dev dependencies back in?

```sh
yarn workspace @acme/app run installed
```

No—the focused production install stayed intact, so a container can launch its service via `yarn run` without inflating its image.

With `lazyInstallMode: focused`, both the workspace scope and production mode are preserved. Under the default `lazyInstallMode: all`, that script would still keep production mode (leaving dev dependencies out), but it would pull the remaining workspaces' runtime dependencies back in.

> Nothing needs to be undone later: a plain `yarn install` always restores the full project. `yarn workspaces focus` also accepts multiple workspace names, or defaults to the workspace you're in when given none; see [`yarn workspaces focus`](/cli/workspaces/focus) and [`lazyInstallMode`](/configuration/yarnrc#field-lazyinstallmode).
