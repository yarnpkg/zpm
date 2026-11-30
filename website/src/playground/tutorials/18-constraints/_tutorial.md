The more workspaces a project has, the harder it gets to keep them consistent: same license, same versions of shared dependencies, same fields filled in… *Constraints* turn those conventions into rules that Yarn checks, and can often fix by itself.

## Install the project

Rules are written in JavaScript, in [yarn.config.cjs](file:yarn.config.cjs). Since they run on Node.js, this project depends on `@yarnpkg/node`, as seen in a previous tutorial.

```sh
yarn install
```

## Check the rules

The project starts with a single rule: every workspace must be released under the MIT license. Notice that it doesn't *check* anything — it states what the field should be, and Yarn compares that with what the manifests say.

> Like everything involving Node.js, this takes a few seconds in the sandbox.

```sh fails
yarn constraints
```

Two workspaces are missing the field.

## Let Yarn fix them

Rather than editing them by hand, ask Yarn to apply the rule.

```sh
yarn constraints --fix
```

Open [packages/utils/package.json](file:packages/utils/package.json) to see the result.

## Write a rule

The two packages of this project depend on different versions of `ms`. Let's require a single one. In [yarn.config.cjs](file:yarn.config.cjs), add a second loop right after the first:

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

Then apply it.

```sh
yarn constraints --fix
```

## Install what changed

The rule changed a manifest; install the dependency it now asks for.

```sh
yarn install
```

Run on CI, `yarn constraints` makes sure the rules keep being followed — it fails as soon as one is broken.

> Constraints have access to the whole project: workspaces, their dependencies, any field of their manifests. The [constraints documentation](/concepts/constraints) covers what can be done with them.
