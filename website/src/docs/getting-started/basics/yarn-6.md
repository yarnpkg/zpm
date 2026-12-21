---
category: getting-started
slug: concepts/yarn-6
title: Yarn 6.x
description: What's new in Yarn 6, the Rust rewrite of Yarn.
sidebar:
  order: 2
---

Yarn 6 is a ground-up rewrite of Yarn in Rust. Moving off JavaScript removes the performance ceiling we hit on very large monorepos—cutting install times and memory usage while keeping the same workflows and compatibility guarantees.

:::note
Yarn 6 is currently in release candidate / preview. Preview builds are already running in production on large monorepos (including at Datadog) with minimal breaking changes.
:::

## Performance

Rewriting the core in Rust makes both cold and warm installs substantially faster—up to 5x faster on warm caches than Yarn 4:

| Project | Cache | Yarn 4.x | Yarn 6.x |
| --- | --- | --- | --- |
| Next.js | Cold | 4.1s | 2.5s |
| Next.js | Warm | 577ms | 184ms |
| Gatsby | Cold | 19.8s | 11.7s |
| Gatsby | Warm | 1.7s | 0.3s |

See live numbers across package managers on the [benchmarks dashboard](/benchmarks/). Beyond faster `yarn install` runs, native startup speed also makes automatic lazy installs practical on every command.

## Lazy installs

Earlier Yarn releases offered two models: run `yarn install` manually after every pull, or commit cached packages with [Zero Installs](/concepts/zero-installs). Zero Installs eliminated forgotten installs, but storing cache archives and large `.pnp.cjs` maps in Git doesn't scale well to multi-thousand-workspace monorepos.

Yarn 6 defaults to a third model: **lazy installs**.

Before running commands that depend on your install (such as `yarn run`, `yarn why`, or `yarn exec`), Yarn checks whether your manifests, lockfile, or configuration changed since the last install. If nothing changed, the check finishes in milliseconds and stays out of your way; if something changed—for instance after a `git pull` or branch switch—Yarn updates the install automatically first. You get branch-switching convenience without bloating your Git history.

## Yarn Switch

With Node.js [phasing out Corepack](https://github.com/nodejs/TSC/pull/1697#issuecomment-2737093616), Yarn 6 ships with its own Rust version manager, [Yarn Switch](/concepts/switch). It reads the `packageManager` field in `package.json`, downloads and caches the exact Yarn binary your project asks for, and forwards commands to it.

## Versioning roadmap

The move from Yarn 4 to Yarn 6 happens in three stages:

1. **Yarn 5.x** is a JavaScript stepping-stone release introducing early deprecations ahead of 6.x.
2. **Yarn 6.x** is the Rust release. Once stable, active feature development moves exclusively here.
3. **Yarn 5.x LTS** receives critical bug fixes for roughly 30 months after 6.x reaches stable.

## Backward compatibility

Yarn 6 runs against the same acceptance test suite as Yarn 4 so existing projects can upgrade with minimal disruption. All three linkers (`pnp`, `pnpm`, `node-modules`), workspaces, JavaScript constraints, and lockfile migration from Yarn 1.x and 4.x are supported. See [Breaking Changes](/getting-started/breaking-changes) for the full list of intentional changes.
