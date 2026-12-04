---
category: getting-started
slug: getting-started/migrating-from-turbo
title: Migrating from Turbo
description: Translate Turborepo task definitions into Yarn taskfiles, including workspace defaults, dependencies, and local overrides.
---

Yarn's [task runner](/concepts/tasks) can express shared workspace tasks and their execution order in a root `taskfile`. This guide covers migrating those parts of a Turborepo setup. Task artifact caching and other compatibility differences are described below.

## Move shared task definitions into a taskfile

Consider this `turbo.json`:

```json
{
  "tasks": {
    "build": {
      "dependsOn": ["^build"]
    },
    "test": {
      "dependsOn": ["build"]
    }
  }
}
```

Create a `taskfile` next to the root `package.json`:

```text
@defaultTask
build: *:build

@defaultTask
test: build
```

Keep the `build` and `test` scripts in each workspace's `package.json`. The `@defaultTask` annotation supplies the task to every non-root workspace that doesn't define its own task with the same name. When the default has no commands, Yarn runs the workspace's matching package script after its dependencies complete.

The dependency builds matched by `*:build` run concurrently on their own—no `&` suffix is needed. The `&` suffix matters *between* entries in a dependency list: Yarn runs separate entries one after the other unless marked with `&`, whereas Turbo's `dependsOn` array doesn't impose an order between its entries. In both cases, [`taskConcurrency`](/configuration/yarnrc#field-taskconcurrency) caps how many tasks run at the same time.

## Translate task dependencies

| Turbo configuration | Yarn taskfile |
| --- | --- |
| `"dependsOn": ["build"]` | `test: build` |
| `"dependsOn": ["^build"]` | `build: *:build` |
| `"dependsOn": ["lint", "build"]` | `test: lint& build&` |
| `"dependsOn": ["utils#build"]` | `build: utils:build` |

In Yarn, `utils:build` and `*:build` only refer to workspaces declared in the current workspace's `dependencies` or `devDependencies`: `*:build` skips the other workspaces, and `utils:build` is an error if `utils` isn't one of them. Turbo's explicit `package#task` references can point outside those dependency relationships, so check those references during migration.

Yarn uses `*:build` for dependency workspace builds. The `^build` syntax belongs in `turbo.json` and isn't accepted in a taskfile.

## Run a task

To run an application's test task and everything it depends on, select that workspace:

```bash
yarn ./packages/app tasks run test
```

Use `yarn tasks run <name>` when you want task orchestration. `yarn run <name>` executes a matching package script directly, so `yarn run test` won't first build dependencies when the workspace has its own `test` script.

The root `@defaultTask` declarations don't create root tasks. Unlike `turbo run build` from the root, `yarn tasks run build` targets the current workspace. Select several workspaces with the same options as `yarn workspaces foreach`:

```bash
yarn tasks run -A build
```

All the selected tasks run in a single task graph, so shared dependencies only build once. Turbo's filters translate as follows:

| Turbo command | Yarn command |
| --- | --- |
| `turbo run build` | `yarn tasks run -A build` |
| `turbo run build --filter=@scope/*` | `yarn tasks run --from '@scope/*' build` |
| `turbo run build --filter=./packages/*` | `yarn tasks run --from './packages/*' build` |
| `turbo run build --filter=app...` | `yarn tasks run --from app --follow-dependencies build` |
| `turbo run build --filter=...app` | `yarn tasks run --from app --follow-dependents build` |
| `turbo run build --affected` | `yarn tasks run --since --recursive build` |
| `turbo run build --only` | `yarn tasks run --only build` |
| `turbo run build lint` | `yarn tasks run -A build,lint` |
| `turbo run build --concurrency=4` | `taskConcurrency: 4` in `.yarnrc.yml` |
| `turbo run build --continue` | `yarn tasks run -A --continue build` |

`--since` accepts an explicit ref (`--since=origin/main`) and otherwise uses the `changesetBaseRefs` setting. Multi-workspace runs stop at the first failure unless `--continue` is set.

On CI, Yarn runs in standalone mode automatically (without starting a background daemon). To force standalone execution locally as well, pass `--standalone` before the task name:

```bash
yarn ./packages/app tasks run --standalone test
```

## Preserve ordering through workspaces without scripts

An inherited task without a matching package script still waits for its task dependencies. This is similar to Turbo's [transit nodes](https://turborepo.com/docs/core-concepts/package-and-task-graph#transit-nodes).

For example, suppose `app` depends on `bridge`, which depends on `core`. Only `app` and `core` have a `build` script. With the shared `build: *:build` definition above, running the build task in `app` produces this order:

```text
core:build   → runs core's build script
bridge:build → completes without running a command
app:build    → runs app's build script
```

There is no need to add an empty build script to `bridge`. Its inherited task keeps `app` waiting for `core`.

## Override a task in one workspace

A workspace can override a root default by defining the task in its own taskfile:

```text
# packages/app/taskfile
build: *:build
  yarn run build "$@"
  yarn run generate-manifest
```

The local definition replaces the whole default, including dependencies and commands. Repeat the dependency list you want to keep. An empty local definition doesn't fall back to the package script; automatic script lookup only applies to inherited defaults without commands.

For a task that only belongs to the root workspace, use an ordinary, unannotated task there. Choose a separate name if the root taskfile already supplies a default with that name.

## Handle script names containing colons

Yarn reserves colons in task references for `workspace:task`. Task names themselves cannot contain colons. Keep a package script such as `test:ci` and give its task a name such as `test-ci`:

```text
@defaultTask
test-ci: build
  yarn run test:ci "$@"
```

This explicit command runs in every workspace inheriting the default, so each must provide the `test:ci` script. Alternatively, rename the package scripts to `test-ci` and omit the command body to use the automatic script lookup.

## Translate persistent tasks

Turbo's `"persistent": true` translates to the `@persistent` annotation, which marks the tasks that don't exit on their own, like development servers and watchers:

```text
@defaultTask
@persistent
dev:
```

The name is the same, but the semantics differ:

- Turbo starts persistent tasks for the duration of a `turbo run`, and stops them along with it. A `@persistent` task is a single instance shared by the whole project, running in the background daemon: `yarn tasks run dev` starts it, or attaches to it when it's already running, and it keeps running after the command exits or is interrupted, until `yarn tasks stop dev`. Only standalone runs (`--standalone`, the default on CI) stop their persistent tasks when they exit.
- Turbo doesn't let other tasks depend on a persistent task. Yarn does: the tasks depending on a `@persistent` task start once it has been running for a warm-up period (the [`daemonDefaultWarmupPeriod`](/configuration/yarnrc#field-daemondefaultwarmupperiod) setting, one second by default), without waiting for it to exit. The warm-up is a fixed delay, not a readiness check: make sure that what depends on the task can cope with it not being ready yet.
- `@persistent` tasks don't count toward `taskConcurrency`.

See [Persistent tasks](/concepts/tasks#persistent-tasks) for more details.

## Review features beyond task ordering

Yarn's task runner currently has no equivalent for Turbo's task artifact cache, remote cache, or `inputs` / `outputs` hashing. Yarn's package download cache serves a different purpose. Keep Turbo for workflows that require its task caching until you have a replacement for that behavior.

Other Turbo configuration and flags, such as environment filtering and `with`, aren't automatically translated by these examples. Review them separately before removing Turbo.

Update CI and root scripts that invoke `turbo run`, then verify dependency order and generated files with the new commands. Once all required workflows have migrated, remove the unused Turbo configuration and dependency.
