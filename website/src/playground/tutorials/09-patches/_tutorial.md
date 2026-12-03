Sometimes a dependency has a bug or quirk your project can't wait on. The fix might be a single line, yet no upstream release includes it—and forking, publishing, and maintaining a separate package is heavy overhead for one line.

Yarn lets you commit a *patch* file inside your repository and applies it automatically on every install.

## Install the project

This project uses `ms`, which converts duration strings like `2h` or `1y` into milliseconds. It uses the `node-modules` linker here only so you can open the installed source file in the editor—patches work identically under Plug'n'Play.

```sh
yarn install
```

Open [node_modules/ms/index.js](file:node_modules/ms/index.js): on line 10, a year is defined as `365.25` days. Suppose your project needs it to be exactly `365`.

Editing `node_modules/ms/index.js` directly wouldn't stick—`node_modules` isn't committed, so teammates, CI, and your next clean install would revert to the original file.

## Extract an editable copy

Ask Yarn to unpack a temporary copy of `ms` for editing:

```sh
yarn patch ms
```

Yarn extracted `ms@2.1.3` to a temporary directory and printed its path. On your own machine, you would open that directory in your editor, edit `index.js`, and run `yarn patch-commit -s <path>`. Yarn would diff your changes against the original package, save a `.patch` file under `.yarn/patches/`, and update [package.json](file:package.json) to reference it.

> That temporary folder lives outside the project directory, where this browser editor can't open it. In the next step, you'll make the same two edits `yarn patch-commit -s` performs so you can see how straightforward the format is.

## Save the fix as a patch

A patch is a unified diff (the same format `git diff` outputs) naming the file, line range, context lines, and changes. Create `.yarn/patches/ms-npm-2.1.3.patch` with:

```diff
+diff --git a/index.js b/index.js
+--- a/index.js
++++ b/index.js
+@@ -8,3 +8,3 @@
+ var d = h * 24;
+ var w = d * 7;
+-var y = d * 365.25;
++var y = d * 365;
```

<!-- check: patch-file -->

The unchanged lines act as context so Yarn only applies the patch when the surrounding code matches what you wrote it against.

A patch file stays inactive until a dependency references it. In [package.json](file:package.json), replace `ms`'s range with a `patch:` reference:

```diff json
   "dependencies": {
-    "ms": "^2.1.3"
+    "ms": "patch:ms@^2.1.3#~/.yarn/patches/ms-npm-2.1.3.patch"
   }
```

<!-- check: patch-reference -->

The `patch:` reference has two parts separated by `#`: the original package descriptor (`ms@^2.1.3`), and the patch path (`~/` refers to the project root). Install to apply it:

```sh
yarn install
```

Yarn took `ms` from its cache, applied your patch, and linked the patched version. Open [node_modules/ms/index.js](file:node_modules/ms/index.js)—line 10 now reads `365`.

> `yarn patch-commit -s` writes the same two things with a content hash appended to the patch filename and URL-encoded `@` / `^` (`%40` / `%5E`) in the reference.

## Check what to commit

The fix now lives in your repository instead of inside `node_modules`. Check git status:

```sh
git status --short
```

Commit all three changes: [the patch file](file:.yarn/patches/ms-npm-2.1.3.patch) under `.yarn/patches/`, the `patch:` reference in [package.json](file:package.json), and [yarn.lock](file:yarn.lock) (which stores the patch's checksum so Yarn detects future edits). Every teammate and CI job now gets the patched package automatically.

A few tips for real projects:

- Upgrading a patched package keeps its `patch:` wrapper; if the upstream lines changed and the patch no longer applies cleanly, `yarn install` fails instead of silently dropping your fix.
- To modify an existing patch, run `yarn patch --update ms` to start from the already-patched source.
- To patch a transitive dependency, put the `patch:` reference in `resolutions` instead of `dependencies`.

> Remember that patches are extra maintenance—send the fix upstream when you can. See [Dependency patches](/concepts/patches) and [`patchFolder`](/configuration/yarnrc#field-patchfolder) for more details.
