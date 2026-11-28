In a monorepo, the same development tools come back in every workspace: a test runner, an assertion library, a formatter… Each `package.json` ends up with its own copy of the list, kept in sync by hand, and copied once more whenever a workspace is created.

*Workspace profiles* let you write that list once, in the configuration of the project, and have the workspaces refer to it.

## Look at the starting point

This project has three workspaces. [@acme/api](file:packages/api/package.json) and [@acme/web](file:packages/web/package.json) are tested with `uvu` and `chai`, and both list them in their `devDependencies`. [@acme/cli](file:packages/cli/package.json) is new, and has no tests yet.

Ask Yarn which workspaces depend on `chai`.

```sh
yarn why chai
```

Two workspaces, two declarations to maintain. They don't say the same thing, either: the tests of `web` haven't been ported to Chai 6, so it has to stay on `^5.3.3` for now.

## Define a profile

A *profile* is a named set of development dependencies, declared under `workspaceProfiles` in [.yarnrc.yml](file:.yarnrc.yml). Create one for the two testing tools:

```diff yaml
 # The settings of the project: https://yarnpkg.com/configuration/yarnrc
+
+workspaceProfiles:
+  testing:
+    devDependencies:
+      chai: ^6.2.2
+      uvu: ^0.5.6
```

<!-- check: profile -->

A workspace opts in by naming the profile in the `extends` field of its manifest. In [packages/api/package.json](file:packages/api/package.json), replace the list with that field:

```diff json
 {
   "name": "@acme/api",
   "version": "1.0.0",
-  "devDependencies": {
-    "chai": "^6.2.2",
-    "uvu": "^0.5.6"
-  }
+  "extends": [
+    "testing"
+  ]
 }
```

<!-- check: api-clean -->

<!-- check: api-extends -->

That manifest doesn't name a single package anymore. Run `yarn info` in the workspace to list what it depends on.

```sh
yarn workspace @acme/api info --name-only
```

Both tools are still there. Yarn noticed that the project had changed and installed it again before answering; while doing so, it added the entries of the profile to the `devDependencies` of the workspace, as if they were still written in its `package.json`.

## Keep an exception

`@acme/web` uses the same test runner, but it isn't ready for the Chai 6 of the profile. That's fine: what a workspace declares itself wins over what its profiles say.

In [packages/web/package.json](file:packages/web/package.json), remove `uvu`, keep `chai`, and extend the profile:

```diff json
 {
   "name": "@acme/web",
   "version": "1.0.0",
   "devDependencies": {
-    "chai": "^5.3.3",
-    "uvu": "^0.5.6"
-  }
+    "chai": "^5.3.3"
+  },
+  "extends": [
+    "testing"
+  ]
 }
```

<!-- check: web-clean -->

<!-- check: web-extends -->

Then ask again who depends on `chai`.

```sh
yarn why chai
```

Exactly what the first step printed: `api` gets Chai 6, through the profile this time, and `web` keeps its Chai 5. The exception now stands out in the manifest of `web`, too: the only tool it still declares is the one where it differs from the rest of the project.

## Review the change

Moving dependencies around tends to make for nervous reviews. See what this one amounts to for git.

```sh
git diff --stat
```

The configuration and two manifests — but not `yarn.lock`. Yarn installed the project again each time you changed it, and never found anything to update in the lockfile: the workspaces depend on the very same packages as before, they just don't spell them out anymore. That makes profiles safe to adopt in an existing project, one workspace at a time.

## Set up a new workspace

The profile pays off as soon as a workspace needs the same tools. `@acme/cli` is about to get its first tests: rather than copying lines from a neighbor, extend the profile in [packages/cli/package.json](file:packages/cli/package.json).

```diff json
 {
   "name": "@acme/cli",
-  "version": "1.0.0"
+  "version": "1.0.0",
+  "extends": [
+    "testing"
+  ]
 }
```

<!-- check: cli-extends -->

See who depends on `chai` now.

```sh
yarn why chai
```

`@acme/cli` joined the list, with the same Chai 6 as `@acme/api`. Upgrades work the same way: change a range in [.yarnrc.yml](file:.yarnrc.yml), and every workspace extending the profile follows — except `web`, for as long as it keeps its own entry.

> A typo in `extends` doesn't go unnoticed: Yarn fails with `Workspace profile not found` rather than leaving the workspace without its tools.

## Give a tool to every workspace

Some tools are wanted everywhere — a formatter, for instance. A profile named `default` applies to every workspace of the project, without any `extends`. Add one to [.yarnrc.yml](file:.yarnrc.yml):

```diff yaml
 workspaceProfiles:
   testing:
     devDependencies:
       chai: ^6.2.2
       uvu: ^0.5.6
+  default:
+    devDependencies:
+      prettier: ^3.6.2
```

<!-- check: default-profile -->

Then ask who depends on `prettier`.

```sh
yarn why prettier
```

Four workspaces depend on Prettier: the three packages, and `acme@workspace:.` — the root of the project, which never asked for anything. Not a single `package.json` was edited. The next tutorial relies on that same profile to give Node.js to every workspace.

> Profiles only provide development dependencies: what a package needs at runtime stays in its own manifest. They can also be built out of each other, with an `extends` list of their own. And they aren't *catalogs*, which share the *version* of a dependency that each workspace still declares: a profile shares the dependency itself. See the [profiles documentation](/concepts/profiles).
