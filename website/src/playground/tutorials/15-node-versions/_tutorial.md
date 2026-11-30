None of the tutorials ran any JavaScript so far. On a real machine, the problem with Node.js is rarely that it's missing: it's that it isn't necessarily the release the project was written for. Version managers such as nvm help, as long as everyone remembers to use them.

Yarn's take is that the runtime is part of the project: declared by it, locked, and installed by Yarn like the rest.

Every project in this playground was set up by `yarn init`, as yours would be, and `yarn init` writes a [.node-version](file:.node-version) file next to the manifest. It says which Node.js the project runs on: the latest major release when the project was created, `24` standing for the latest 24.x release. It's the file version managers such as nvm and fnm read too, and Python projects get the same with `.python-version`.

## Start the api

This project has two workspaces, `@acme/api` and `@acme/web`. Each has a `start` script that runs `node index.js`, although neither of them mentions Node.js anywhere. Start the first one.

```sh
yarn workspace @acme/api start
```

> Node.js weighs over a hundred megabytes, and starting it takes about ten seconds in here, because the sandbox emulates the processor it runs on. It's instant on a real machine.

The script found a `node` to run, which Yarn downloaded first: the progress shown before the script's output is Yarn fetching the release locked for the version of `.node-version`. Installs don't download Node.js; the first command that needs it does, so the clones of the project that never run any JavaScript (say, a CI job that only lints) don't pay for it.

## See who depends on it

```sh
yarn why "@yarnpkg/node-*"
```

`@yarnpkg/node` is the name Node.js goes by, and `@yarnpkg/node-linux-arm64-musl` is the build of it for this sandbox; the pattern stands for whichever one that is. Its only dependent is the root workspace: Yarn adds the engine of `.node-version` to the dependencies of the root workspace, and gives every other package of the project their binaries (`node`) without changing their dependencies.

The release is recorded in [yarn.lock](file:yarn.lock), along with the builds of the other systems (Linux, macOS and Windows, on x64 and arm64 processors), so that the lockfile is the same on every machine. Everyone installing the project gets that release, on a laptop as on CI, until someone decides to upgrade it.

## Run the project's Node.js

`yarn node` runs the Node.js of the project, with the arguments it's given. It's already downloaded, so there's nothing to wait for but the emulated processor.

```sh
yarn node --version
```

The release that was locked, no matter which Node.js the machine has, if any.

## Pin another release for one workspace

The engine is a default: a workspace that has to stay on another release declares `@yarnpkg/node` itself, and its scripts use that one. Say the website isn't ready for the latest Node.js yet. Add a development dependency on Node.js 22 to [packages/web/package.json](file:packages/web/package.json):

```diff json
   "scripts": {
     "start": "node index.js"
-  }
+  },
+  "devDependencies": {
+    "@yarnpkg/node": "builtin:^22"
+  }
```

The `builtin:` protocol in front of the range tells Yarn that it isn't a package of the npm registry.

<!-- check: web-node -->

> `yarn workspace @acme/web add --dev @yarnpkg/node@^22` does the same: Yarn knows that `@yarnpkg/node` is a builtin package.

## Start every workspace

Run the `start` script of all the workspaces that have one. Yarn installs first, since a manifest changed, and downloads Node.js 22 when the website's script calls it.

```sh
yarn workspaces foreach --all run start
```

The api runs on the engine of the project, the website on the release it asked for. So do `yarn exec` and the binaries of your dependencies (`yarn tsc`, `yarn eslint`…), from any workspace. No setup step, no version manager, no "which Node.js are you on?": cloning the project and running its scripts is all it takes.

To move to a newer release of the same major later on, run `yarn up -R @yarnpkg/node`, which refreshes the release locked for the range. For another major, change the version in `.node-version` and install. See [Node.js versioning](/concepts/nvm) for more, including Python.
