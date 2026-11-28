A dependency has a bug, or does something your project can't live with. The fix is a single line, but no release has it, and maybe none ever will. Forking the package means publishing and maintaining a copy of it, which is a lot of trouble for one line.

Yarn offers something lighter: keep the change as a *patch* in your repository, and let every install apply it.

## Install the project

This project uses `ms`, which turns durations such as `2h` or `1y` into milliseconds. It's set up with the `node_modules` linker, only so that the code of its dependencies can be opened in the editor: patches work the same with Plug'n'Play.

```sh
yarn install
```

Open [node_modules/ms/index.js](file:node_modules/ms/index.js): on line 10, a year is 365.25 days. Let's say this project needs it to be exactly 365.

You could change the line right there, but `node_modules` isn't committed: your colleagues and the CI would keep running the original, and so would you after a fresh install.

## Extract the package

Start by asking Yarn for a copy of the package that's meant to be edited.

```sh
yarn patch ms
```

Yarn extracted `ms` 2.1.3 into a temporary folder and printed its path. On your machine you would now open that folder in your editor, fix the line, then run `yarn patch-commit -s` followed by that path. Yarn compares the folder with the original package, saves the difference as a patch file in `.yarn/patches`, and makes [package.json](file:package.json) refer to it.

> That folder is outside of the project, where the editor of this playground can't go. So this once, the next step has you make by hand the two changes `yarn patch-commit` would have made. They're small, and they show that there's no magic involved.

## Save the fix as a patch

A patch is a diff, like the ones `git diff` prints: the file to change, where (three lines starting at line 8), and the lines to remove and to add. Create `.yarn/patches/ms-npm-2.1.3.patch` with the one for this fix:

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

The two lines without a sign are context: Yarn only applies the patch where it finds them, which is how it makes sure the code is the one the patch was written for.

A patch does nothing until a dependency refers to it. In [package.json](file:package.json), replace the range of `ms` by a reference to the patch:

```diff json
   "dependencies": {
-    "ms": "^2.1.3"
+    "ms": "patch:ms@^2.1.3#~/.yarn/patches/ms-npm-2.1.3.patch"
   }
```

<!-- check: patch-reference -->

That reference has two parts, separated by a `#`: the package to start from, `ms@^2.1.3`, which is the dependency as it was declared until now; and the patch to apply to it, where `~/` stands for the root of the project. Then install.

```sh
yarn install
```

The one package Yarn fetched is the patched `ms`: it took the original from its cache, applied the patch, and installed the result. Line 10 of [node_modules/ms/index.js](file:node_modules/ms/index.js) now says 365.

> `yarn patch-commit` writes the same two things, in a slightly longer form: the name of the patch file ends with a hash, and the `@` and `^` of the reference are encoded as `%40` and `%5E`.

## See what to commit

The fix now belongs to the project rather than to `node_modules`. Ask git what changed.

```sh
git status --short
```

Three things, all of them to commit: the `.yarn` folder, where the only new file is [the patch](file:.yarn/patches/ms-npm-2.1.3.patch); the reference to it in [package.json](file:package.json); and [yarn.lock](file:yarn.lock), which records a checksum of the patch so that Yarn notices when it changes. From then on, every install applies the fix — yours, your colleagues', the CI's — with nothing else to set up.

A few things to know before patching for real:

- A patch is tied to the code it was written for. To upgrade a patched package, change the range inside the reference; if the new version no longer has the lines the patch expects, the install fails rather than silently dropping your fix, and the patch has to be made again.
- To change a patch, `yarn patch --update ms` extracts the package with the current patch already applied.
- When the package is a dependency of a dependency, there's no range of yours to replace: the same `patch:` reference goes in the `resolutions` field instead.

> A patch is one more thing to maintain, so send the fix to the package's maintainers as well when it makes sense. The [patch documentation](/concepts/patches) has more about the workflow, and the [`patchFolder`](/configuration/yarnrc#field-patchfolder) setting changes where the patches are kept.
