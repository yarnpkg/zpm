---
category: concepts
slug: concepts/patches
title: Dependency patches
description: Fix a bug in a dependency without forking it while waiting for an upstream release.
sidebar:
  order: 2
---

Sometimes you need a small fix in a third-party dependency right away. Submitting an upstream PR is the right long-term move, but reviews and releases take time. In the meantime, you have two options:

- Use the [`git:`](/protocol/git) protocol to install directly from a fork or branch (provided the repository is configured to pack cleanly).
- Use the [`patch:`](/protocol/patch) protocol to store just the diff in your repository and let Yarn apply it on every install.

Patching lets you keep the fix small, reviewable in git, and isolated from the upstream package.

## Making patches

Run `yarn patch <package>` to extract a package into a temporary directory you can edit freely.

Once you've made your changes, run `yarn patch-commit -s <path>` with the temporary directory Yarn printed. Yarn writes a `.patch` file into `.yarn/patches` and updates your `package.json` to reference it. Commit both files so teammates and CI get the fix automatically.

## Maintaining patches

By default, `yarn patch <package>` starts from the original unpatched package. To build on top of an existing patch instead, pass `--update`:

```sh
yarn patch --update <package>
```

Then run `yarn patch-commit -s <path>` again to regenerate the patch file.

Upgrading a patched dependency through `yarn up` or `yarn add` preserves its `patch:` wrapper. If the patch no longer applies cleanly to the new version, the install fails and tells you which dependency needs attention—so you can either refresh the patch against the new version or remove the `patch:` reference if upstream fixed the issue.

## Limitations

- Patches are applied at fetch time rather than resolution time, after dependencies have already been read from metadata. Use [`packageExtensions`](/configuration/yarnrc#field-packageextensions) if you need to add or fix a package's declared dependencies.
- Patches are poorly suited to binary or heavily minified files, where line-based diffs are fragile.
