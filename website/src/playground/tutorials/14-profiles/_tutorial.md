In a monorepo, the same dev tools appear in almost every workspace—test runners, assertion libraries, formatters. Copying them into every `package.json` means keeping dozens of files in sync by hand and duplicating the list again for every new workspace.

*Workspace profiles* let you declare those shared dev-dependency sets once in `.yarnrc.yml` and apply them to workspaces by name.

## Inspect the starting point

This repository has three workspaces. [@acme/api](file:packages/api/package.json) and [@acme/web](file:packages/web/package.json) both list `uvu` and `chai` in their `devDependencies`, while [@acme/cli](file:packages/cli/package.json) is new and has no test tools yet.

Check which workspaces depend on `chai`:

```sh
yarn why chai
```

Two workspaces, two separate declarations—and they've already drifted: `@acme/web`'s tests haven't been updated for Chai 6 yet, so it has to stay on `^5.3.3` for now.

## Define a profile

Declare a named set of dev dependencies under `workspaceProfiles` in [.yarnrc.yml](file:.yarnrc.yml):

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

Workspaces opt into a profile through their `extends` field. Replace `devDependencies` in [packages/api/package.json](file:packages/api/package.json) with `extends`:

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

That manifest no longer lists a single dependency directly. Run `yarn info` inside `@acme/api` to see what it still has:

```sh
yarn workspace @acme/api info --name-only
```

Both `chai` and `uvu` are still there. Yarn saw the config and manifest changed, refreshed the install before answering, and merged the `testing` profile into `@acme/api`'s `devDependencies`.

## Keep a per-workspace override

`@acme/web` uses `uvu` too, but still needs Chai 5. Anything a workspace declares in its own `devDependencies` overrides its profiles.

In [packages/web/package.json](file:packages/web/package.json), drop `uvu`, keep `chai`, and extend `testing`:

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

Check `chai` again:

```sh
yarn why chai
```

The resolved tree matches Step 1: `@acme/api` gets Chai 6 from the profile, and `@acme/web` keeps Chai 5. Better yet, the override now stands out clearly in `@acme/web`'s manifest as the single intentional exception.

## Review what changed

Check git to see how small the diff is:

```sh
git diff --stat
```

Only `.yarnrc.yml`, the two manifests, and `yarn.lock` (where Yarn records the `workspaceProfiles` metadata—none of the resolved package versions changed at all). That makes profiles easy to adopt incrementally across an existing monorepo.

## Onboard a new workspace

Profiles pay off immediately when setting up a new package. Give `@acme/cli` the testing tools by extending `testing` in [packages/cli/package.json](file:packages/cli/package.json):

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

Check `chai` again:

```sh
yarn why chai
```

`@acme/cli` now inherits the same Chai 6 and `uvu` versions as `@acme/api`. Later, upgrading a tool in `.yarnrc.yml` (or via `yarn up`) updates every workspace extending the profile at once—except `@acme/web`, until its explicit override is removed.

> A typo in `extends` fails loudly with `Workspace profile not found` instead of silently omitting dev tools.

## Apply a profile everywhere with `default`

Some tools belong in every workspace, like a formatter. A profile named `default` automatically applies to every workspace without needing `extends`. Add one to [.yarnrc.yml](file:.yarnrc.yml):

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

See who depends on `prettier` now:

```sh
yarn why prettier
```

All four workspaces depend on Prettier—the three packages plus the root workspace `acme@workspace:.`—without editing a single `package.json`.

> Profiles only supply `devDependencies`; runtime dependencies always stay in each workspace's own `package.json`. Profiles can also extend other profiles. Unlike *catalogs* (which share version ranges for dependencies each workspace still lists), profiles share the dependency entries themselves. See [Workspace profiles](/concepts/profiles) for details.
