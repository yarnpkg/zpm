Earlier tutorials ran shell commands rather than your own JavaScript code. On a real machine, the problem with Node.js is rarely that it's missing—it's that it isn't the version the project expects. Version managers like nvm help, as long as everyone remembers to switch.

Yarn treats the runtime as part of the project instead: declared in the repository, locked in `yarn.lock`, and installed automatically.

Every project in this playground was initialized by `yarn init`, which creates a [.node-version](file:.node-version) file next to `package.json`. It records the latest major release of Node.js when the project was created (for example, `24` means the latest 24.x release). Version managers like nvm and fnm read this same file, and Python projects work the same way with `.python-version`.

## Start the api

This project has two workspaces, `@acme/api` and `@acme/web`. Each has a `start` script running `node index.js`, even though neither manifest mentions Node.js. Start `@acme/api`:

```sh
yarn workspace @acme/api start
```

> Node.js weighs over 100 MB, and starting it takes roughly ten seconds here because the sandbox emulates its CPU. On a real machine it starts instantly.

The script found `node` and ran—after Yarn downloaded it on demand. The progress bar before the script's output is Yarn fetching the Node.js release locked for `.node-version`. Regular installs don't download Node.js; the first command that actually calls `node` does, so CI jobs or contributors who never run JavaScript don't pay for the download.

## Inspect the locked runtime

Check how Node.js appears in the dependency graph:

```sh
yarn why "@yarnpkg/node-*"
```

Node.js is tracked as `@yarnpkg/node`, with platform-specific builds such as `@yarnpkg/node-linux-arm64-musl` for this sandbox. Its only dependent is the root workspace: Yarn attaches the engine from `.node-version` to the root workspace and exposes its `node` binary on `PATH` for every package in the project without adding edges to their dependency trees.

The resolved release is stored in [yarn.lock](file:yarn.lock) alongside builds for every supported platform (Linux, macOS, and Windows on x64 and arm64), keeping the lockfile identical across machines. Everyone installing the project gets that exact release, locally and on CI, until someone upgrades it.

## Run the project's Node.js directly

`yarn node` runs the project's locked Node.js binary directly. Since it's already downloaded, there's nothing left to fetch:

```sh
yarn node --version
```

You get the exact release from `yarn.lock`, regardless of whatever Node.js version is (or isn't) installed globally.

## Pin another release for one workspace

`.node-version` sets the default for the whole repository. If one workspace needs a different version—say `@acme/web` isn't ready for the latest major yet—declare `@yarnpkg/node` in [packages/web/package.json](file:packages/web/package.json):

```diff json
   "scripts": {
     "start": "node index.js"
-  }
+  },
+  "devDependencies": {
+    "@yarnpkg/node": "builtin:^22"
+  }
```

The `builtin:` protocol tells Yarn this is a built-in runtime package rather than an npm registry package.

<!-- check: web-node -->

> Running `yarn workspace @acme/web add --dev @yarnpkg/node@^22` writes the same entry—Yarn recognizes `@yarnpkg/node` as a built-in package automatically.

## Start every workspace

Run `start` across every workspace that defines it. Yarn notices the manifest change, updates the install (downloading Node.js 22 for `@acme/web`), and runs both scripts:

```sh
yarn workspaces foreach --all run start
```

`@acme/api` runs on the project's `.node-version` engine while `@acme/web` runs on Node.js 22. The same applies to `yarn exec` and dependency binaries (`yarn tsc`, `yarn eslint`, ...) from any workspace.

To pick up newer patches within the same major release later, run `yarn up -R @yarnpkg/node`. To move to a new major release, update `.node-version` and run `yarn install`. See [Node.js versioning](/concepts/nvm) for more, including Python support.
