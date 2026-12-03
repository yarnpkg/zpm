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
