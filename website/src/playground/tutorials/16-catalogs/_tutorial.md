When several workspaces depend on the same package, each declares its own version range—and over time those ranges drift apart. That's already happened here: the two workspaces don't agree on which version of `ms` to use.

## Install the project

Start by installing the project as it is:

```sh
yarn install
```

## Spot the duplicate

Check which workspaces depend on `ms`:

```sh
yarn why ms
```

Two versions of the same small library, one of them years old. Duplicates like this are rarely intentional, and upgrading means hunting down every `package.json` that mentions the package.

## Declare the range once

A *catalog* defines shared dependency ranges once in [.yarnrc.yml](file:.yarnrc.yml) so workspaces can reference them instead of repeating them. This project already has one for `picocolors`: both workspaces declare `"picocolors": "catalog:"` and inherit the range from `.yarnrc.yml`.

Add `ms` to the catalog in [.yarnrc.yml](file:.yarnrc.yml):

```diff yaml
 catalog:
   picocolors: ^1.1.1
+  ms: ^2.1.3
```

<!-- check: catalog-entry -->

## Point the workspaces at the catalog

Replace the explicit `ms` range in [packages/app/package.json](file:packages/app/package.json):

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

Then install again:

```sh
yarn install
```

## Verify the result

Check `ms` in the dependency tree now:

```sh
yarn why ms
```

Only a single version remains. From now on, upgrading `ms` across the entire repository is a one-line change in `.yarnrc.yml` (or `yarn up --catalog ms`).

> A project can also define multiple named catalogs—for example to keep two major versions of a framework around during a migration. See the [catalog protocol](/protocol/catalog).
