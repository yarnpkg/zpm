---
category: concepts
slug: concepts/pnp
title: Yarn Plug'n'Play
description: An overview of Yarn Plug'n'Play, a powerful and innovative installation strategy for Node.js.
sidebar:
  order: 5
---

Yarn Plug'n'Play, also known as Yarn PnP, is the default installation strategy in modern releases of Yarn. While it can be swapped out for more traditional strategies such as `node_modules` or pnpm-style symlink-based installs, we recommend it when creating new projects.

## First some context

The only builtin resolution strategy in Node.js at this point in time is the `node_modules` one. When performing a resolution, Node.js will look for the package in the current directory's `node_modules` folder, then in the parent directory's `node_modules` folder, and so on until it reaches the root directory. The first directory it finds that contains the file will be used.

This approach is simple, but comes with some limitations. For one, a naive package layout where each package simply contains its own dependencies would lead to a massive `node_modules` footprint, and would often [break path length limits](https://github.com/npm/npm/issues/3697).

The main optimization is called hoisting. A hoisted `node_modules` tree doesn't just contain its own dependencies—it also contains the dependencies of its dependencies, and so on. This trick removes a lot of package duplication, but can't fully solve the problem: multiple versions of the same package can't coexist in the same directory, so package managers have to duplicate them based on heuristics.

Another major issue is that hoisting allows each package to import not only its own dependencies, but also any other package that happens to have been hoisted into its `node_modules` directory. This issue, where a package accidentally imports a dependency that isn't listed in its `package.json`, is often referred to as "ghost dependencies".

Ghost dependencies lead to unexpected behaviors and bugs, as adding or removing even a single unrelated package can change the hoisting heuristics and reorganize the `node_modules` layout.

To address these issues, other package managers such as pnpm came up with improvements. Using symlinks, they avoid many ghost dependencies by creating separate `node_modules` branches for each package.

While a significant improvement over naive `node_modules`, this strategy still involves heavy filesystem operations to generate symlinks and hard links, and cannot represent all [dependency trees](/appendix/workspaces-and-peer-deps).

## How does Plug'n'Play work?

Yarn Plug'n'Play works by creating a [Node.js loader](https://nodejs.org/api/module.html#customization-hooks) instead of a `node_modules` folder. This loader contains a map of all packages and their dependencies, along with their locations on disk, resolving imports at runtime without walking the filesystem.

Because the map contains the whole dependency tree, Yarn can verify that each package only accesses dependencies declared in its `package.json`. That prevents ghost dependencies and keeps resolution predictable.

## Ecosystem compatibility

While the loader integrates directly with standard Node.js resolution APIs such as [`require.resolve`](https://nodejs.org/api/modules.html#requireresolverequest-options), [`createRequire`](https://nodejs.org/api/module.html#modulecreaterequirefilename), and [`import.meta.resolve`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Operators/import.meta/resolve), there are no `node_modules` folders. Third-party tools that assume `node_modules` exists can run into two kinds of issues:

- Packages that scan `node_modules` directories (for example, to auto-discover plugins by prefix). Most of these tools also let you pass plugins explicitly.

- Tools that implement their own module resolver instead of calling Node.js's APIs—common in bundlers and linters that need extra fields like `browser` or `types`.

For that second group, we worked with tooling authors to add native Yarn Plug'n'Play support, backed by the [Plug'n'Play specification](/appendix/pnp-spec) and the [`pnp-rs` crate](https://github.com/yarnpkg/pnp-rs) for non-Node.js environments.

Today, Yarn Plug'n'Play is supported natively by Vite, Webpack, esbuild, Rspack, ESLint, and many more.

## Frequently asked questions

### How can I fix dependencies?

Unlike the `node-modules` and `pnpm` linkers, accessing a ghost dependency under Plug'n'Play throws an error explaining which package is missing from which manifest.

The easiest way to fix a third-party package that omitted a dependency is [`packageExtensions`](/configuration/yarnrc#field-packageextensions). For example, if you see `@babel/core tried to access @babel/types, but it isn't declared in its dependencies`, add this to `.yarnrc.yml`:

```yaml
packageExtensions:
  "@babel/core@*":
    dependencies:
      "@babel/types": "*"
```

:::note
Sometimes it makes more sense to extend `peerDependencies` rather than `dependencies`, depending on whether the package expects to share the host's copy.
:::

:::tip
Yarn automatically applies a curated list of [known ghost dependency fixes](https://github.com/yarnpkg/berry/blob/master/packages/yarnpkg-extensions/sources/index.ts) shared between Yarn and pnpm so you don't have to maintain common `packageExtensions` yourself.
:::
