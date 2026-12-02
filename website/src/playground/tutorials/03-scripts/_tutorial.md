The `scripts` field of [package.json](file:package.json) names the commands of a project — build, test, lint — so that nobody has to remember how each one is invoked.

## List the scripts

`yarn run`, without arguments, lists what's available.

```sh
yarn run
```

## Run a script

Pass it a name to run that script.

```sh
yarn run hello
```

## Pass it arguments

As long as the name doesn't clash with one of Yarn's own commands, `run` can be left out. Anything after the name is forwarded to the script.

```sh
yarn hello and welcome
```

## Build the project

Now build the project, and watch the explorer.

```sh
yarn build
```

## Write your own

The project has a `tmp` folder that shouldn't be there. Add a third script to [package.json](file:package.json) to get rid of it:

```diff json
   "scripts": {
     "hello": "…",
-    "build": "…"
+    "build": "…",
+    "clean": "rm -rf tmp"
   }
```

Don't forget the comma after the previous entry!

<!-- check: clean-script -->

Then run it, and watch the folder go.

```sh
yarn clean
```

> These scripts stick to shell commands because Node.js is slow to download and to start in this sandbox, which emulates its processor; a later tutorial is about the Node.js of a project. In a real project they would mostly call tools from your dependencies (`tsc`, `vitest`, `eslint`…), which Yarn makes available to scripts without any setup.
