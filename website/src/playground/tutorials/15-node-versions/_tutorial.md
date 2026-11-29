None of the tutorials ran any JavaScript so far, and for a good reason: this sandbox doesn't have Node.js. On a real machine the problem is usually the opposite: Node.js is there, but not necessarily the release the project was written for. Version managers such as nvm help, as long as everyone remembers to use them.

Yarn's take is that the runtime is a dependency like any other: declared by the project, locked, and installed along with the rest.

## Start the api

This project has two workspaces, `@acme/api` and `@acme/web`. Each has a `start` script that runs `node index.js`. Try the first one.

```sh fails
yarn workspace @acme/api start
```

No Node.js, no script. The message also gives away the fix: the project has to depend on `@yarnpkg/node`.

## Declare Node.js for every workspace

`@yarnpkg/node` is the name Node.js goes by. The `builtin:` protocol in front of its range tells Yarn that it isn't a package of the npm registry.

Like a compiler or a test runner, it's a development dependency that all workspaces need, at the same version: a job for the `default` workspace profile, which applies to every workspace of the project. Declare it in [.yarnrc.yml](file:.yarnrc.yml):

```diff yaml
 # The settings of this project.
+
+workspaceProfiles:
+  default:
+    devDependencies:
+      "@yarnpkg/node": builtin:^24
```

<!-- check: node-profile -->

Then install. Node.js weighs over a hundred megabytes, so this takes longer than the installs you ran so far.

```sh
yarn install
```

Yarn resolved several packages, and fetched one. What it resolved is `@yarnpkg/node` and the builds of the release it picked, one for each system it runs on: Linux, macOS and Windows, on x64 and arm64 processors. All of them are recorded in [yarn.lock](file:yarn.lock), so that the lockfile is the same on every machine; only the build made for this one was downloaded.

> In a project made of a single package, `yarn add --dev @yarnpkg/node@builtin:^24` does all of this in one command. The dependency is then listed in `package.json`.

## See who depends on it

Neither workspace had its `package.json` changed: [packages/api/package.json](file:packages/api/package.json) still doesn't mention Node.js. Ask Yarn what depends on the build it installed; the pattern stands for whichever one that is.

```sh
yarn why "@yarnpkg/node-*"
```

The build for Linux on arm64, which is what this sandbox runs on, and the three workspaces of the project that depend on it, root included. Each of them does through `builtin:^24`: the range of the profile, as if they had all declared it.

They also share the exact release shown here, the one recorded in the lockfile. Everyone installing the project gets that one, on a laptop as on CI, until someone decides to upgrade it.

## Run the project's Node.js

`yarn node` runs the Node.js of the project, with the arguments it's given.

```sh
yarn node --version
```

The release that was locked, no matter which Node.js the machine has, if any.

## Start every workspace

Scripts get it too, without anything to configure. Run the `start` script of all the workspaces that have one.

> Starting Node.js takes about ten seconds in here, because the sandbox emulates the processor it runs on. It's instant on a real machine.

```sh
yarn workspaces foreach --all run start
```

Both run on the same Node.js, which neither of them asked for. So do `yarn exec` and the binaries of your dependencies (`yarn tsc`, `yarn eslint`…). No setup step, no version manager, no "which Node.js are you on?": cloning the project and running `yarn install` is all it takes.

To move to a newer Node.js 24 later on, run `yarn up -R @yarnpkg/node`, which refreshes the release locked for the range. For another major, change the range in the profile and install.

> A workspace that has to stay on another release can declare its own `@yarnpkg/node` in its `package.json`: what a workspace declares takes precedence over profiles. See [Node.js versioning](/concepts/nvm).
