As a monorepo grows, keeping every workspace consistent gets harder: the same license, matching versions of shared dependencies, required manifest fields, and so on. *Constraints* turn those conventions into executable rules that Yarn checks—and can often auto-fix.

## Install the project

Rules live in [yarn.config.cjs](file:yarn.config.cjs) and execute using the project's Node.js from [.node-version](file:.node-version). Start by installing the project:

```sh
yarn install
```

## Check the rules

This repository starts with one rule: every workspace must declare the `MIT` license. Notice that the rule doesn't write an `if` check—it declares what the field *should* be, and Yarn compares that against every `package.json`.

> Because `yarn constraints` runs Node.js (downloading it lazily on the first run), this step takes several seconds in the browser sandbox.

```sh fails
yarn constraints
```

Two workspaces (`acme` and `@acme/utils`) are missing the `license` field.

## Auto-fix the violations

Instead of editing each manifest by hand, let Yarn apply the rule:

```sh
yarn constraints --fix
```

Open [packages/utils/package.json](file:packages/utils/package.json) to see the added `"license": "MIT"` field.

## Write a dependency rule

The two packages in this repo currently depend on different versions of `ms`. Add a second loop right after the first in [yarn.config.cjs](file:yarn.config.cjs) to enforce one version:

```diff javascript
     for (const workspace of Yarn.workspaces()) {
       workspace.set(`license`, `MIT`);
     }
+    for (const dependency of Yarn.dependencies({ident: `ms`})) {
+      dependency.update(`^2.1.3`);
+    }
   },
```

<!-- check: ms-rule -->

Apply the new rule:

```sh
yarn constraints --fix
```

## Install the updated range

The rule updated `packages/utils/package.json`; run `yarn install` to bring the lockfile and install in sync:

```sh
yarn install
```

Running `yarn constraints` on CI catches any rule violations before they merge—exiting non-zero as soon as a manifest drifts.

> Constraints can inspect every workspace, dependency, and manifest field in the repository. See the [constraints documentation](/concepts/constraints) for the full API, including TypeScript support via `yarn.config.ts`.
