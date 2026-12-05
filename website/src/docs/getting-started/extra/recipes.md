---
category: getting-started
slug: getting-started/recipes
title: Recipes
description: Practical Yarn workflows and configurations.
---

## TypeScript + Plug'n'Play quick start

Initialize a new project:

```sh
yarn init
```

Add TypeScript and configure [VS Code integration](/getting-started/editor-sdks):

```sh
yarn add --dev typescript
yarn dlx @yarnpkg/sdks vscode
```

## Run a Yarn command in another directory

Pass any path containing a `/` as the first argument to run a Yarn command in that directory—no `cd` required:

Create a new workspace inside a monorepo (Yarn creates the directory if needed):

```sh
yarn packages/my-new-lib init
```

Run a binary or script inside a specific workspace:

```sh
yarn packages/app tsc --noEmit
```

## Hybrid PnP + `node_modules` monorepo

If most of your repository uses Plug'n'Play, but one subproject (for example a React Native app) requires a traditional `node_modules` directory, you can isolate it with its own lockfile:

1. Create the directory and an empty `yarn.lock` so Yarn treats it as a separate project root:

```sh
mkdir -p nm-packages/myproj
touch nm-packages/myproj/yarn.lock
```

2. Switch that subproject to the `node-modules` linker:

```sh
yarn nm-packages/myproj config set nodeLinker node-modules
```

3. Ignore that directory from the root project's Plug'n'Play map in your root `.yarnrc.yml`:

```yaml
pnpIgnorePatterns:
  - ./nm-packages/**
```

4. Run `yarn install` in the repository root to regenerate `.pnp.cjs`, then run `yarn nm-packages/myproj install` to install the isolated project.

## Generate a Software Bill of Materials

[`yarn info --sbom`](/cli/info) prints a Software Bill of Materials (SBOM) listing the packages your project depends on, along with their versions, licenses and [Package URLs](https://github.com/package-url/purl-spec), for vulnerability scanners and license compliance tools to consume. It describes the active workspace by default, or every workspace with `-A,--all`:

```sh
# CycloneDX 1.6, the default format
yarn info --sbom > sbom.cdx.json

# SPDX 2.3
yarn info -A --sbom --format=spdx > sbom.spdx.json
```

Packages that are only needed by development dependencies are listed too, but marked as such (with the `excluded` scope in CycloneDX, and `DEV_DEPENDENCY_OF` relationships in SPDX). Set `SOURCE_DATE_EPOCH` to a Unix timestamp to get the same document each time the dependency tree is the same.
