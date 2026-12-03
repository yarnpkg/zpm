---
category: appendix
slug: appendix/pnpapi
title: Plug'n'Play API
description: In-depth documentation of the PnP API.
sidebar:
  order: 2
---

## Overview

Every script running within a Plug'n'Play runtime environment has access to a special builtin module (`pnpapi`) that allows you to introspect the dependency tree at runtime.

## Data Structures

### `PackageLocator`

```ts
export type PackageLocator = {
  name: string;
  reference: string;
};
```

A package locator is an object describing one unique instance of a package in the dependency tree. The `name` field is guaranteed to be the name of the package itself, but the `reference` field should be considered an opaque string whose value may be whatever the PnP implementation decides to put there.

Note that one package locator is different from the others: the top-level locator (available through `pnp.topLevel`, cf below) sets _both_ `name` and `reference` to `null`. This special locator will always mirror the top-level package (which is generally the root of the repository, even when working with workspaces).

### `PackageInformation`

```ts
export type PackageInformation = {
  packageLocation: string;
  packageDependencies: Map<string, null | string | [string, string]>;
  packagePeers: Set<string>;
  linkType: "HARD" | "SOFT";
};
```

The package information set describes the location where the package can be found on the disk, and the exact set of dependencies it is allowed to require. The `packageDependencies` values are meant to be interpreted as such:

- If a string, the value is meant to be used as a reference in a locator whose name is the dependency name.

- If a `[string, string]` tuple, the value is meant to be used as a locator whose name is the first element of the tuple and reference is the second one. This typically occurs with package aliases (such as `"foo": "npm:bar@1.2.3"`).

- If `null`, the specified dependency isn't available at all. This typically occurs when a package's peer dependency didn't get provided by its direct parent in the dependency tree.

The `packagePeers` field, if present, indicates which dependencies have an enforced contract on using the exact same instance as the package that depends on them. This field is rarely useful in pure PnP context (because our instantiation guarantees are stricter and more predictable than this), but is required to properly generate a `node_modules` directory from a PnP map.

The `linkType` field is only useful in specific cases - it describes whether the producer of the PnP API was asked to make the package available through a hard linkage (in which case all the `packageLocation` field is reputed being owned by the linker) or a soft linkage (in which case the `packageLocation` field represents a location outside of the sphere of influence of the linker).

## Runtime Constants

### `process.versions.pnp`

When operating under PnP environments, this value will be set to a number indicating the version of the PnP standard in use (which is strictly identical to `require('pnpapi').VERSIONS.std`).

This value is a convenient way to check whether you're operating under a Plug'n'Play environment (where you can `require('pnpapi')`) or not:

```js
if (process.versions.pnp) {
  // do something with the PnP API ...
} else {
  // fallback
}
```

### `require('module')`

The `module` builtin module is extended when operating within the PnP API with one extra function:

```ts
export function findPnpApi(lookupSource: URL | string): PnpApi | null;
```

When called, this function will traverse the filesystem hierarchy starting from the given `lookupSource` in order to locate the closest `.pnp.cjs` file. It'll then load this file, register it inside the PnP loader internal store, and return the resulting API to you.

Note that while you'll be able to resolve the dependencies by using the API returned to you, you'll need to make sure they are properly _loaded_ on behalf of the project too, by using `createRequire`:

```ts
const { createRequire, findPnpApi } = require(`module`);

// We'll be able to inspect the dependencies of the module passed as first argument
const targetModule = process.argv[2];

const targetPnp = findPnpApi(targetModule);
const targetRequire = createRequire(targetModule);

const resolved = targetPnp.resolveRequest(`eslint`, targetModule);
const instance = targetRequire(resolved); // <-- important! don't use `require`!
```

Finally, it can be noted that `findPnpApi` isn't actually needed in most cases and we can do the same with just `createRequire` thanks to its `resolve` function:

```ts
const { createRequire } = require(`module`);

// We'll be able to inspect the dependencies of the module passed as first argument
const targetModule = process.argv[2];

const targetRequire = createRequire(targetModule);

const resolved = targetRequire.resolve(`eslint`);
const instance = targetRequire(resolved); // <-- still important
```

### `require('pnpapi')`

When operating under a Plug'n'Play environment, a new builtin module will appear in your tree and will be made available to all your packages (regardless of whether they define it in their dependencies or not): `pnpapi`. It exposes the constants and functions described in the rest of this document.

Note that we've reserved the `pnpapi` package name on the npm registry, so there's no risk that anyone will be able to snatch the name for nefarious purposes. We might use it later to provide a polyfill for non-PnP environments (so that you'd be able to use the PnP API regardless of whether the project got installed via PnP or not), but as of now it's still an empty package.

Note that the `pnpapi` builtin is _contextual_: while two packages from the same dependency tree are guaranteed to read the same one, two packages from different dependency trees will get different instances - each reflecting the dependency tree they belong to. This distinction doesn't often matter except sometimes for project generators (which typically run within their own dependency tree while also manipulating the project they're generating).

## API Interface

### `VERSIONS`

```ts
export const VERSIONS: { std: number; [key: string]: number };
```

The `VERSIONS` object contains a set of numbers that detail which version of the API is currently exposed. The only version that is guaranteed to be there is `std`, which will refer to the version of this document. Other keys are meant to be used to describe extensions provided by third-party implementors. Versions will only be bumped when the signatures of the public API change.

:::note
The current version is 3. We bump it responsibly and strive to make each version backward-compatible with the previous ones, but as you can probably guess some features are only available with the latest versions.
:::

### `topLevel`

```ts
export const topLevel: { name: null; reference: null };
```

The `topLevel` object is a simple package locator pointing to the top-level package of the dependency tree. Note that even when using workspaces you'll still only have one single top-level for the entire project.

This object is provided for convenience and doesn't necessarily need to be used; you may create your own top-level locator by using your own locator literal with both fields set to `null`.

:::note
These special top-level locators are merely aliases to physical locators, which can be accessed by calling `findPackageLocator`.
:::

### `getLocator(...)`

```ts
export function getLocator(
  name: string,
  referencish: string | [string, string]
): PackageLocator;
```

This function is a small helper that makes it easier to work with "referencish" ranges. As you may have seen in the `PackageInformation` interface, the `packageDependencies` map values may be either a string or a tuple - and the way to compute the resolved locator changes depending on that. To avoid having to manually make an `Array.isArray` check, we provide the `getLocator` function that does it for you.

Just like for `topLevel`, you're under no obligation to actually use it - you're free to roll your own version if for some reason our implementation wasn't what you're looking for.

### `getDependencyTreeRoots(...)`

```ts
export function getDependencyTreeRoots(): PackageLocator[];
```

The `getDependencyTreeRoots` function will return the set of locators that constitute the roots of individual dependency trees. In Yarn, there is exactly one such locator for each workspace in the project.

:::note
This function will always return the physical locators, so it'll never return the special top-level locator described in the `topLevel` section.
:::

### `getAllLocators(...)`

```ts
export function getAllLocators(): PackageLocator[];
```

:::danger
This function is not part of the Plug'n'Play specification and is only available as a Yarn extension. Before calling it, check that the [`VERSIONS`](#field-versions) dictionary contains a valid `getAllLocators` property.
:::

The `getAllLocators` function returns all locators from the dependency tree, in no particular order (although the order is consistent between calls on the same API instance). It is useful when you need to inspect all packages in the tree without walking its edges.

### `getPackageInformation(...)`

```ts
export function getPackageInformation(
  locator: PackageLocator
): PackageInformation;
```

The `getPackageInformation` function returns all the information stored inside the PnP API for a given package.

### `findPackageLocator(...)`

```ts
export function findPackageLocator(location: string): PackageLocator | null;
```

Given a location on disk, `findPackageLocator` returns the package locator for the package that owns that path. For example, passing `/path/to/node_modules/foo/index.js` returns the locator for `foo` at its exact version.

:::note
This function always returns physical locators, never the special top-level locator described in the `topLevel` section. You can use this to obtain the physical locator for the top-level package:
:::

```ts
const virtualLocator = pnpApi.topLevel;
const physicalLocator = pnpApi.findPackageLocator(
  pnpApi.getPackageInformation(virtualLocator).packageLocation
);
```

### `resolveToUnqualified(...)`

```ts
export function resolveToUnqualified(
  request: string,
  issuer: string | null,
  opts?: { considerBuiltins?: boolean }
): string | null;
```

`resolveToUnqualified` is the core function exposed by the PnP API. Given a request (a bare specifier like `lodash`, or a relative/absolute path like `./foo.js`) and the path of the file that issued it, the PnP API returns an unqualified resolution.

For example, the following:

```
lodash/uniq
```

might resolve to:

```
/my/cache/lodash/1.0.0/node_modules/lodash/uniq
```

Notice that the `.js` extension isn't added—see [qualified vs. unqualified resolutions](#qualified-vs-unqualified-resolutions). If you need a path ready to pass to filesystem APIs, use `resolveRequest` instead.

If you only have a directory for `issuer`, append a trailing slash (`/`) so the PnP API treats it as a directory rather than a file.

This function returns `null` if the request is a Node.js builtin module, unless `considerBuiltins` is set to `false`.

### `resolveUnqualified(...)`

```ts
export function resolveUnqualified(
  unqualified: string,
  opts?: { extensions?: string[] }
): string;
```

`resolveUnqualified` is a helper that implements Node.js's file-extension and directory-index resolution (without `node_modules` traversal). It's convenient when integrating PnP from scratch, though unnecessary if your resolver already handles extensions and indexes.

For example, `enhanced-resolve` (used by Webpack) already handles extensions and index files on its own, so Webpack only calls `resolveToUnqualified` and feeds the result into its regular resolver.

For example, the following:

```
/my/cache/lodash/1.0.0/node_modules/lodash/uniq
```

might resolve to:

```
/my/cache/lodash/1.0.0/node_modules/lodash/uniq/index.js
```

### `resolveRequest(...)`

```ts
export function resolveRequest(
  request: string,
  issuer: string | null,
  opts?: { considerBuiltins?: boolean; extensions?: string[] }
): string | null;
```

`resolveRequest` combines `resolveToUnqualified` and `resolveUnqualified` in a single call—equivalent to `resolveUnqualified(resolveToUnqualified(...))`.

Like `resolveUnqualified`, it is optional; if you already have a resolver pipeline, calling `resolveToUnqualified` directly is usually cleaner.

For example, the following:

```
lodash/uniq
```

might resolve to:

```
/my/cache/lodash/1.0.0/node_modules/lodash/uniq/index.js
```

This function returns `null` if the request is a Node.js builtin module, unless `considerBuiltins` is set to `false`.

### `resolveVirtual(...)`

```ts
export function resolveVirtual(path: string): string | null;
```

:::danger
This function is not part of the Plug'n'Play specification and is only available as a Yarn extension. Before calling it, check that the [`VERSIONS`](#field-versions) dictionary contains a valid `resolveVirtual` property.
:::

`resolveVirtual` strips any [virtual component](/appendix/lexicon#virtual-package) from a path and returns the underlying physical path. This is useful for storing portable file locations when you don't need to preserve peer-dependency context (requiring a file via its physical path bypasses its virtual peer dependencies).

## Qualified vs Unqualified Resolutions

The two resolution types serve different needs:

Unqualified resolutions are computed purely from the in-memory PnP map without touching the filesystem, resolving bare specifiers (like `lodash`) and relative paths without probing file extensions or directory indexes. Qualified resolutions go one step further and return a concrete file path ready for filesystem calls.

If you're integrating Plug'n'Play into a bundler or custom resolver, use `resolveToUnqualified`. If you're scripting a one-off lookup and want a path you can read right away, use `resolveRequest`.

## Accessing the files

Paths in `PackageInformation` use native OS separators (POSIX on Linux/macOS, Win32 on Windows), and may point inside zip archives stored in Yarn's cache.

To read files transparently whether or not they live inside a zip archive, use `@yarnpkg/fslib`:

```ts
const { PosixFS, ZipOpenFS } = require(`@yarnpkg/fslib`);
const libzip = require(`@yarnpkg/libzip`).getLibzipSync();

// Transparently open zip archives
const zipOpenFs = new ZipOpenFS({ libzip });

// Convert paths into a POSIX variant for cross-platform compatibility
const crossFs = new PosixFS(zipOpenFs);

console.log(crossFs.readFileSync(`C:\\path\\to\\archive.zip\\package.json`));
```

## Traversing the dependency tree

The following function walks the dependency tree and prints its locators.

:::danger
This example visits **every** edge in the tree, even when a package is reached via multiple paths, so it can be slow on large graphs. Memoize visited nodes in production code.
:::

```ts
const pnp = require(`pnpapi`);
const seen = new Set();

const getKey = (locator) => JSON.stringify(locator);

const isPeerDependency = (pkg, parentPkg, name) =>
  getKey(pkg.packageDependencies.get(name)) ===
  getKey(parentPkg.packageDependencies.get(name));

const traverseDependencyTree = (locator, parentPkg = null) => {
  // Prevent infinite recursion when A depends on B which depends on A
  const key = getKey(locator);
  if (seen.has(key)) return;

  const pkg = pnp.getPackageInformation(locator);
  console.assert(pkg, `The package information should be available`);

  seen.add(key);

  console.group(locator.name);

  for (const [name, referencish] of pkg.packageDependencies) {
    // Unmet peer dependencies
    if (referencish === null) continue;

    // Avoid iterating on peer dependencies - very expensive
    if (parentPkg !== null && isPeerDependency(pkg, parentPkg, name)) continue;

    const childLocator = pnp.getLocator(name, referencish);
    traverseDependencyTree(childLocator, pkg);
  }

  console.groupEnd(locator.name);

  // Important: This `delete` here causes the traversal to go over nodes even
  // if they have already been traversed in another branch. If you don't need
  // that, remove this line for a hefty speed increase.
  seen.delete(key);
};

// Iterate on each workspace
for (const locator of pnp.getDependencyTreeRoots()) {
  traverseDependencyTree(locator);
}
```
