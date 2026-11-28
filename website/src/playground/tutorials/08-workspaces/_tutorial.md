Larger projects are often split into several packages living in the same repository — a *monorepo*. Yarn calls these packages *workspaces*: they share one install and one lockfile, and can depend on each other without being published.

## List the workspaces

Here, the `workspaces` field of the root [package.json](file:package.json) declares that every folder of `packages` is one.

```sh
yarn workspaces list
```

## Install them all

A single install, run from anywhere in the repository, takes care of all of them.

```sh
yarn install
```

## Depend on another workspace

The app would like to use the helpers of `@acme/utils`. Commands are forwarded to a workspace with `yarn workspace <name>`.

```sh
yarn workspace @acme/app add @acme/utils
```

Look at [packages/app/package.json](file:packages/app/package.json): Yarn noticed that the package is part of the project, and recorded it with the `workspace:` protocol. The app will always use the local sources rather than a release from the registry.

## Add a regular dependency

The same goes for regular dependencies.

```sh
yarn workspace @acme/utils add ms
```

Both workspaces are still locked in the one [yarn.lock](file:yarn.lock) at the root.

## Run a script everywhere

Each workspace defines a `check` script. `yarn workspaces foreach` runs a command in several workspaces at once; `--all` selects every one of them.

```sh
yarn workspaces foreach --all run check
```

> There's much more to workspaces: running tasks in dependency order, only on what changed since a branch, enforcing rules across packages… The [workspaces documentation](/concepts/workspaces) is the place to continue.
