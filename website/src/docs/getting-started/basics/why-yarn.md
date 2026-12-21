---
category: getting-started
slug: welcome
title: Why Yarn?
description: What makes Yarn different, and why it might be the right package manager for your project.
sidebar:
  order: 1
---

Yarn is an open-source package manager for JavaScript and TypeScript projects. Written in Rust as of Yarn 6, it focuses on strict dependency resolution, fast installs, and built-in monorepo tooling so you don't have to wire half a dozen separate tools together.

## Strict dependency resolution

A flat `node_modules` tree lets any package import dependencies it never listed in `package.json`. These *ghost dependencies* work by accident until an unrelated package upgrade shifts the hoisting layout and breaks your build.

Yarn's default install strategy, [Plug'n'Play](/concepts/pnp), replaces `node_modules` with a Node.js loader generated straight from your lockfile. Every import is checked against declared dependencies at runtime, and PnP works natively with Vite, Webpack, esbuild, Rspack, ESLint, and TypeScript (via [Editor SDKs](/getting-started/editor-sdks)).

## Fast installs

Because Plug'n'Play resolves packages straight from a shared content-addressable cache instead of copying thousands of files into `node_modules`, installs finish in seconds even on large monorepos. With Yarn 6's lazy installs, Yarn also checks automatically whether your manifests or lockfile changed before running scripts, so switching branches no longer leaves you with stale dependencies.

If you want clones to work with no install step at all, [zero-installs](/concepts/zero-installs) lets you commit the local cache and PnP map into Git.

We run comparative benchmarks continuously on every commit and publish them on the [benchmarks dashboard](/benchmarks/).

## Built-in monorepo tooling

Several features that normally require separate tools ship directly inside Yarn:

- [**Workspaces**](/concepts/workspaces) are built into the core model—every project is a workspace, with `workspace:` references, shared version [catalogs](/protocol/catalog), and focused installs (`yarn workspaces focus`).
- [**Constraints**](/concepts/constraints) let you validate and auto-fix dependency versions and `package.json` fields across every workspace using JavaScript or TypeScript rules.
- [**Task dependencies**](/concepts/tasks) provide a `taskfile` runner with sequential and parallel execution, cross-workspace dependency graphs, persistent background tasks, and a terminal/web UI.
- [**Dependency patching**](/concepts/patches) lets you patch a bug in a third-party package and commit the diff to your repo without forking it.
- [**Node.js and Python versioning**](/concepts/nvm) read `.node-version` and `.python-version` (or explicit `@yarnpkg/node` dependencies), lock the exact runtime in `yarn.lock`, and download it lazily on first use.
- [**Workspace profiles**](/concepts/profiles) let you declare shared dev dependencies once in `.yarnrc.yml` and apply them across workspaces.

## Choose your linker

Not every codebase can switch to Plug'n'Play right away. Yarn supports [three linkers](/concepts/node-linkers), all first-class:

- **PnP** (default): fastest installs, strict dependency boundaries, and optional zero-installs.
- **pnpm mode**: a symlinked virtual store backed by hard links to the global store—a practical middle ground between strictness and compatibility.
- **node-modules mode**: a standard `node_modules` directory when a tool requires one.

You can start on `node-modules` and switch linkers later with a single line in `.yarnrc.yml`.

## Independent and open-source

Yarn is maintained by an independent open-source team rather than a venture-backed company, and its roadmap is driven by users and contributors.

## Comparing package managers

For a side-by-side look at how Yarn differs from npm, pnpm, and Bun, see [Comparisons](/getting-started/comparisons).
