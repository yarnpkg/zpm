---
category: getting-started
slug: getting-started/migration-mode
title: Migration Mode
description: An advanced mode for gradually migrating large-scale monorepos to Yarn.
---

Migrating to new major releases of Yarn on small repositories is easy thanks to the `packageManager` field. As soon as you update it, either manually or through `yarn set version`, [Yarn Switch](/concepts/switch) will start using this new version. Committing the update in the repository will make sure everyone pulling your repository will use the exact version of Yarn you intended.

This workflow works well in the majority of cases, but what of large high-velocity monorepos? Imagine a monorepo receiving hundreds of PRs a day from dozens of contributors. Performing upgrades between major releases there can be scary for developer experience teams - could the new version include an unforeseen regression that would impact your users?

The migration mode is a tool that lets you configure the repository so that only some people use the new release, allowing you to efficiently perform gradual rollouts.

:::warning[WARNING]
Keep in mind the procedure described here is intended for **high-velocity repositories** with **dozens of contributors**. Those repositories tend to have dedicated developer experience teams that can afford to spend more time validating software migrations.

For most other situations the `yarn set version` flow is recommended.
:::

## What is the migration mode?

Under the migration mode, [Yarn Switch](/concepts/switch) uses the `packageManagerMigration` field from your `package.json` rather than `packageManager`.

Some default settings also change:

- The lockfile is written in `.yarn/ignore/migration` rather than the project root.
- The local cache is disabled; newly downloaded packages are stored in the global system cache.

Those changes serve one goal: **the Yarn version you're migrating to isn't allowed to have a lasting effect on the repository**. Only contributors who opt into the migration can be affected by potential regressions.

## How to enable the migration mode?

1. Add a new `packageManagerMigration` field next to the existing `packageManager` field.

2. Anyone who wishes to opt into the migration runs `yarn switch link --migration`.

3. Opting out is as simple as running `yarn switch unlink`.

Yarn Switch automatically unlinks migrations once the `packageManagerMigration` field is removed from the repository.

## Special considerations

### Manipulating dependencies during a migration

Should you change your project dependencies while under the effects of a migration, Yarn will upgrade the _migrated_ lockfile (ie. the one in `.yarn/ignore/migration`) but not the mainstream one.

Since your CI workflows will likely report errors due to the automatic enablement of the `--immutable` flag, users who opt-in to the migration mode will need to run the following command locally and check-in the produced changes:

```
YARN_ENABLE_MIGRATION_MODE=0 yarn install
```

Setting `YARN_ENABLE_MIGRATION_MODE=0` makes Yarn Switch run the version from the `packageManager` field for this command only, so the mainstream lockfile is updated by the release everyone else uses.

### Configuration defaults

Yarn 6 uses stricter defaults than Yarn 4 for `approvedGitRepositories`, `enableScripts`, and `npmMinimalAgeGate` (see the [breaking changes](/getting-started/breaking-changes#configuration-defaults)). Outside of the migration mode, the first install writes the Yarn 4 values into `.yarnrc.yml` (projects migrating from Yarn Classic also get `nodeLinker: node-modules`; see [Migrating from Yarn Classic](/getting-started/migrating-from-yarn-classic)).

Under the migration mode the root lockfile stays in the format of the release you migrate from, so Yarn instead applies those values to every command without writing them (Yarn 4 releases that don't know a setting such as `approvedGitRepositories` refuse to run when it's in the project `.yarnrc.yml`). Settings you define in the home `.yarnrc.yml` or the environment take precedence. The values get written to `.yarnrc.yml` by the first install that runs outside of the migration mode.

### Zero-installs

You'll notice an issue when running installs on [zero-install](/concepts/zero-installs)-enabled repositories: Yarn will update the `.pnp.cjs` and associated files, but **you shouldn't commit those changes**.

We didn't find a way to write these files in temporary directories, as various third-party tools (Esbuild, TypeScript, ...) read information directly from them.
