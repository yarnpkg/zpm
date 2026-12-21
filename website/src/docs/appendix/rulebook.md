---
category: appendix
slug: appendix/rulebook
title: Rulebook
description: Best practices and recommendations for writing portable packages.
sidebar:
  order: 5
---

Writing portable packages ensures your users get a reliable experience regardless of which package manager they use. This page collects the practices that keep a package working across Yarn, pnpm, and npm, along with the reasoning behind each one.

## Packages should only import what they declare in their dependencies

**Why?** Otherwise your package depends on unpredictable [hoisting](/appendix/lexicon#hoisting), which causes crashes depending on what unrelated packages a consumer happens to install.

Imagine Alice uses Babel. Babel depends on a utility package that depends on an older version of Lodash. Because that utility already depends on Lodash, Babel imports Lodash directly without listing it in its own `package.json`.

![Dependency graph before hoisting](/2020-08-28-23-21-52.png)

With hoisting, Lodash moves to the top level:

![Hoisted tree with Lodash at the top](/2020-08-29-16-38-30.png)

So far, everything appears to work. Now Alice adds another package (say, Gatsby) that depends on Lodash 4:

![Dependency graph with two versions of Lodash](/2020-08-29-16-34-13.png)

Because Babel never declared Lodash, two valid hoisting layouts are possible. In the first, Lodash 1 stays at the top and Gatsby gets its own nested copy of Lodash 4:

![Hoisting layout where Lodash 1 is hoisted](/2020-08-29-16-43-25.png)

In the second—just as valid—Lodash 4 is hoisted to the top instead:

![Hoisting layout where Lodash 4 is hoisted](/2020-08-29-16-46-00.png)

Every declared dependency is still satisfied: Gatsby gets Lodash 4, the utility package gets Lodash 1, and Babel gets the utility package. Yet Babel now resolves Lodash 4 instead of Lodash 1—likely crashing at runtime or silently producing wrong results.

If Babel had declared Lodash 1 as its own dependency, the package manager would have enforced that constraint regardless of hoisting order.

**Solution:** In most cases, add the missing package to [`dependencies`](/configuration/manifest#field-dependencies). A few special cases call for different patterns:

- If your package is a plugin (for example `babel-plugin-transform-commonjs`) and the missing dependency is the host package (`@babel/core`), list it in [`peerDependencies`](/configuration/manifest#field-peerdependencies).

- If your package dynamically loads user-configured plugins (for example `eslint`), you can't list every possible plugin in `peerDependencies`. Use Node.js's [`createRequire`](https://nodejs.org/api/module.html#modulecreaterequirefilename) to resolve plugins relative to the user's project or config file.

- If your package only needs a peer dependency in optional situations controlled by the consumer (for example `mikro-orm` only needing `sqlite3` when configured for SQLite), mark the peer dependency as optional in [`peerDependenciesMeta`](/configuration/manifest#field-peerdependenciesmeta) so package managers don't warn when it's omitted.

- If your package wraps a core tool so consumers don't have to install it themselves (for example a framework bundling a bundler), you have two options:

  - **Preferred:** List the package in *both* `dependencies` and `peerDependencies`. Yarn treats this as a peer dependency with a default: consumers can override the version if they need to, while still getting compatibility warnings if their version doesn't match your range.

  - **Alternative:** Re-export the dependency as part of your public API (for example exposing `my-framework/bundler`). This is less flexible because third-party plugins expecting a standard peer dependency won't know to import from your wrapper path.

## Modules shouldn't hardcode `node_modules` paths

**Why?** Hoisting makes `node_modules` layouts unpredictable, and under install strategies like Plug'n'Play, `node_modules` directories may not exist at all.

**Solution:** Use `require.resolve` (or `import.meta.resolve`) to locate files inside a dependency:

```js
const fs = require(`fs`);
const data = fs.readFileSync(require.resolve(`my-dep/package.json`));
```

If you need to resolve a dependency of one of your dependencies (rare, and generally discouraged), use [`createRequire`](https://nodejs.org/api/module.html#modulecreaterequirefilename):

```js
const {createRequire} = require(`module`);
const firstDepReq = createRequire(require.resolve(`my-dep/package.json`));
const secondDep = firstDepReq(`transitive-dep`);
```

## Scripts shouldn't hardcode `node_modules/.bin`

**Why?** The `.bin` folder is an implementation detail and may not exist depending on the linker.

**Solution:** Inside a [`scripts`](/configuration/manifest#field-scripts) entry, call the binary by name directly—write `jest -w` instead of `node_modules/.bin/jest -w`. If the binary isn't found, verify that the package [declares it as a dependency](#packages-should-only-import-what-they-declare-in-their-dependencies).

If you need to pass Node.js flags when running a binary, prefer setting [`NODE_OPTIONS`](https://nodejs.org/api/cli.html#node_optionsoptions). When you need the binary's path explicitly, use `yarn bin <name>`:

```sh
yarn node --inspect $(yarn bin jest)
```

For inspecting specifically, `yarn run` also accepts `--inspect` directly:

```sh
yarn run --inspect jest
```

## Published packages should avoid hardcoding `npm run` in their scripts

**Why?** Package managers aren't interchangeable. Invoking `npm run` inside a project installed by Yarn or pnpm bypasses the active package manager's environment, Node.js version, and resolution setup (such as Plug'n'Play), often causing failures for consumers.

**Solution:** In lifecycle scripts or other scripts that call another script of the same package, use `$npm_execpath` instead of hardcoding `npm` or `yarn`:

```sh
"$npm_execpath" run <name>
```

`$npm_execpath` resolves to whichever package manager invoked the script. Yarn's shell also provides a `run <name>` builtin, though other package managers don't support it.

## Packages shouldn't write into their own directory outside `postinstall`

**Why?** Packages may live in read-only archives (Plug'n'Play) or hardlinked global stores (`pnpm` linker, `hardlinks-global`), where mutating a package's own files either fails or corrupts every other project on the machine sharing that file.

**Solution:** Write caches or generated files outside the package directory—for example under `node_modules/.cache` or the OS temp directory (as Babel, Webpack, and similar tools do).

If a package genuinely must modify files inside its own directory, set [`preferUnplugged`](/configuration/manifest#field-preferunplugged) to `true` in its `package.json` so Yarn unpacks a project-local copy for it.

## Use `prepack` to build publish artifacts

**Why?** npm accumulated many overlapping publish lifecycle scripts (`prepare`, `prepublish`, `prepublishOnly`, `prepack`, ...), making it easy to pick the wrong one. Yarn intentionally keeps a small, predictable set.

**Solution:** Use `prepack` to generate distribution files before publishing. It runs automatically for `yarn pack`, `yarn npm publish`, and git dependencies (which Yarn packs on fetch), as well as whenever you invoke `yarn prepack` directly. Run tests and linters explicitly in CI before publishing.
