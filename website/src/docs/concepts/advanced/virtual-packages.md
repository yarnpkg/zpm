---
category: concepts
slug: concepts/virtual-packages
title: Virtual packages
description: An explanation of virtual packages, why they are necessary, and how to keep them in check.
sidebar:
  order: 7
---

:::caution
What follows is an advanced topic that isn't strictly necessary to understand how peer dependencies work. It however provides a deeper understanding of how Yarn manages the dependency graph.
:::

## Prior context

First, let's clarify a point of detail about how Yarn works. Before peer dependencies are processed, Yarn generates a graph in which each node represents a package, and each dependency represents an edge. Both as an optimization and to make the lockfile more readable, Yarn ensures that identical dependencies always point to the same node in the graph. So if you have a package listing a dependency `"foo": "^1.0.0"` and another package with the *exact* same dependency, Yarn will ensure that both `foo` dependencies will point to the same node (same version).

It works perfectly for regular dependencies, but peer dependencies shatter that model. The problem we face is that a single package (let's say `my-react-component`) listing a peer dependency (on `react`) is no longer unique. Depending on which package is its ancestor (let's say either `web`, which provides `react@19`, or `mobile`, which provides `react@18`), `my-react-component` may end up connected to different versions of `react`. We can't just connect `web` and `mobile` to the same `react` node, because we'd have no way to decide whether `my-react-component` should be connected to `react@19` or `react@18`.

## Virtual packages

To solve this problem Yarn introduces the concept of *virtual packages*, which are unique copies of the `my-react-component` node created by the graph resolver for each time `my-react-component` was found while traversing the dependency graph. Each copy will have access to a different set of peer dependencies.

Taking the example above:

- The `web` node will be connected to `my-react-component#1`, itself connected to `react@19`
- The `mobile` node will be connected to `my-react-component#2`, itself connected to `react@18`

Those virtual packages have different representations on disk depending on your [linker](/concepts/node-linkers):

- The node-modules and pnpm linkers will duplicate those packages on disk.

- The Yarn Plug'n'Play linker keeps those packages virtual: each gets a unique virtual path (for example `/my/project/.yarn/__virtual__/...`) that resolves back to the same archive on disk before Node.js performs actual syscalls. This works like symlinks without using real symlinks, avoiding Node.js collapsing paths via `realpath` during `import` calls.

:::note
You may wonder why Yarn needs this complexity when npm and pnpm don't: they only partially support peer dependencies!

Because they rely on the filesystem tree, both `node-modules` and `pnpm` linkers cannot enforce the peer dependency contract across workspaces. See [Workspaces & peer deps](/appendix/workspaces-and-peer-deps) for an example.
:::

## Package duplication

Creating a virtual package for each unique peer dependency set guarantees every package receives the exact peers its ancestor provides—but it also means you should keep an eye on the peer versions your project supplies. Providing different peer versions in different parts of the tree creates multiple virtual instances of the same package, which can hurt runtime performance, break `instanceof` checks, or split shared state such as React contexts.

Dependency cycles are another edge case: Yarn deduplicates virtual packages that end up with identical peer dependency sets, but packages that depend on each other in a cycle cannot always be merged.
