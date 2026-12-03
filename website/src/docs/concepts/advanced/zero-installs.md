---
category: concepts
slug: concepts/zero-installs
title: Zero Installs
description: A way to make a project install-free.
sidebar:
  order: 11
---

Working on a high-velocity project comes with its own set of challenges. One of those is the constant need to reinstall dependencies whenever you change branches. Yarn came up with an opt-in pattern addressing this problem, which we call Zero Installs.

:::caution
Zero-Installs come with their drawbacks which are documented below. Modern versions of Yarn implement by default an alternate approach called Lazy Installs that we believe scale better on very large projects. Nonetheless Zero Installs can be a useful option for smaller internal projects.
:::

## How does it work?

The idea of Zero Installs is extremely simple: what if all install artifacts were checked-in to version control? This way, when you clone a repository, you already have all the necessary files to run the project without needing to install anything. Changing branches would also be seamless, as your VCS will automatically update the install artifacts as it performs a checkout.

While simple in appearance, I'm sure you'll quickly raise questions about its feasibility: checking in all install artifacts in a typical Node.js project means checking-in your `node_modules` directory. This can be a significant overhead, especially for large projects with many dependencies. This issue is exacerbated by the way `node_modules` hoisting works, which can lead to files being arbitrarily moved around as you add & remove dependencies, creating massive diffs in your PRs.

That's true, and that's why we don't recommend checking-in your `node_modules` directory. That's where [Yarn Plug'n'Play](/concepts/pnp) comes to the rescue! Under this mode, Yarn doesn't generate a `node_modules` directory. Instead, a single file is generated called the `.pnp.cjs` file (plus another called `.pnp.loader.mjs` for ESM support).

These files are [Node.js loaders](https://nodejs.org/api/module.html#customization-hooks) that contain a mapping of all dependencies to their locations on disk, letting Node.js resolve imports without a `node_modules` directory. Their output is deterministic, so they can be committed cleanly to version control.

Those loaders are one half of Zero Installs; the other is the package cache. By default, `.pnp.cjs` references packages in your machine's global cache, which won't exist on someone else's machine. Setting [`enableGlobalCache`](/configuration/yarnrc#field-enableglobalcache) to `false` moves the cache inside the repository, under `.yarn/cache`, storing each package as a single zip archive.

The loaders are only worth committing along with that cache, so `yarn init` ignores `.pnp.*` by default. Remove `.pnp.*` from `.gitignore` when opting into Zero Installs.

That solves the problems with checking in `node_modules`:

- The Plug'n'Play dependency map is completely flat, so adding or removing one package never churns unrelated files.
- Zip archives can be stored uncompressed (`compressionLevel: 0`), letting Git compute deltas across versions.
- Each third-party package is a single file, keeping Git status and diffs small.

## Limitations

In large, high-velocity monorepos (thousands of workspaces, 30+ `yarn.lock` updates per day), Zero Installs runs into real scaling costs—which is why Yarn 6 defaults to Lazy Installs instead:

- Older Yarn updates occasionally changed archive bytes and forced large cache diffs. Modern releases control the byte representation much more strictly to avoid unnecessary churn.
- Storing archives uncompressed shrinks Git repository size dramatically because Git can delta-compress them: an [uncompressed repo](https://github.com/yarnpkg/example-repo-zip0) weighs [1.25 GiB](https://api.github.com/repos/yarnpkg/example-repo-zip0), compared to [2.1 GiB](https://api.github.com/repos/yarnpkg/example-repo-zipn) for the [identical compressed repo](https://github.com/yarnpkg/example-repo-zipn).
- At very large scale, the biggest contributor to Git repo growth is actually `.pnp.cjs` itself—a 25 MiB file updated dozens of times a day doesn't delta-compress well in Git.
- Once repository history bloats, fixing it later requires rewriting Git history.
