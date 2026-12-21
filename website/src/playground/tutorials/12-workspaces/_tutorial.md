Larger codebases are often organized as multiple packages inside one repository—a *monorepo*. Yarn calls these local packages *workspaces*: they share one install and one lockfile, and can depend on each other without publishing.

Declaring workspaces is easy. What takes practice is running commands across the right workspaces in the right order.

## List the workspaces

The `workspaces` field in the root [package.json](file:package.json) declares that every directory in `packages/` is a workspace.

```sh
yarn workspaces list
```

You'll see three packages plus the repository root (`.`), which is also a workspace. Pass `--json` to print their names alongside their paths. Two of them are linked: [packages/app/package.json](file:packages/app/package.json) depends on `@acme/utils` using a `workspace:` range.

## Run a script in one workspace

Each package defines a `build` script. `yarn workspace <name>` runs a command inside that workspace from anywhere in the repository. Try building `@acme/app`:

```sh fails
yarn workspace @acme/app run build
```

The script ran inside `packages/app` and failed. As [its manifest](file:packages/app/package.json) shows, it reads `../utils/dist/index.js`—the build output of `@acme/utils`, which hasn't been built yet. A dependency between two workspaces means `@acme/utils` must be built first.

> You can also pass a relative path instead of `yarn workspace <name>`: `yarn packages/app build`. From inside `packages/app`, plain `yarn build` is enough.

## Run it across all workspaces

Running workspace builds by hand in the right order doesn't scale. `yarn workspaces foreach` runs a command across multiple workspaces; `--all` selects every workspace.

```sh fails
yarn workspaces foreach --all run build
```

Each output block is labeled with its workspace. `@acme/cli` and `@acme/utils` succeeded, yet look at the first block: `@acme/app` exited with code 1. Workspaces ran in alphabetical order, so `@acme/app` started before `@acme/utils` had produced `dist/index.js`. The root workspace was skipped because it has no `build` script.

> Because `@acme/utils` did get built at the end, running the exact same command a second time would appear to pass. That's what makes missing build ordering tricky: it works locally with leftover `dist/` folders and breaks on a clean CI checkout.

## Build dependencies first

Add `--topological` so each workspace waits until every workspace it depends on has finished:

```sh
yarn workspaces foreach --all --topological run build
```

This time `@acme/utils` built first and `@acme/app` succeeded—open [packages/app/dist/bundle.js](file:packages/app/dist/bundle.js) to see the combined output. Yarn derives the order directly from your `workspace:` dependencies.

> Add `--parallel` to build independent workspaces concurrently and `--jobs` to cap concurrency. A common build command is `yarn workspaces foreach -Ap --topological run build`.

## Build only what changed

In a large monorepo, rebuilding every package for a one-line edit wastes time. Because this project is a git repository, Yarn can determine which workspaces are affected by your changes.

Edit the greeting in [packages/utils/index.js](file:packages/utils/index.js):

```diff javascript
-const greeting = `Hello`;
+const greeting = `Hello, world`;
```

<!-- check: greeting -->

`--since` selects workspaces whose files differ from the main branch (committed or uncommitted), and `--recursive` adds every workspace that depends on them:

```sh
yarn workspaces foreach --since --recursive --topological run build
```

Only two workspaces rebuilt: `@acme/utils` (which you edited) and `@acme/app` (which depends on it—its [bundle](file:packages/app/dist/bundle.js) now contains the new greeting). `@acme/cli` is unaffected and was skipped.

> `--since` diffs against `main` or `master` by default (configurable via [`changesetBaseRefs`](/configuration/yarnrc#field-changesetbaserefs) or explicitly with `--since=origin/main`). Pass the same flags to `yarn workspaces list` to preview the selection without running anything.

## Depend on another workspace

Now let `@acme/cli` use `@acme/utils` too. `yarn add` accepts local workspace names just like npm packages:

```sh
yarn workspace @acme/cli add @acme/utils
```

Open [packages/cli/package.json](file:packages/cli/package.json). Next to `picocolors` (from npm), Yarn added `"@acme/utils": "workspace:^"` because it matched a workspace in this repo. The `workspace:` protocol guarantees `@acme/cli` always resolves to the local folder rather than a published release—and because Yarn 6 reads workspace links directly from manifests, adding a workspace-to-workspace dependency doesn't even touch `yarn.lock`.

The `^` only matters if `@acme/cli` is ever published. Other package managers don't understand `workspace:^`, so `yarn pack` and `yarn npm publish` replace it in the published manifest with a standard range built from `@acme/utils`'s version (`^1.0.0` here; `workspace:~` becomes `~1.0.0`, and `workspace:*` becomes `1.0.0`).

> `yarn why` works for workspaces too: `yarn why @acme/utils` shows every workspace depending on it.

## Build what one workspace needs

Without `--since`, `--recursive` follows dependencies in the other direction, selecting a workspace plus everything it depends on. Use `--from` to pick the starting workspace:

```sh
yarn workspaces foreach --recursive --topological --from @acme/cli run build
```

`@acme/utils` built first, followed by `@acme/cli`—your newly added dependency is already reflected in the graph—while `@acme/app` wasn't built because `@acme/cli` doesn't need it. From inside `packages/cli`, you can omit `--from`.

> `yarn workspaces foreach` also supports `--include` and `--exclude`; see its [CLI reference](/cli/workspaces/foreach). You can scope *installs* to a single workspace and its dependencies too—that's the next tutorial.
