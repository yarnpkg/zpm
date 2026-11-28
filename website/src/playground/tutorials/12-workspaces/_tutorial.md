Larger projects are often split into several packages living in the same repository — a *monorepo*. Yarn calls these packages *workspaces*: they share one install and one lockfile, and can depend on each other without being published.

Declaring them is the easy part. What takes some getting used to is running commands in the right workspaces, in the right order.

## List the workspaces

The `workspaces` field of the root [package.json](file:package.json) declares that every folder of `packages` is a workspace.

```sh
yarn workspaces list
```

Three packages, plus the root of the project (`.`), which is a workspace like any other. Only their paths are printed; `--json` gives their names too. Two of them are related: [packages/app/package.json](file:packages/app/package.json) depends on `@acme/utils`, through a range that starts with `workspace:`. We'll come back to it.

## Run a script in a workspace

Each package has a `build` script. `yarn workspace <name>` runs a command in the workspace of that name, wherever you are in the repository. Use it to build the app.

```sh fails
yarn workspace @acme/app run build
```

The script did run in `packages/app`, and that's where it failed. As [its manifest](file:packages/app/package.json) shows, it bundles the app with the *build* of the utils, `../utils/dist/index.js`, which nobody produced yet. A dependency between two workspaces is also a dependency between their builds: the utils have to go first.

> A path works as well as a name: `yarn packages/app build`. And from inside `packages/app`, a plain `yarn build` is all it takes.

## Run it everywhere

Building workspaces one at a time, in an order you'd have to remember, doesn't go very far. `yarn workspaces foreach` runs a command in several workspaces; `--all` selects every one of them.

```sh fails
yarn workspaces foreach --all run build
```

Each line starts with the workspace it comes from. The cli and the utils were built, but look at the first block: `@acme/app` exited with code 1, like in the previous step. Workspaces were visited in alphabetical order, so the app was built before the utils it needs. The root wasn't visited at all: workspaces that don't have the script are skipped.

> Since the utils did get built in the end, running the same command a second time would succeed. That's what makes this mistake hard to notice: it works on a machine where old builds are lying around, and fails on a fresh checkout — typically on CI.

## Build dependencies first

With `--topological`, a workspace only starts once the workspaces it depends on are done.

```sh
yarn workspaces foreach --all --topological run build
```

The utils went first this time, and the app found what it was looking for: see [packages/app/dist/bundle.js](file:packages/app/dist/bundle.js). The order comes straight from the `workspace:` dependencies declared in the manifests; there's nothing else to maintain.

> Add `--parallel` to build the workspaces that don't depend on each other at the same time, and `--jobs` to cap how many run at once. The usual incantation is `yarn workspaces foreach -Ap --topological run build`.

## Build only what changed

In a large repository, rebuilding and testing everything for a one-line change is a waste of time. Since the project is a git repository, Yarn can tell which workspaces a change affects.

Make one: in [packages/utils/index.js](file:packages/utils/index.js), change the greeting.

```diff javascript
-const greeting = `Hello`;
+const greeting = `Hello, world`;
```

<!-- check: greeting -->

`--since` selects the workspaces whose files differ from the main branch, whether the changes are committed or not; here, that's the edit you just made. `--recursive` adds the workspaces that depend on them.

```sh
yarn workspaces foreach --since --recursive --topological run build
```

Two workspaces were built: the utils because you just edited them, and the app because it depends on them — its [bundle](file:packages/app/dist/bundle.js) has the new greeting. The cli has nothing to do with this change, and was left alone.

> `--since` compares with `main` or `master`, unless told otherwise by the [`changesetBaseRefs`](/configuration/yarnrc#field-changesetbaserefs) setting or by an explicit ref: `--since=origin/main`. To see the selection without running anything, `yarn workspaces list` takes the same two flags.

## Depend on another workspace

The cli would like to use that greeting too. `yarn add` accepts the name of a workspace just like the name of a package from the registry.

```sh
yarn workspace @acme/cli add @acme/utils
```

Look at [packages/cli/package.json](file:packages/cli/package.json). Next to `picocolors`, which comes from the registry, `@acme/utils` was recorded as `workspace:^`: Yarn noticed that a package of that name is part of the project. The `workspace:` protocol means that the cli always uses the folder from the repository, never a published release. The link went to [yarn.lock](file:yarn.lock) as well: there's a single one, at the root, for all the workspaces.

The `^` only matters the day the cli is published. Other package managers wouldn't know what to do with `workspace:^`, so Yarn replaces it in the published manifest by a regular range built from the version the utils have at that time: `^1.0.0` here. Likewise `workspace:~` would become `~1.0.0`, and `workspace:*` the exact `1.0.0`.

> `yarn why` knows about workspaces too: `yarn why @acme/utils` lists the ones that depend on the utils.

## Build what a workspace needs

Without `--since`, `--recursive` follows dependencies the other way: it selects a workspace along with everything it depends on. `--from` tells which workspace to start from.

```sh
yarn workspaces foreach --recursive --topological --from @acme/cli run build
```

The utils, then the cli: the dependency you added a moment ago is already taken into account. The app isn't needed by the cli, so it wasn't built. From inside `packages/cli`, `--from` can be left out, as the selection starts from the workspace you're in.

> `yarn workspaces foreach` has a few more ways to select workspaces, such as `--include` and `--exclude`; they're listed in its [reference](/cli/workspaces/foreach). Installs can be narrowed down to what a workspace needs as well: that's the topic of the next tutorial.
