The `scripts` field in [package.json](file:package.json) names a project's common commands—build, test, lint—so nobody has to remember the exact flags for each one.

## List the scripts

Running `yarn run` with no arguments lists every available script.

```sh
yarn run
```

## Run a script

Pass a script name to execute it:

```sh
yarn run hello
```

## Pass arguments

As long as the script name doesn't clash with a built-in Yarn command, you can omit `run`. Any trailing arguments are forwarded directly to the script.

```sh
yarn hello and welcome
```

## Build the project

Run the `build` script and watch the file explorer:

```sh
yarn build
```

## Write your own script

The project has a leftover `tmp` folder. Add a `clean` script to [package.json](file:package.json) to remove it:

```diff json
   "scripts": {
     "hello": "…",
-    "build": "…"
+    "build": "…",
+    "clean": "rm -rf tmp"
   }
```

Don't forget the trailing comma after `"build"`.

<!-- check: clean-script -->

Now run it and watch `tmp` disappear:

```sh
yarn clean
```

> These scripts stick to shell commands because starting Node.js is slow inside the browser's emulated CPU (a later tutorial covers Node.js versioning). In a real project, scripts typically invoke dependency binaries like `tsc`, `vitest`, or `eslint`, which Yarn puts on `PATH` automatically.
