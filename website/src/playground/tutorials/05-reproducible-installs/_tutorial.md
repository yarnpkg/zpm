The range `^4.17.21` in [package.json](file:package.json) accepts any lodash release from 4.17.21 up to, but not including, 5.0.0. Newer ones have been published since this project was set up.

## Install the project

And yet installing it will give you 4.17.21, because that's what [yarn.lock](file:yarn.lock) says.

```sh
yarn install
```

## Check what was installed

See for yourself which lodash the project ended up with.

```sh
yarn why lodash
```

That's the whole point of the lockfile: ranges say what a project is *compatible* with, the lockfile says what it was actually *tested* with. An install only ever changes it for the dependencies you ask it to change.

## Install like a CI

On CI, a lockfile that needs changes is a red flag: it means that what's about to be tested isn't what was committed. The `--immutable` flag turns that situation into an error.

Let's trigger it. Add a dependency to [package.json](file:package.json) by hand, without telling Yarn:

```diff json
   "dependencies": {
-    "lodash": "^4.17.21"
+    "lodash": "^4.17.21",
+    "ms": "^2.1.3"
   }
```

<!-- check: ms-added -->

Then install the way a CI would.

```sh fails
yarn install --immutable
```

Yarn refuses to go any further: the lockfile has nothing for `ms`, and it isn't allowed to add it.

## Fix the lockfile

Run a regular install to fix the lockfile — in a real project you would then commit it.

```sh
yarn install
```

> Yarn also stores a checksum for each package in the lockfile, and verifies it whenever the package is downloaded again. A package that changes after you've locked it is reported rather than silently installed.
