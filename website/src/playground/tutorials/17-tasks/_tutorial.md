In a monorepo, packages build on top of each other: the app needs its libraries built first, and those libraries may depend on others. Plain `package.json` scripts know nothing about that graph, so build order usually ends up buried in a README or chained together with `&&`.

*Tasks* teach Yarn that build order. A `taskfile` declares what each task depends on, and Yarn runs every prerequisite in order—in parallel wherever possible.

## Try building the app directly

This repository has four workspaces: `@acme/app` depends on `@acme/ui` and `@acme/api`, and `@acme/ui` depends on `@acme/utils`. Each has a `build` script writing `bundle.js`, and the app's build script in [packages/app/package.json](file:packages/app/package.json) concatenates its dependencies' bundles.

Nothing has been built yet. Try building the app on its own:

```sh fails
yarn workspace @acme/app run build
```

The script ran immediately and failed because `@acme/ui` and `@acme/api` haven't produced their bundles yet. Building everything cleanly means running all four scripts in the order implied by workspace `dependencies`.

## Describe what a build depends on

Define tasks in the root [taskfile](file:taskfile): a task name, a colon, and any tasks that must finish first. Add a shared `build` task:

```diff
 # The tasks of the project
+
+@defaultTask
+build: *:build
```

<!-- check: build-task -->

- `@defaultTask` supplies this task to every non-root workspace in the project.
- `*:build` waits for the `build` task of every workspace the current one depends on (`@acme/ui:build` would target a single workspace).
- Tasks matched by a glob pattern like `*:build` run in parallel with each other automatically (when listing *separate* entries in one dependency list, add `&` to run them concurrently, such as `lint& typecheck&`).

Because this default task has no commands of its own, Yarn runs each workspace's matching `build` script once its dependencies finish. Build the app as a task now:

```sh
yarn workspace @acme/app tasks run build
```

Each log line is prefixed with the task that produced it. `@acme/utils` and `@acme/api` built side by side first since neither depends on the other; `@acme/ui` waited for `@acme/utils`; and `@acme/app` ran once everything it needs was ready.

`yarn run build` still executes the script by itself—`yarn tasks run build` is what pulls in its task dependencies.

> By default, Yarn runs as many tasks concurrently as the machine has CPUs. Because this browser sandbox has only one CPU, [.yarnrc.yml](file:.yarnrc.yml) raises [`taskConcurrency`](/configuration/yarnrc#field-taskconcurrency) so parallel tasks can overlap.

## Add a task with its own commands

Tasks can also define commands directly on indented lines below their header. Add a `test` task that checks each workspace's bundle for leftover `FIXME` comments:

```diff
 @defaultTask
 build: *:build
+
+@defaultTask
+test: build
+  echo "Looking for leftovers"
+  ! grep -n FIXME bundle.js
```

<!-- check: test-task -->

Without a workspace prefix, `build` refers to the `build` task in the same workspace. Because `grep` exits 0 when it finds a match, `!` flips a match into a failure.

Run the new task in `@acme/api`:

```sh
yarn workspace @acme/api tasks run test
```

`@acme/api` has neither a `test` script nor its own `taskfile`: it inherits `test` from the root `taskfile` and executes those commands inside `packages/api`. Yarn built `@acme/api` first and skipped the other workspaces because `@acme/api` doesn't depend on them.

## Run a task across every workspace

Pass `-A` (or `--all`) to run a task in every workspace that defines or inherits it:

```sh fails
yarn tasks run -A test
```

Yarn merges all four workspaces into a single task graph—each build runs once even when multiple tasks wait on it, and each workspace's tests start as soon as its own bundle is ready.

Then `@acme/ui`'s tests caught a `FIXME` and exited with code 1. Yarn stopped the run immediately: `@acme/app`'s build was cancelled and its tests never started.

## Keep going and filter the output

Two flags make full-repo runs much easier to act on: `--continue` keeps running tasks that don't depend on a failed task, and `--errors-only` hides logs from tasks that passed.

```sh fails
yarn tasks run -A --continue --errors-only test
```

Now you only see failing task output and a summary. Both `@acme/ui` and `@acme/app` fail on the same `FIXME` line because the app bundles `@acme/ui`.

## Fix the failure

Remove the leftover comment in [packages/ui/index.js](file:packages/ui/index.js):

```diff javascript
-const debug = true; // FIXME: disable
+const debug = false;
```

<!-- check: leftover -->

Then run the tests again:

```sh
yarn tasks run -A --errors-only test
```

One clean summary line: eight tasks—four builds, four tests—with nothing failing. Notice the builds ran again: Yarn orchestrates task order, it doesn't cache build artifacts.

> You can also scope runs to changed workspaces (`--since`) or matching patterns (`--from`): see [`yarn tasks run`](/cli/tasks/run) and [Task dependencies](/concepts/tasks). Coming from Turborepo? See [Migrating from Turbo](/getting-started/migrating-from-turbo).
