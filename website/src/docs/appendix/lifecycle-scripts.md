---
category: appendix
slug: appendix/lifecycle-scripts
title: Lifecycle Scripts
description: An overview of Yarn's supported lifecycle scripts.
sidebar:
  order: 4
---

Packages can define scripts in their `package.json` `scripts` field that Yarn runs automatically during specific workflows.

:::note
Yarn intentionally does not support every lifecycle script from npm. Having dozens of overlapping hooks makes it hard to tell which script runs when, and leads to subtle mistakes.

In particular, Yarn does not run arbitrary `pre` and `post` hooks for user-defined scripts (such as `prestart`). Implicit hooks hide execution flow and produce surprises, such as `yarn serve` unexpectedly running `yarn preserve`.
:::

## `prepack` and `postpack`

These scripts run at the start and end of every `yarn pack` call. Use `prepack` to build production files (for example, compiling TypeScript to JavaScript) and `postpack` to clean up any leftover build artifacts.

:::note
Although rarely called directly, `yarn pack` runs whenever Yarn fetches a dependency from a raw source such as a Git repository: Yarn installs the repository and runs `yarn pack` to build the consumable package.
:::

`prepack` also runs during `yarn npm publish`, since publishing packs the workspace before uploading it to the registry. Put any build step needed for both publishing and git dependencies in `prepack`; run tests and validation checks explicitly in CI before publishing.

## `postinstall`

This script runs after a package's dependency tree changes—typically when a dependency is added, removed, or updated, or when the project configuration or Node.js version changes.

For external dependencies, lifecycle scripts are disabled by default for security ([`enableScripts`](/configuration/yarnrc#field-enablescripts) defaults to `false`). Yarn detects `preinstall`, `install`, and `postinstall`, but won't execute them unless `enableScripts` is enabled or the package is explicitly allowed through [`dependenciesMeta[].built`](/configuration/manifest#field-dependenciesmeta). Project trust checks may also block scripts from running.

`postinstall` scripts always run in topological order: your dependencies' `postinstall` scripts complete before yours starts.

For compatibility with npm, `preinstall` and `install` (if present) run right before `postinstall`. Prefer `postinstall` for new packages.

Also for npm compatibility, packages with a `binding.gyp` file at their root and none of these three scripts are built with `node-gyp rebuild`. Packages that ship prebuilt binaries can opt out by setting `"gypfile": false` in `package.json`.

:::caution
Avoid `postinstall` scripts whenever possible: they slow down installs and introduce security risks, and many projects disable them by default. Because build script output is hidden unless `--inline-builds` is passed, don't use `postinstall` to print messages to users.
:::

## Shell

Yarn runs package scripts (lifecycle scripts, but also those of `yarn run` and the commands of `yarn exec`) through a shell of its own rather than through the one of the system, so they behave the same on Linux, macOS, and Windows. It supports the syntax that scripts commonly rely on:

- Command lists (`&&`, `||`, `;`), pipes (`|`, `|&`), subshells (`(...)`), groups (`{ ...; }`), and background jobs (`&`).
- Redirections (`>`, `>>`, `<`, `<<<`, `2>&1`); `/dev/null` works on every platform.
- Variables (`$FOO`, `${FOO:-default}`, `${FOO:=default}`, `${FOO:+alternative}`), assignments (`FOO=bar`, `FOO=bar command`), command substitutions (`$(...)`), and arithmetic expansions (`$((...))`).
- Glob patterns (`*.js`, `src/**/*.ts`, `*.{js,ts}`), which fail the command when they don't match any file.
- The `cd`, `pwd`, `echo`, `exit`, `sleep`, `wait`, `true`, `false`, `:`, and `unset` builtins.

The arguments given to a script (as in `yarn run build --watch`) are available as `$0`, `$1`, ..., `$@`, `$*`, and `$#`. Scripts that don't reference them get them appended to their last command.

Control flow (`if`, `for`, `while`, `case`), functions, and `export` aren't supported, and the shell doesn't provide the usual Unix utilities (`rm`, `cp`, `mkdir`, ...), which Windows lacks: move complex logic to a Node.js script instead.

## Environment variables

When Yarn runs scripts and binaries, it sets the following environment variables:

| Variable                 | Description                                                                                                                                  |
| ------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------- |
| `$INIT_CWD`              | Directory from which the command was invoked. Unlike the script's cwd (which is always the nearest package root), this preserves where you ran Yarn. |
| `$PROJECT_CWD`           | Root directory of the Yarn project.                                                                                                          |
| `$npm_package_name`      | Name of the running package.                                                                                                                 |
| `$npm_package_version`   | Version of the running package.                                                                                                              |
| `$npm_package_json`      | Absolute path to the running package's `package.json`.                                                                                       |
| `$npm_execpath`          | Absolute path to the Yarn binary.                                                                                                            |
| `$npm_config_user_agent` | String identifying the Yarn version currently in use.                                                                                        |
| `$npm_lifecycle_event`   | Name of the script or lifecycle event being run, if applicable.                                                                              |
