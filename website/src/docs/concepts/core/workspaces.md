---
category: concepts
slug: concepts/workspaces
title: Workspaces
description: A tour of what Yarn has to offer to monorepo projects.
sidebar:
  order: 8
---

Workspaces are a core part of Yarn's design, making it easy to manage multiple packages within the same repository - a pattern you may already be familiar with under the name of "monorepo".

In Yarn, each workspace is an isolated package that can reference sibling workspaces in its dependencies. Because every workspace has its own `package.json`, it chooses which scripts and dependencies to share.

All projects use workspaces—even single-package repositories. The root workspace is always present and serves as the default workspace for the project.

## Why use a monorepo?

Monorepos offer several practical benefits:

- Changes spanning multiple packages land in a single PR, making cross-cutting refactors, shared modules, and coordinated frontend/backend releases much simpler.

- Sharing code and types across packages is straightforward—keeping frontend types aligned with backend types requires no publish cycle.

- Having a single repository gives you one atomic history of how every package worked together at any commit.

They also come with trade-offs:

- You can't easily mix public and private visibility inside the same repository. If part of the codebase must be open-source while the rest stays private, you'll usually need a separate repository (or a syncing workflow).

- CI hygiene matters more: if a failing check slips into `main`, every PR in the monorepo feels it until the build is fixed.

In practice, those trade-offs are manageable enough that monorepos work well for both open-source projects and large engineering organizations.

## Declaring workspaces

Add a `workspaces` field to your root `package.json` listing the workspace directories (glob patterns are supported):

```json
{
  "workspaces": [
    "packages/*"
  ]
}
```

## Managing workspaces

Yarn ships several tools specifically for working across workspaces:

- The [`catalog:`](/protocol/catalog) protocol shares dependency ranges across workspaces and is replaced with standard ranges at publish time.

- The [`workspace:`](/protocol/workspace) protocol declares dependencies on sibling workspaces and is also replaced at publish time.

- [Constraints](/concepts/constraints) lint and auto-fix dependency versions and manifest fields across the whole repository.

- Any first CLI argument containing a `/` runs the command in that directory—for example, `yarn ./documentation vite` runs `vite` inside `documentation`.

- [Workspace profiles](/concepts/profiles) declare shared dev dependencies once in `.yarnrc.yml` and apply them to workspaces automatically.

### Projects using several ecosystems

`yarn up`, `yarn workspaces foreach`, and `yarn workspaces list` only apply to the workspaces of the same ecosystem as the one you run them from. The ecosystem of a workspace is the one its manifest says: `js` by default, `py` for the package.json files setting `"ecosystem": "pypi"`, and `rs` for the crates.

Use the `-e,--ecosystem` option to select other ones, from any workspace. It can be repeated:

```bash
yarn workspaces list -e js -e rs
```

For workspace commands (`yarn workspaces list`, `yarn workspaces foreach`, `yarn workspaces focus`, etc.), see the [CLI reference](/cli/install/).
