---
category: protocols
slug: protocol/file
title: File Protocol
description: How file dependencies work in Yarn.
---

The `file:` protocol fetches a package from a local path. This can be useful for testing packages locally before publishing them to the npm registry, or distributing a particular dependency without relying on the version from the npm registry.

```
yarn add my-pkg@file:./relative/path/to/dependency/folder
```

## Packing

:::caution
Unlike [`git:` dependencies](/protocol/git), the folder pointed to by `file:` doesn't go through `yarn pack` before being imported in the project. Yarn still snapshots the folder into a cache archive and hashes that archive, but package lifecycle scripts and publish-time packing rules aren't applied.
:::

## Folder-based dependencies

When `file:` points to a folder, Yarn copies it into the cache rather than linking to its source files. Under the `node-modules` linker, changes made inside `node_modules` won't affect the original source directory. To refresh the cached snapshot after editing the source folder, run `YARN_UPDATE_FILE_CACHE=1 yarn install`.

## Tarball-based dependencies

When `file:` points to a `.tgz` archive, Yarn lets you import files from inside the archive directly (or unpacks it into `node_modules` under the `node-modules` linker):

```sh
yarn add my-pkg@file:./relative/path/to/package.tgz
```

Local archives don't need to be approved. Archives fetched from an `http:` or `https:` URL are [tarball URL dependencies](/concepts/protocols#tarball-urls), which Yarn only installs from the sources listed in `approvedSources`.
