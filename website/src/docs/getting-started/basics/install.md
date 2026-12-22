---
category: getting-started
slug: getting-started
title: Installation
description: Yarn's in-depth installation guide.
---

:::note
This website documents Yarn 6. The Yarn 4 documentation lives on [v4.yarnpkg.com](https://v4.yarnpkg.com/), and the [breaking changes](/getting-started/breaking-changes) page lists what changes when migrating from Yarn 4.
:::

Yarn is intended to be used with [Yarn Switch](/concepts/switch), a tool that lets you use different Yarn versions depending on the project you're in.

```bash
curl -sS https://repo.yarnpkg.com/install | bash
```

On Windows, run the following command from PowerShell instead:

```powershell
powershell -c "irm https://repo.yarnpkg.com/install.ps1 | iex"
```

:::note
Package scripts run through Yarn's [portable shell](/appendix/lifecycle-scripts#shell), which behaves the same on every platform. The scripts of [tasks](/concepts/tasks) are executed by bash; on Windows, Yarn uses the bash shipped with [Git for Windows](https://gitforwindows.org/), or any other `bash.exe` found in your `PATH` (except for the WSL launcher, since scripts must run on the host).
:::

:::caution
You will likely have to restart your terminal sessions, **IDEs included**, for the changes to take effect.
:::

Once Yarn Switch is ready, if you wish to start a new project, running `yarn init` is all that's needed. If you instead prefer to migrate an existing project, run the following command:

```
yarn switch zpm set version zpm
```

It instructs Yarn Switch to download the latest version of Yarn on its `zpm` release branch and run the `yarn set version zpm` command with it. This command will in turn update `packageManager` with the appropriate version.

## Updating Yarn

Whenever you want to update Yarn to the latest version, run:

```bash
yarn switch up
```

Yarn Switch updates your project to the latest available Yarn version on the configured release line.

## Alternative installs

### Corepack

While Corepack doesn't support installing platform-specific binaries directly, setting `YARNSW_COREPACK_COMPAT=1` tells Corepack to install Yarn Switch and forward Yarn commands to it.

This isn't recommended for local development, but it unblocks environments where Corepack installs dependencies before your own build commands run (such as certain CI or PaaS runners).

### GitHub Actions

Use [`yarnpkg/setup-action`](https://github.com/yarnpkg/setup-action) to install Yarn on GitHub Actions (see [GitHub Actions](/getting-started/github-actions) for a pinned example):

```yaml
jobs:
  my-job:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Setup Yarn
        uses: yarnpkg/setup-action@main
```

### Self-managed binaries

Our [release archives](https://github.com/yarnpkg/zpm/releases) include two binaries:

- `yarn` is [Yarn Switch](/concepts/switch), which reads `packageManager` and dispatches to the right release.
- `yarn-bin` is the package manager binary itself (`yarn install`, `yarn add`, etc.).

To bypass Yarn Switch, extract `yarn-bin` somewhere on your `PATH` and rename it to `yarn`.
