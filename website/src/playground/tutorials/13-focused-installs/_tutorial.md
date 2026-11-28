The workspaces of a monorepo share one install. That's convenient, until the repository holds dozens of them and you only work on one: every clone, every CI job, every Docker image pays for the dependencies of all the others. A *focused* install covers the workspaces you name and the workspaces they depend on, nothing else.

This repository has four workspaces: `@acme/app`, which depends on `@acme/utils`, and two that have nothing to do with them, `@acme/docs` and `@acme/admin`. It uses the `node-modules` linker, so that what gets installed shows up as a folder in the file tree.

## Focus on one workspace

You just cloned the repository to work on the app. Rather than running `yarn install`, tell Yarn which workspace you're interested in.

```sh
yarn workspaces focus @acme/app
```

Yarn fetched three packages: `minimist` and `@types/minimist`, which the app depends on, and `camelcase`, which `@acme/utils` depends on. The app needs that workspace, so it's part of the install too.

The [lockfile](file:yarn.lock) lists two more packages: `slugify` for the docs and `lodash` for the admin, the latter weighing 1.5 MiB by itself. Neither was downloaded. Unfold `node_modules` in the file tree: they aren't there.

## Run a script

To look at `node_modules` from the terminal, the app has an `installed` script that lists its content (it's in [packages/app/package.json](file:packages/app/package.json)). Run it.

```sh
yarn workspace @acme/app run installed
```

`lodash` and `slugify` are there, and nobody asked for them. (`monorepo` and what's inside `@acme` are links to the workspaces themselves.)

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

Every package was already in Yarn's cache, so there was nothing to fetch and not much to report. But `node_modules` is back to what the app needs.

## Run the script again

Same command as two steps ago.

```sh
yarn workspace @acme/app run installed
```

This time the install was left alone. Yarn checked that it covers `@acme/app` and the workspaces it depends on, and that's all this command needs.

## Work on another workspace

So what happens with the workspaces you didn't focus on? The docs have the same script; run it from there.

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

Look at `node_modules` in the file tree: `@types`, which held the only development dependency of the app, is gone. So is `slugify`, because focusing replaces the previous focus. What's left is what `@acme/app` needs at runtime.

To install every workspace that way, use `--all` instead of a name: `yarn workspaces focus --all --production` is what replaces the `yarn install --production` of older releases.

## Go back to a full install

A focus isn't something you have to undo. A plain install always covers the whole project.

```sh
yarn install
```

The four workspaces are installed again, development dependencies included.

> `yarn workspaces focus` accepts several workspaces, and focuses on the one you're in when you name none. See its [reference](/cli/workspaces/focus), and the [`lazyInstallMode`](/configuration/yarnrc#field-lazyinstallmode) setting.
