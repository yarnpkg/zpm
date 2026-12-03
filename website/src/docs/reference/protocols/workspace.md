---
category: protocols
slug: protocol/workspace
title: Workspace Protocol
description: How workspace dependencies work in Yarn.
---

The `workspace:` protocol links a dependency to another local workspace in the same monorepo, guaranteeing that Yarn never resolves it from a remote registry. See [Workspaces](/concepts/workspaces) for an overview.

```sh
yarn add @acme/utils@workspace:^
```

## Supported ranges

When you pack or publish a workspace (`yarn pack` or `yarn npm publish`), Yarn replaces `workspace:` ranges with standard semver ranges computed from the target workspace's current `version` (say `1.2.3`):

| Declared range | Published range |
| --- | --- |
| `workspace:^` | `^1.2.3` |
| `workspace:~` | `~1.2.3` |
| `workspace:*` | `1.2.3` |
| `workspace:^1.0.0` | `^1.0.0` |

You can also reference a workspace by its relative path from the project root (for example `workspace:packages/utils`), which is replaced with the workspace's exact version on publish.
