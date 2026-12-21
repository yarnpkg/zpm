---
category: protocols
slug: protocol/git
title: Git Protocol
description: How git dependencies work in Yarn.
---

The `git:` protocol fetches packages directly from a git repository. This is useful when you need to use a version of a package that has not been published to the npm registry.

:::caution
Git dependencies are only allowed when their repository matches one of the patterns in the `approvedSources` setting, wherever they appear in the dependency tree. The default list is empty, so projects must opt in before Yarn will fetch from git. GitHub repositories are approved by a pattern matching either `https://github.com/<owner>/<repo>.git` or `git@github.com:<owner>/<repo>.git`, however the dependency is written; other repositories are matched against their URL as written, so their ssh and https forms need separate patterns.
:::

```sh
yarn add typanion@git@github.com:arcanis/typanion.git
```

## Packing

The target repository isn't used as-is—Yarn packs it first before adding it to the cache.

:::note
To match what the repository would produce if published, Yarn detects which package manager the repository uses: Yarn if it has a `yarn.lock`, pnpm if it has a `pnpm-lock.yaml`, npm if it has a `package-lock.json`, and Yarn otherwise.
:::

## Commit pinning

You can pin a tag, commit, branch, or semver tag with an explicit fragment key (without a keyword, Yarn infers the ref type):

```text
git@github.com:yarnpkg/zpm.git#tag=v6.0.0
git@github.com:yarnpkg/zpm.git#commit=a806c88
git@github.com:yarnpkg/zpm.git#head=main
git@github.com:yarnpkg/zpm.git#semver:^1.0.0
```

## Workspaces support

Individual workspaces can be installed from a git monorepo as long as the remote repository uses Yarn (or npm, provided `npm@>=7` is installed on the system):

```text
git@github.com:my-org/monorepo.git#workspace=@my-org/utils&tag=@my-org/utils/1.2.0
```

:::caution
Not all package managers support installing workspaces from git repositories; avoid relying on this feature in `dependencies` of packages you intend to publish.
:::
