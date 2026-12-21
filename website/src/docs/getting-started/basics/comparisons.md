---
category: getting-started
slug: getting-started/comparisons
title: Comparisons
description: How Yarn compares to npm, pnpm, and Bun.
sidebar:
  hidden: true
---

Package managers optimize for different priorities. Here is a direct look at where Yarn differs from npm, pnpm, and Bun—and where each of those tools has an advantage.

:::note
Package managers evolve quickly. If something here is outdated, please open an issue on [GitHub](https://github.com/yarnpkg/zpm).
:::

## npm

### Where Yarn differs

- **Strict dependency resolution.** npm's hoisted `node_modules` layout lets packages import undeclared transitive dependencies. Yarn's default [Plug'n'Play](/concepts/pnp) linker validates every import against declared dependencies at runtime.
- **Built-in tooling.** Yarn ships with [constraints](/concepts/constraints), [workspace profiles](/concepts/profiles), [catalogs](/protocol/catalog), [dependency patching](/concepts/patches), a [task runner](/concepts/tasks), and [Node.js/Python versioning](/concepts/nvm) via `.node-version` and `.python-version`. With npm, these require separate tools.
- **Per-project version pinning.** [Yarn Switch](/concepts/switch) reads `packageManager` and downloads the exact Yarn version a repo expects, whereas npm is typically tied to whichever Node.js version happens to be installed globally.
- **Install speed.** Plug'n'Play skips writing `node_modules`, and Yarn 6's Rust core speeds up both cold and warm installs. See the [benchmarks dashboard](/benchmarks/).

### Where npm does well

- **Zero setup.** npm ships with Node.js, so every Node.js installation already has it.
- **Universal layout assumptions.** Tools that hardcode npm's `node_modules` layout work without extra configuration.

## pnpm

### Where Yarn differs

- **Loader vs. symlinks.** pnpm builds a symlinked `node_modules` tree backed by a content-addressable store. Yarn's [PnP](/concepts/pnp) skips `node_modules` altogether, which is faster and supports [zero-installs](/concepts/zero-installs).
- **Workspaces and peer dependencies.** Symlinked `node_modules` trees cannot accurately model every graph where workspaces share peer dependencies at different versions ([details here](/appendix/workspaces-and-peer-deps)). PnP resolves these without duplicating workspace files.
- **Built-in workspace tooling.** Both handle workspaces well, and both support catalogs; Yarn also includes [constraints](/concepts/constraints), [workspace profiles](/concepts/profiles), and a `taskfile` [task runner](/concepts/tasks).
- **Runtime versioning in the lockfile.** Yarn locks Node.js and Python builds in `yarn.lock` via `.node-version`, `.python-version`, or `@yarnpkg/node`, downloading them lazily on first use.
- **Three linkers in one tool.** Yarn lets you pick between PnP, a `pnpm`-style symlinked layout, and classic `node_modules` via `nodeLinker`.

### Where pnpm does well

- **Disk efficiency with `node_modules`.** Hard links from a single global store keep disk usage low for projects that need a physical `node_modules` directory.
- **Strictness without a custom loader.** Symlinks catch most ghost dependencies without requiring editor SDKs or Node.js loader hooks.

## Bun

### Where Yarn differs

- **Maturity and Node.js focus.** Yarn has been in production since 2016 and is built specifically around Node.js and the npm/JSR/PyPI ecosystems, validated against a large acceptance suite.
- **Strict dependency boundaries.** Bun installs into a flat `node_modules` layout by default, which does not catch ghost dependencies. Yarn defaults to Plug'n'Play and lets you choose among [three linkers](/concepts/node-linkers).
- **Monorepo workflows.** Yarn includes [constraints](/concepts/constraints), [workspace profiles](/concepts/profiles), [task dependencies](/concepts/tasks), and focused installs.
- **Independent governance.** Yarn is maintained by an independent open-source team rather than tied to a commercial runtime.

### Where Bun does well

- **Raw cold-install speed on `node_modules`.** Bun's installer is very fast when writing `node_modules` trees from scratch.
- **All-in-one runtime.** If you already use Bun as your JavaScript runtime and test runner, using its built-in package manager keeps your toolchain to a single binary.
