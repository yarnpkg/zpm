In a monorepo, packages are built on top of each other: the app needs its libraries built first, which may need others. Scripts know nothing about that order, so it ends up in a README, or in chains of `&&`.

*Tasks* are how Yarn learns about it. A `taskfile` tells what each task depends on; Yarn then runs everything that's needed, in order, and in parallel where it can.

## Try to build the app

This project has four workspaces: `@acme/app` depends on `@acme/ui` and `@acme/api`, and `@acme/ui` on `@acme/utils`. Each has a `build` script that writes a `bundle.js`; the one of the app, in [packages/app/package.json](file:packages/app/package.json), starts from the bundles of its two dependencies.

Nothing has been built yet. See what happens when starting with the app.

```sh fails
yarn workspace @acme/app run build
```

The script ran right away, and failed on the bundles that `@acme/ui` and `@acme/api` haven't produced yet. Getting it right takes four scripts, run in the order the `dependencies` of the workspaces imply — something Yarn is better placed to work out than we are.

## Describe what a build needs

Tasks are declared in the [taskfile](file:taskfile) at the root of the project: a name, a colon, then the tasks that must complete first. Add this one:

```diff
 # Tasks marked with @defaultTask are given to every workspace of the project
+
+@defaultTask
+build: *:build&
```

<!-- check: build-task -->

- `@defaultTask` gives the task to each workspace of the project, rather than to the root.
- `*:build` is the `build` task of every workspace the current one depends on; `@acme/ui:build` would name a single one.
- `&` lets those run at the same time.

The task has no commands of its own: in each workspace, it runs the `build` script. Build the app again, as a task this time.

```sh
yarn workspace @acme/app tasks run build
```

Each line starts with the task it comes from. `@acme/utils` and `@acme/api` were built first, side by side, since nothing ties one to the other; `@acme/ui` waited for the utils it bundles, and the app for everything else.

`yarn run build` still runs the script alone. It's `yarn tasks run build` that brings along what the build depends on.

> Yarn runs as many tasks at once as the machine has CPUs. The sandbox only has one, so [.yarnrc.yml](file:.yarnrc.yml) raises the limit with [`taskConcurrency`](/configuration/yarnrc#field-taskconcurrency).

## Add a task with commands

A task can also have its own commands, on indented lines below its name. Give every workspace a `test` task that looks for `FIXME` comments forgotten in its bundle:

```diff
 @defaultTask
 build: *:build&
+
+@defaultTask
+test: build
+  echo "Looking for leftovers in bundle.js"
+  ! grep -n FIXME bundle.js
```

<!-- check: test-task -->

No workspace is named in front of its dependency: `build` is the task of the same workspace. As for `grep`, it succeeds when it finds something, hence the `!` that turns a match into a failure.

Try the new task on `@acme/api`.

```sh
yarn workspace @acme/api tasks run test
```

`@acme/api` has no `test` task, nor a `test` script: the task comes from the root taskfile, and its commands ran in the folder of the workspace. Yarn first ran what it depends on, and nothing more — the bundles of the other workspaces aren't needed here.

## Run a task in every workspace

Until now the task ran in a single workspace, picked with `yarn workspace`. With `-A` (or `--all`), it runs in every workspace that has it.

```sh fails
yarn tasks run -A test
```

All the tasks went into a single graph: each build ran once, even when several tasks were waiting for it, and tests started as soon as their own bundle was ready, without waiting for the other workspaces.

Then the tests of `@acme/ui` found a leftover, and exited with code 1. Yarn stopped everything there: the build of the app was interrupted, its tests never started, and the command failed.

## Ask for a report

Two options make such a run easier to act on. `--continue` keeps going after a failure, with the tasks that don't depend on the one that failed, and `--errors-only` hides the output of the tasks that succeeded.

```sh fails
yarn tasks run -A --continue --errors-only test
```

What's left is the output of the tasks that failed, and a summary. There are two failures now: the tests of the app, which the previous run never reached, trip on the very same line — the app bundles `@acme/ui`, leftover included.

## Fix the problem

That line comes from [packages/ui/index.js](file:packages/ui/index.js). Deal with it:

```diff javascript
-const debug = true; // FIXME: disable
+const debug = false;
 const button = label => `<button>${capitalize(label)}</button>`;
```

<!-- check: leftover -->

Then run the tests again.

```sh
yarn tasks run -A --errors-only test
```

A single line: eight tasks — four builds, four tests — and nothing to report. The builds did run again: Yarn orders tasks, it doesn't cache their results.

> Tasks can also be limited to the workspaces changed since a branch (`--since`), or to those matching a pattern (`--from`): see [`yarn tasks run`](/cli/tasks/run), and [Task dependencies](/concepts/tasks) for all that a taskfile can express. Coming from Turborepo? [Migrating from Turbo](/getting-started/migrating-from-turbo) tells how its configuration translates.
