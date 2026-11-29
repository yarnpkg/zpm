The workspaces of a monorepo share one install. That's convenient, until the repository holds dozens of them and you only work on one: every clone, every CI job, every Docker image pays for the dependencies of all the others. A *focused* install covers the workspaces you name and the workspaces they depend on, nothing else.

This repository has four workspaces: `@acme/app`, which depends on `@acme/utils`, and two that have nothing to do with them, `@acme/docs` and `@acme/admin`. It uses the `node-modules` linker, so that what gets installed can be seen in a folder; focused installs work the same with Plug'n'Play.

## Focus on one workspace

You just cloned the repository to work on the app. Rather than running `yarn install`, tell Yarn which workspace you came for.

```sh
yarn workspaces focus @acme/app
```

Yarn fetched three packages, 75 KiB in all: `minimist` and `@types/minimist`, which the app depends on, and `camelcase`, which `@acme/utils` depends on. The app needs that workspace, so it's part of the install too.

The [lockfile](file:yarn.lock) lists two more packages: `slugify` for the docs and `lodash` for the admin, the latter weighing 1.5 MiB by itself. Neither was downloaded. Unfold the `node_modules` folder at the top of the file tree: they aren't there.

## Run a script

To look at that folder from the terminal, the app has an `installed` script that lists its content (see [packages/app/package.json](file:packages/app/package.json)). Run it.

```sh
yarn workspace @acme/app run installed
```

`lodash` and `slugify` are there now, and nobody asked for them. (`monorepo` and what's inside `@acme` are links to the workspaces themselves.)

That was a lazy install: before it runs a script, Yarn checks that the install is up to date, and by default that means the install of the *whole* project. It found one that covered only part of it, and completed it without a word. With the default settings, a focused install doesn't survive the first `yarn run`.

## Keep lazy installs focused

The `lazyInstallMode` setting decides what those automatic installs cover: `all`, the default, or `focused`. Add it to [.yarnrc.yml](file:.yarnrc.yml):

```diff yaml
 nodeLinker: node-modules
+lazyInstallMode: focused
```

<!-- check: lazy-focused -->

Then focus on the app again.

```sh
yarn workspaces focus @acme/app
```

Every package was already in Yarn's cache, so there was nothing to fetch and little to report. But `node_modules` is back to what the app needs.

## Run the script again

Same command as two steps ago.

```sh
yarn workspace @acme/app run installed
```

This time the install was left alone: it covers `@acme/app` and the workspace it depends on, and that's all this command needs.

## Work on another workspace

What about the workspaces you didn't focus on? The docs have the same script. Run it there.

```sh
yarn workspace @acme/docs run installed
```

`slugify`, the dependency of `@acme/docs`, has appeared: before running the script, Yarn extended the install to the workspace the command runs in. `lodash` is still missing, since nothing was run in `@acme/admin`.

That's the whole idea: focus once on what you came for, and the install follows you around the repository, never growing more than it has to.

> Lazy installs extend a focused install, they don't start one. On a fresh clone, the first of them installs the whole project whatever the setting: begin with `yarn workspaces focus`.

## Leave development dependencies out

Focusing is also how the Docker image of a single service gets built. In there, development dependencies are dead weight too; `--production` leaves them out.

```sh
yarn workspaces focus @acme/app --production
```

Once more there was nothing to fetch, and Yarn stayed quiet. But the top-level `node_modules` lost two entries: `@types`, which held the only development dependency of the app, and `slugify`, because focusing replaces the previous focus rather than adding to it. What's left is what `@acme/app` needs at runtime.

To install every workspace that way, pass `--all` rather than names: `yarn workspaces focus --all --production` is what replaces the `yarn install --production` of older releases.

## Run the script one last time

A script brought `lodash` back at the beginning. Would one bring the development dependencies back now?

```sh
yarn workspace @acme/app run installed
```

No: the production install was left as it was. A container can start its service with `yarn run` and stay as small as it was built.

That holds as long as `lazyInstallMode` is `focused`. With the default, that first script would install the whole project again, development dependencies included.

> Nothing has to be undone afterwards: a plain `yarn install` always covers the whole project. `yarn workspaces focus` also accepts several names, and focuses on the workspace you're in when given none; see its [reference](/cli/workspaces/focus) and the [`lazyInstallMode`](/configuration/yarnrc#field-lazyinstallmode) setting.
