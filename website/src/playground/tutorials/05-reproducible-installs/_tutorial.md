The range `^4.17.21` in [package.json](file:package.json) allows any `lodash` release from `4.17.21` up to (but not including) `5.0.0`. Newer releases have been published since this project was created.

## Install the project

Running `yarn install` still gives you `4.17.21`, because that's what [yarn.lock](file:yarn.lock) pins:

```sh
yarn install
```

## Check what was installed

Verify which version of `lodash` the project resolved to:

```sh
yarn why lodash
```

That's the purpose of a lockfile: `package.json` declares what ranges your project is *compatible* with, while `yarn.lock` records the exact versions it was *tested* with. Regular installs never bump a locked package unless you ask them to.

## Install like CI

On CI, a lockfile that needs edits is a red flag—it means the code being tested doesn't match what was committed. Passing `--immutable` turns any lockfile change into an error (and Yarn enables this automatically on CI environments).

Let's trigger it. Add `ms` to [package.json](file:package.json) by hand without updating the lockfile:

```diff json
   "dependencies": {
-    "lodash": "^4.17.21"
+    "lodash": "^4.17.21",
+    "ms": "^2.1.3"
   }
```

<!-- check: ms-added -->

Now run an immutable install:

```sh fails
yarn install --immutable
```

Yarn stops immediately: `yarn.lock` has no entry for `ms`, and `--immutable` forbids updating it.

## Update the lockfile

Run a regular install to update `yarn.lock` (in a real repository you would then commit both files together):

```sh
yarn install
```

> Yarn also stores a checksum for each package in `yarn.lock` and verifies it whenever the archive is downloaded again. If a published package's contents ever change after you lock it, Yarn flags the mismatch instead of installing it silently.
