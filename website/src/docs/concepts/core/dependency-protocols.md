---
category: concepts
slug: concepts/protocols
title: Dependency protocols
description: The various options you have to define dependencies in your application.
sidebar:
  order: 3
---

Yarn supports various protocols for defining dependencies in your application. While you're certainly familiar with the semver protocol which downloads packages from the npm registry, Yarn is also able to retrieve packages from git, the filesystem, or even generate them on the fly.

## Available protocols

:::note
Some of these protocols have alternative syntaxes, such as the git protocol which also supports strings like `<username>/<reponame>`. Check their respective pages for more information.
:::

<div class="[&_table]:table-fixed [&_th:first-child]:w-[200px]">

| Protocol | Description |
| --- | --- |
| `builtin:` | Reference a Yarn-managed runtime such as `@yarnpkg/node` or `@yarnpkg/python`. |
| `catalog:` | Delegate the dependency range to the project configuration. |
| `exec:` | Generate a package on the fly via a script. |
| `file:` | Snapshot a local folder or extract a `.tgz` archive. |
| `git:` | Retrieve a package from a git repository. |
| `jsr:` | Download a package from the JSR registry. |
| `link:` | Point directly at a local folder without reading its dependencies. |
| `npm:` | Download a package from the npm registry. |
| `patch:` | Apply a local patch to an existing package. |
| `portal:` | Link to a local package directory and resolve its dependencies. |
| `pypi:` | Download a package from the Python Package Index. |
| `workspace:` | Connect a workspace to another workspace in the same monorepo. |

</div>

## Tarball URLs

A dependency can also point to a `.tgz` archive on a web server, without any protocol prefix:

```sh
yarn add my-pkg@https://example.com/tarballs/my-pkg-1.0.0.tgz
```

:::caution
Like [git dependencies](/protocol/git), tarball URL dependencies are only allowed when their URL matches one of the patterns in the `approvedSources` setting (for example `https://example.com/tarballs/*`), wherever they appear in the dependency tree. The default list is empty, so projects must opt in before Yarn will download them. Packages from the npm registry and [local archives](/protocol/file) aren't affected.
:::
