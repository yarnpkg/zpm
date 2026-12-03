---
category: appendix
slug: appendix/workspaces-and-peer-deps
title: Workspaces & peer deps
description: Why node_modules and pnpm linkers cannot represent all workspace and peer-dependency trees.
sidebar:
  order: 1
---

Consider a monorepo with three workspaces—a shared `component-lib` that declares `react` as a peer dependency, alongside `web` (on React 18) and `mobile` (on React 19):

### packages/component-lib

```json
{
  "name": "component-lib",
  "peerDependencies": {
    "react": "*"
  }
}
```

### packages/web

```json
{
  "dependencies": {
    "component-lib": "workspace:*",
    "react": "^18"
  }
}
```

### packages/mobile

```json
{
  "dependencies": {
    "component-lib": "workspace:*",
    "react": "^19"
  }
}
```

With a `node_modules` layout, hoisting produces something like this:

- `node_modules/react` has version 18 (hoisted from `packages/web`)
- `packages/mobile/node_modules/react` cannot be hoisted and stays at version 19
- `packages/mobile/node_modules/component-lib` is a symlink to `packages/component-lib`

This tree is invalid. Because Node.js's `node_modules` resolution algorithm [always resolves symlinks](https://github.com/nodejs/node/issues/3402) before loading modules, `component-lib` always resolves `react` from `packages/component-lib` upwards—finding `node_modules/react` (version 18) even when imported by `mobile`, despite `mobile` providing React 19.

No `node_modules` layout can represent this graph accurately without duplicating `component-lib`.

:::note
pnpm provides [`injectWorkspacePackages`](https://pnpm.io/settings#injectworkspacepackages) to work around this by hard-linking copies of `component-lib` into both `mobile` and `web`, at the cost of extra filesystem operations and needing to resync files as you edit the workspace.
:::
