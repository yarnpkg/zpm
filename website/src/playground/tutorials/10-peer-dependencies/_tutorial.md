Some libraries extend a host package—a React component library, an ESLint plugin, a Babel preset. They only work if they share the exact same copy of the host as your application: two copies of React in one app don't share state, and hooks break. Instead of listing the host in `dependencies` (which could install a separate copy), they list it in `peerDependencies`: *"use whichever copy my consumer provides."*

That makes it your project's job to install the host, and Yarn's job to warn you when it's missing or incompatible. Here, [package.json](file:package.json) depends on two small React helpers without listing `react` itself.

## Install the project

Run `yarn install` and read the warning at the end:

```sh
yarn install
```

The install succeeded, with a warning: `my-app` *doesn't provide* `react`, which `use-sync-external-store` *requested*. Because `react` is a peer dependency, Yarn won't install it behind your back—your project has to choose which version to provide.

## Inspect the peer requirement

Each peer warning includes a short code—here `peadd4c`—identifying the requirement. Pass it to `yarn explain peer-requirements` for the full breakdown:

```sh
yarn explain peer-requirements peadd4c
```

The output lists every package asking `my-app` for `react` and the ranges they accept: here, a single library expecting React 16.8, 17, or 18—and nothing is currently provided.

## Provide React

Fix a missing peer dependency by adding it to your project like any regular dependency:

```sh
yarn add react
```

The warning changed: `react` is now listed by your project, but `yarn add` installed the latest major release, whereas `use-sync-external-store@1.2.0` only declares compatibility up to React 18. Notice the requirement code is still `peadd4c`—the same requirement, now unmet due to a version mismatch.

> An out-of-range peer warning doesn't always mean code is broken; it means the library's maintainers haven't declared support for that version yet—a prompt to check.

## Resolve the version mismatch

You have two options: install an older React (`yarn add react@^18.0.0`), or upgrade the library to a release that supports your React version. The lockfile pinned `use-sync-external-store` at `1.2.0`, which is years old. Upgrade it:

```sh
yarn up use-sync-external-store
```

The peer warning disappears: the newer release widened its `peerDependencies` range to support current React.

## Verify both packages share React

By default, `yarn why` only follows regular `dependencies`. Add `--peers` to include peer edges as well:

```sh
yarn why react --peers
```

Both entries point to the exact same `react` package: your project depends on it directly, and `use-sync-external-store` borrows your copy.

The bracketed hash identifies a specific *instance* of the library. Because a package with peer dependencies might receive different peers in different parts of a monorepo, Yarn tracks each unique combination as a [virtual package](/concepts/virtual-packages).

> `yarn info use-sync-external-store --virtuals` shows the same relationship from the library's side, including an implicit optional `@types/react` peer that Yarn adds for TypeScript projects.

## Fix a package that forgot to declare its peer

One library is conspicuously missing from that list: `unstated-next`, the other dependency in [package.json](file:package.json). It imports React too, yet never listed `react` in its `peerDependencies`. Yarn couldn't warn about it or validate its React version, and under Plug'n'Play it only works via a top-level compatibility fallback.

You don't have to wait for an upstream fix: [`packageExtensions`](/configuration/yarnrc#field-packageextensions) lets you declare the missing peer on your side. Create `.yarnrc.yml` with:

```diff yaml
+packageExtensions:
+  unstated-next@*:
+    peerDependencies:
+      react: "*"
```

<!-- check: extension -->

Now list every peer requirement in the project by omitting the code (Yarn automatically refreshes the install because `.yarnrc.yml` changed):

```sh
yarn explain peer-requirements
```

There is one requirement, and it's satisfied: `my-app` provides `react` to both `unstated-next` and `use-sync-external-store`.

> Each extension key matches a package name and range (`@*` applies to all versions). Yarn warns if an extension becomes redundant after an upstream release adds the missing declaration. See [`packageExtensions`](/configuration/yarnrc#field-packageextensions) and [Peer dependencies](/concepts/peer-dependencies) for more.
