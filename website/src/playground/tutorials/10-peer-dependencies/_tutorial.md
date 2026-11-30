Some packages are made to extend another one: a React component library, an ESLint plugin, a Babel preset… They only work if they use the very same copy of their host as your application does — two copies of React in one page don't share their state, and hooks break. So rather than depending on the host, which could get them a copy of their own, they declare it as a *peer dependency*: "I'll use the one my user has".

That makes it your project's job to provide the host, and Yarn's job to tell you when you don't. [package.json](file:package.json) lists two small libraries made for React here, but not React itself.

## Install the project

Install the project and read what Yarn has to say about it.

```sh
yarn install
```

The install went through, with a warning at the end: `my-app` *doesn't provide* `react`, which `use-sync-external-store` *requested*. That library has React as a peer dependency, so Yarn didn't install any React for it: which one to use is the project's call, and the project hasn't made it.

## Ask who wants what

Each warning carries a code, here `peadd4c`, which identifies the requirement it's about. `yarn explain peer-requirements` turns it into the full picture.

```sh
yarn explain peer-requirements peadd4c
```

The tree lists every package asking `my-app` for `react`, along with the versions it accepts: a single one here, which works with React 16.8, 17 or 18. The last line is the verdict: nothing is provided.

## Provide the peer

A missing peer is fixed by adding it to the project, like any other dependency.

```sh
yarn add react
```

The warning changed. React is now *listed by your project*, but `yarn add` picked its latest release, and `use-sync-external-store` only vouches for React 16.8, 17 and 18. The code is still `peadd4c`: same requirement, unmet for another reason.

> An out-of-range peer doesn't always mean that things are broken, only that the authors of the package never claimed it works with that version. It's a good reason to check.

## Settle the mismatch

There are two ways out: provide a React that the library accepts (`yarn add react@^18.0.0` would do), or find a release of the library that accepts ours. The lockfile kept `use-sync-external-store` at 1.2.0, as the tree showed, which is years old. Let's upgrade it.

```sh
yarn up use-sync-external-store
```

No peer dependency section this time: the newer release widened its range, and Yarn has nothing left to report.

## See who shares React

`yarn why` only follows regular dependencies by default. With `--peers`, it also lists the packages that reach `react` through a peer dependency.

```sh
yarn why react --peers
```

Both entries lead to the same `react` package: the project, which depends on it, and `use-sync-external-store`, which borrows the project's. One copy, shared — that's what the peer dependency was for.

The code in brackets identifies an *instance* of the library: a package with peer dependencies may be given different peers in different places of a dependency tree, so Yarn tracks each combination separately, as a [virtual package](/concepts/virtual-packages).

> `yarn info use-sync-external-store --virtuals` shows the same link from the library's side: its instances, and what each of their peers resolved to. An implicit `@types/react` is listed as well, for the sake of TypeScript projects; it's optional, and not provided here.

## Fix a package that forgot

One package is missing from that list: `unstated-next`, the other library of [package.json](file:package.json). Its code imports React as well, but its manifest never mentions it, so Yarn can't tell: it didn't warn about it in the first step, and can't check which version it gets. Under Plug'n'Play, such a package only works as long as the project itself happens to list what it needs, through a compatibility fallback.

No need to wait for its authors to fix it: the `packageExtensions` setting adds the missing declaration on your side. Create [.yarnrc.yml](file:.yarnrc.yml) with:

```diff yaml
+packageExtensions:
+  unstated-next@*:
+    peerDependencies:
+      react: "*"
```

<!-- check: extension -->

Then list all the peer requirements of the project, by leaving the code out. Since the configuration changed, Yarn updates the install before answering.

```sh
yarn explain peer-requirements
```

There's a single requirement, and it's met: `my-app` provides `react` to `unstated-next`, and to the other dependency that asked for it. Both libraries now use the project's copy.

> The key of an extension is a package name followed by the versions it applies to; `@*` means all of them. Installs warn about the extensions that stopped being useful, for instance once the package declares the dependency itself. See the [`packageExtensions`](/configuration/yarnrc#field-packageextensions) setting, and the [peer dependencies](/concepts/peer-dependencies) documentation for more about the topic.
