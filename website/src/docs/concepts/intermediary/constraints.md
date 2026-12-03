---
category: concepts
slug: concepts/constraints
title: Constraints
description: Yarn constraints, a way to enforce common rules across a project.
sidebar:
  order: 1
---

Constraints let you define and enforce rules across every workspace in your repository—validating `package.json` fields, catching mismatches, and auto-fixing them with `yarn constraints --fix`.

Unlike ESLint, constraints inspect the entire resolved dependency graph, making it straightforward to write rules that static file analysis can't easily express—such as enforcing a single version of a shared dependency or checking for circular workspace references.

## Defining constraints

Create a `yarn.config.ts`, `yarn.config.mjs`, or `yarn.config.cjs` file at the root of your project exporting an object with a `constraints` method. Yarn calls it with a `Yarn` context object exposing your workspaces and dependencies:

### Enforcing dependency versions

```js
module.exports = {
  async constraints({Yarn}) {
    for (const dep of Yarn.dependencies({ident: `react`})) {
      dep.update(`^19.0.0`);
    }
  },
};
```

### Enforcing `package.json` fields

```js
module.exports = {
  async constraints({Yarn}) {
    for (const workspace of Yarn.workspaces()) {
      workspace.set(`license`, `MIT`);
    }
  },
};
```

## Declarative model

Constraints are declarative: you describe the desired state, and Yarn compares that against your manifests. When something differs, `yarn constraints` reports the mismatch and exits non-zero; `yarn constraints --fix` updates the manifests to match.

Because Yarn computes the diff for you, don't guard updates with manual `if` checks. For example, this check is redundant and should be dropped:

```js
module.exports = {
  async constraints({Yarn}) {
    for (const dep of Yarn.dependencies({ident: `react`})) {
      // No need to check the current range—just call `update`.
      if (dep.range !== `^19.0.0`) {
        dep.update(`^19.0.0`);
      }
    }
  },
};
```

## TypeScript support

To write typed constraints, install `@yarnpkg/types` in your root workspace:

```sh
yarn add --dev @yarnpkg/types
```

Then rename your config file to `yarn.config.ts` and wrap it with `defineConfig`:

```ts
import {defineConfig} from '@yarnpkg/types';

export default defineConfig({
  async constraints({Yarn}) {
    // `Yarn` is now fully typed.
  },
});
```

The TypeScript form uses the exact same `constraints` API as JavaScript, so existing rules can be moved over directly.
