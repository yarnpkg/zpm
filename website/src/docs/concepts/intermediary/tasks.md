---
category: concepts
slug: concepts/tasks
title: Task dependencies
description: Define and manage task execution order with sequential and parallel dependencies, cross-workspace dependencies, and task includes.
sidebar:
  order: 6
---

Task dependencies allow you to define the execution order of tasks in your project. When running a task, Yarn automatically resolves and executes all required dependencies first, ensuring that prerequisites are met before each task starts.

If you already use Turborepo, see [Migrating from Turbo](/getting-started/migrating-from-turbo) for equivalent task definitions and behavior differences.

## Defining tasks

Tasks are defined in a `taskfile` at the root of each workspace. Each task has a name, optional dependencies, and a script to execute:

```
build:
  echo "Building the project"

test: build
  echo "Running tests"
```

In this example, running `yarn tasks run test` will first execute `build`, then `test`. Use `yarn tasks run <name>` to explicitly run a task: `yarn run <name>` executes a matching `package.json` script first, if one exists.

Task names start with a letter or underscore and can contain letters, digits, underscores, and hyphens. Colons are reserved for `workspace:task` references. A package script with a colon in its name can still be invoked explicitly:

```text
test-ci:
  yarn run test:ci "$@"
```

## Default tasks for workspaces

Annotate a task in the **root taskfile** with `@defaultTask` to supply its definition to every **non-root workspace**:

```text
# Root taskfile
@defaultTask
build: *:build
```

Each child workspace gets a `build` task, even if it has no taskfile. The `*:build` dependency waits for the `build` tasks of its dependency workspaces. Those tasks aren't ordered against each other: they run in parallel, each one after its own dependencies.

An inherited task without commands runs the workspace's matching `package.json` script, when present, forwarding arguments to it. Otherwise, it only waits for its task dependencies.

For example, suppose `app` depends on `bridge`, which depends on `core`. Both `app` and `core` have a `build` script; `bridge` has none. Running `yarn tasks run build` in `app` follows this order:

```text
core:build   → runs core's build script
bridge:build → completes without running a command
app:build    → runs app's build script
```

The task in `bridge` preserves the dependency chain, so `app` still waits for `core` to build.

A default can also provide commands explicitly. These commands run in each workspace that inherits the task:

```text
@defaultTask
check:
  yarn run typecheck "$@"
  yarn run lint "$@"
```

A local task with the same name replaces the **entire default**, including its dependencies and commands. For example:

```text
# packages/app/taskfile
build: *:build
  yarn run build "$@"
  yarn run generate-manifest
```

Keep `*:build` in the local definition if it should still wait for dependency builds. An empty local task does not inherit commands or implicitly run a matching package script.

`@defaultTask` definitions are templates for child workspaces; they aren't tasks of the root workspace itself. The annotation supplies definitions and does not start tasks across the project.

## Sequential dependencies

By default, dependencies are sequential. Each dependency must complete before the next one starts:

```
lint:
  echo "Linting"

typecheck:
  echo "Type checking"

build: lint typecheck
  echo "Building"
```

When you run `yarn tasks run build` (or `yarn build`, if there isn't a `build` script in `package.json`), the execution order is:
1. `lint` runs first
2. `typecheck` runs after `lint` completes
3. `build` runs after `typecheck` completes

## Parallel dependencies

To run dependencies in parallel, add the `&` suffix to the dependency name:

```
lint:
  echo "Linting"

typecheck:
  echo "Type checking"

build: lint& typecheck&
  echo "Building"
```

Now when you run `yarn tasks run build`:
1. `lint` and `typecheck` run simultaneously
2. `build` runs after both complete

The number of tasks that actually run at the same time is capped by the [`taskConcurrency`](/configuration/yarnrc#field-taskconcurrency) setting, which defaults to the number of CPUs available. On a machine (or in a container) with a single CPU, parallel dependencies therefore run one at a time unless you raise it; `&` only means that they don't have to wait for each other.

## Mixing sequential and parallel dependencies

You can combine sequential and parallel dependencies in a single task definition. Tasks with `&` form parallel groups, while tasks without `&` create sequential barriers:

```
a:
  echo "Task A"

b:
  echo "Task B"

c:
  echo "Task C"

d:
  echo "Task D"

e: a b& c& d
  echo "Task E"
```

The execution order for `yarn e` is:
1. `a` runs first (sequential barrier)
2. `b` and `c` run in parallel (both have `&`)
3. `d` runs after `b` and `c` complete (sequential barrier)
4. `e` runs after `d` completes

This pattern is useful when you have a setup task that must run first, followed by independent tasks that can run in parallel, and finally tasks that need all previous work to be done.

## Cross-workspace dependencies

Tasks can depend on tasks from other workspaces that are listed as dependencies in your `package.json`. Use the `workspace:task` syntax:

```
# In packages/app/taskfile
build: pkg-utils:build pkg-core:build
  echo "Building app"
```

This ensures that both `pkg-utils` and `pkg-core` are built before `app`: `pkg-utils:build` runs first, then `pkg-core:build`. Note that `pkg-utils` and `pkg-core` must be declared as dependencies (or devDependencies) of `app` in its `package.json`.

The order of the list has to be one that the listed tasks can follow. If `pkg-utils:build` itself depended on `pkg-core:build`, it couldn't run before it, and Yarn would [report the conflict](#conflicting-orders) rather than run anything: list `pkg-core:build` first in that case.

A reference that names a workspace must lead to a task. Yarn reports an error when the workspace isn't a dependency of the current one, when no workspace has this name, or when the workspace doesn't have the task:

```
Error: Cannot depend on tasks of 'pkg-other' from 'app': not listed as a dependency
```

You can also use glob patterns to match multiple dependency workspaces:

```
# Depend on all dependency packages matching the pattern
build: @my-scope/*:build
  echo "Building after all @my-scope packages"
```

The glob pattern only matches workspaces that are both:
1. Listed as dependencies of the current workspace
2. Match the glob pattern

Among those, the workspaces that don't have the task are skipped, and a pattern that ends up matching nothing isn't an error: the task just has no dependency for it.

The tasks matched by one pattern run in parallel with each other (each one after its own dependencies), whether the pattern is followed by `&` or not.

This ensures that task dependencies follow the same dependency graph as your packages, preventing accidental coupling between unrelated workspaces.

## Parallel cross-workspace dependencies

Cross-workspace dependencies also support the parallel `&` modifier:

```
# In packages/app/taskfile
build: pkg-utils:build& pkg-core:build&
  echo "Building app"
```

Now `pkg-utils:build` and `pkg-core:build` run in parallel before `app:build`.

On a glob pattern, `&` tells how the tasks it matches are ordered with the other dependencies of the list, not with each other: `build: setup *:build` runs `setup` before the matched builds, and `build: setup& *:build&` runs it along with them.

You can mix local and cross-workspace dependencies with any combination of sequential and parallel:

```
build: setup pkg-utils:build& pkg-core:build& finalize
  echo "Building app"
```

Execution order:
1. `setup` runs first
2. `pkg-utils:build` and `pkg-core:build` run in parallel
3. `finalize` runs after both complete
4. `build` runs last

## Transitive dependencies

Yarn automatically resolves transitive dependencies. If task A depends on B, and B depends on C, running A will execute C, then B, then A:

```
# packages/pkg-a/taskfile
build:
  echo "Building pkg-a"

# packages/pkg-b/taskfile
build: pkg-a:build
  echo "Building pkg-b"

# packages/pkg-c/taskfile
build: pkg-b:build
  echo "Building pkg-c"
```

Running `yarn build` in `pkg-c` will:
1. Execute `pkg-a:build` first (no dependencies)
2. Execute `pkg-b:build` after `pkg-a` completes
3. Execute `pkg-c:build` after `pkg-b` completes

The dependency resolution computes the full transitive closure, so `pkg-c:build` knows it must wait for both `pkg-a:build` and `pkg-b:build`.

## Including tasks from other workspaces

You can include task definitions from dependency workspaces using the `include` directive. This allows you to reuse common task definitions across multiple workspaces without duplicating them.

### Basic include

To include all tasks from a dependency workspace's taskfile:

```
include pkg-utils

build: lint
  echo "Building"
```

This imports all tasks defined in `pkg-utils`'s `taskfile` into the current workspace. If `pkg-utils` has a `lint` task, it becomes available as if it were defined locally.

### Include with custom path

By default, `include` loads the `taskfile` at the root of the target workspace. You can specify a custom path:

```
include pkg-utils/tasks/common.tasks

build: lint typecheck
  echo "Building"
```

This loads tasks from `tasks/common.tasks` within the `pkg-utils` workspace instead of the default `taskfile`.

### Scoped package includes

Scoped packages are fully supported:

```
include @my-scope/my-lib

build: lint
  echo "Building"
```

You can also specify a custom path for scoped packages:

```
include @my-scope/my-lib/tasks/shared.tasks
```

### Include requirements

The include target must be declared as a dependency (or devDependency) in your `package.json`. This ensures that task includes follow the same dependency graph as your packages:

```json
{
  "name": "my-app",
  "dependencies": {
    "pkg-utils": "workspace:*"
  }
}
```

If you try to include a workspace that isn't a dependency, you'll get an error:

```
Error: Cannot include 'pkg-other' from 'my-app': not listed as a dependency
```

### Task precedence

When including tasks, local task definitions take precedence over included ones. If both your taskfile and an included taskfile define the same task name, your local definition is used:

```
include pkg-utils

# This overrides any 'build' task from pkg-utils
build:
  echo "Custom build"
```

### Multiple includes

You can include from multiple workspaces:

```
include pkg-utils
include pkg-core

build: lint typecheck test
  echo "Building"
```

Tasks from earlier includes take precedence over later ones if there are naming conflicts.

## Persistent tasks

Annotate a task with `@persistent` when it's meant to keep running, like a development server or a watcher:

```
@persistent
dev:
  yarn vite

e2e: dev
  yarn playwright test
```

A persistent task runs in the background, as a single instance shared by the whole project. `yarn tasks run dev` starts it, or attaches to it when it's already running; `yarn tasks` lists the ones that are running, and `yarn tasks stop dev` stops them.

Tasks depending on a persistent task don't wait for it to exit: they start once it has been running for a warm-up period (the `daemonDefaultWarmupPeriod` setting, one second by default). In this example, `yarn tasks run e2e` starts `dev` if it isn't running yet, after the dependencies listed before it and along with its own dependencies. If `dev` is already running, whatever started it, the run uses it as is and doesn't run its dependencies again.

Either way, `dev` isn't tied to the run that needed it: it keeps running once `e2e` completes, fails or is interrupted, until it's stopped with `yarn tasks stop dev`.

Runs that don't go through the background daemon (`--standalone`, the default on CI) can't leave anything behind: their persistent tasks are stopped when the command exits.

This annotation used to be named `@long-lived`. Rather than run the tasks still annotated with the old name as regular tasks, Yarn refuses to run them and tells you to rename the annotation. It refuses to run the tasks with an annotation it doesn't know as well, such as a misspelled `@persistent`.

## Watching tasks

The background daemon comes with two interfaces listing the tasks of the project and streaming the output of their runs as they happen, whatever started them: `yarn tasks run`, the other interface, or the interface itself. Both can run, stop, and restart tasks, and browse their previous runs.

- `yarn daemon` opens the web panel in your browser. It also shows the `README.md` of the project, and the history of the runs.
- `yarn tasks ui` opens the same panel in the terminal. Press `?` in it for the list of keys.

Closing either interface doesn't stop the tasks it started: they keep running in the daemon.

## Cycle detection

Yarn detects circular dependencies and reports an error:

```
# This will fail!
a: b
  echo "A"

b: c
  echo "B"

c: a
  echo "C"
```

Running any of these tasks will result in an error indicating the cycle: `a -> b -> c -> a`.

### Conflicting orders

A sequential list also makes each of its tasks wait for the ones listed before it, so its order mustn't go against the dependencies of these tasks:

```
# This will fail!
a:
  echo "A"

b: a
  echo "B"

build: b a
  echo "Building"
```

Here `build` asks for `b` to complete before `a` starts, whereas `b` needs `a` to complete first. Yarn reports it instead of starting tasks that would wait for each other:

```
Error: Task 'my-app:build' lists 'my-app:b' before 'my-app:a', but 'my-app:b' depends on 'my-app:a'
```

List the tasks in an order their dependencies allow (`build: a b`), or mark them with `&` when the order between them doesn't matter (`build: a& b&`): `b` still waits for `a`, since it depends on it.

The same applies to two lists that are part of the same run and order the same tasks in opposite ways (`x: a b` and `y: b a`).
