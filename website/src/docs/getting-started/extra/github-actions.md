---
category: getting-started
slug: getting-started/github-actions
title: GitHub Actions
description: Using Yarn in GitHub Actions workflows.
---

Yarn provides a [`yarnpkg/setup-action`](https://github.com/yarnpkg/setup-action) action you can use in your CI workflows:

```yaml
name: JavaScript

on:
  push:

jobs:
  typecheck:
    name: Typecheck
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@de0fac2e4500dabe0009e67214ff5f5447ce83dd # 6.0.2

      - name: Setup Yarn
        uses: yarnpkg/setup-action@c9778d0717d1b46cf29f06ae5ae5ad41c1bb1c1a

      - name: Running TypeScript
        run: |
          yarn tsc
```

## Reporting what a pull request changes

The diff of a lockfile doesn't tell much to the people who review it. The [`yarn info --report`](/cli/info) command does: it prints which packages were updated (and whether each update is a patch, a minor, or a major), where the project now downloads packages from, and which workspaces the branch releases. With `--export=html` it also writes this report as a page (to the path given by `--export-path`), and when it runs in a workflow triggered by a pull request, the page is published as an [artifact of the pull request](https://blog.github.com/changelog/2026-12-15-pull-request-artifacts-public-preview/), where it can be read without leaving GitHub:

```yaml
name: Report

on:
  pull_request:

jobs:
  report:
    name: Report
    runs-on: ubuntu-latest

    permissions:
      contents: read
      pull-requests: write

    steps:
      - uses: actions/checkout@de0fac2e4500dabe0009e67214ff5f5447ce83dd # 6.0.2
        with:
          # The report compares the branch with the commit it forked from
          fetch-depth: 0

      - name: Setup Yarn
        uses: yarnpkg/setup-action@c9778d0717d1b46cf29f06ae5ae5ad41c1bb1c1a

      - name: Publish the report
        run: |
          yarn info --report
        env:
          GITHUB_TOKEN: ${{github.token}}
```

Each run replaces the page of the previous one, and pull requests that have nothing to report don't get any.

:::note
Pull request artifacts are a preview feature of GitHub, and the workflows triggered by the pull requests of forks only get a read-only token. When the page can't be published the command warns about it rather than failing the job, unless it's called with `--publish`.
:::
