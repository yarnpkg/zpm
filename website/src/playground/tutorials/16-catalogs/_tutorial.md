When several workspaces depend on the same package, each of them declares its own range — and over time, they drift apart. That's what happened here: the two workspaces of this project don't agree on which `ms` to use.

## Install the project

Start by installing the project as it is.

```sh
yarn install
```

## Look for duplicates

Ask Yarn what depends on `ms`.

```sh
yarn why ms
```

Two copies of the same library, one of them years old. It's rarely intended, and upgrading means remembering every place that needs to be changed.

## Declare the version once

A *catalog* is a list of ranges kept in [.yarnrc.yml](file:.yarnrc.yml), which workspaces refer to rather than repeating them. This project already has one for `picocolors`: both workspaces declare it as `catalog:`, and the range comes from the configuration.

Let's do the same for `ms`. Add it to the catalog in [.yarnrc.yml](file:.yarnrc.yml):

```diff yaml
 catalog:
   picocolors: ^1.1.1
+  ms: ^2.1.3
```

<!-- check: catalog-entry -->

## Use it in the workspaces

Each workspace still has its own range of `ms`. Replace it in [packages/app/package.json](file:packages/app/package.json):

```diff json
   "dependencies": {
-    "ms": "^2.1.3",
+    "ms": "catalog:",
     "picocolors": "catalog:"
   }
```

<!-- check: app-catalog -->

And in [packages/utils/package.json](file:packages/utils/package.json):

```diff json
   "dependencies": {
-    "ms": "2.0.0",
+    "ms": "catalog:",
     "picocolors": "catalog:"
   }
```

<!-- check: utils-catalog -->

Then install again.

```sh
yarn install
```

## Check the result

See what depends on `ms` now.

```sh
yarn why ms
```

A single version is left. From now on, upgrading `ms` for the whole project is a one-line change.

> A project can have several named catalogs, for instance to keep two major versions of a framework around during a migration. See the [catalog protocol](/protocol/catalog).
