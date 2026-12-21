---
category: getting-started
slug: getting-started/usage
title: Usage
description: A short overview of Yarn's most common commands.
---

A quick cheat sheet of the commands you'll reach for most often:

- `yarn init` — initialize a new project (with `package.json`, `.gitignore`, `.node-version`, and a Git repo).
- `yarn` (or `yarn install`) — install dependencies and update `yarn.lock`.
- `yarn add <pkg>` / `yarn remove <pkg>` — add or remove a dependency in the current workspace (pass `-D` for `devDependencies`).
- `yarn up <pkg>` — upgrade a dependency across every workspace and profile that uses it (pass `-R` to refresh transitive ranges in `yarn.lock` without editing manifests).
- `yarn upgrade-interactive` — pick the dependencies to upgrade, and the versions to upgrade them to, from an interactive terminal interface.
- `yarn <script>` — shorthand for `yarn run <script>`, as long as the script name doesn't conflict with a Yarn command.
- `yarn why <pkg>` / `yarn info <pkg>` — inspect why a package is in the dependency tree and what it depends on.
- `yarn dlx <pkg>` — run a package binary in a temporary environment without adding it to your project.
- `yarn npm <subcommand>` — registry-related commands (for example `yarn npm audit`, `yarn npm publish`, `yarn npm login`).
- `yarn tasks run <task>` — run a task from your `taskfile` along with its dependencies.

For every command and flag, see the [CLI reference](/cli/install/), or try them interactively in the [Playground](/playground/).
