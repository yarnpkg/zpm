---
category: concepts
slug: concepts/nvm
title: Node.js versioning
description: Pin the version of Node.js (and Python) used in your project.
sidebar:
  order: 3
---

Version managers like nvm, fnm, or Volta help switch Node.js versions locally, but they still rely on every developer and CI runner configuring their own environment. Yarn treats the runtime as part of the project instead: declared in the repository, locked in `yarn.lock`, and installed automatically when needed.

## Version files

Most projects want one Node.js version across all scripts and workspaces. Write it in a `.node-version` file at the root of the project—the same file nvm, fnm, and similar tools read. New projects created with `yarn init` already include one set to the latest major release of Node.js. Python works the same way with `.python-version`:

```bash
echo 24 > .node-version
echo 3.13 > .python-version
```

Yarn interprets the first version in each file as a semver range: `24` resolves to the latest 24.x release, `24.11.1` pins that exact release, and `v` (`v24`) or `cpython-` (`cpython-3.13`) prefixes are accepted. Values Yarn cannot resolve (`lts/*`, `system`, `pypy3.10`, ...) are ignored with a warning so other tools can still use them.

When a version file is present, Yarn adds the matching builtin package—`@yarnpkg/node` for Node.js, or `@yarnpkg/python` for [python-build-standalone](https://github.com/astral-sh/python-build-standalone) CPython builds—to the root workspace and locks it in `yarn.lock`. Its binaries (`node`, or `python` and `python3`) are exposed on the `PATH` of every script in the project, including child workspaces and dependency build scripts, without adding extra edges to the dependency graph.

Engines declared via version files are **lazy by default**: a fresh clone doesn't download Node.js or Python during `yarn install`; Yarn fetches the locked binary the first time a command invokes `node` or `python` (so CI jobs that never run JavaScript or Python don't pay for the download). You can override this in two ways:

- Run `yarn install --fetch-lazy` to download lazy binaries upfront (for example when building a Docker or CI image).
- Set `dependenciesMeta["@yarnpkg/node"].lazy` (or `@yarnpkg/python`) to `false` in the root `package.json` to always download it during install.

For Python projects, the Python engine is downloaded eagerly whenever a [venv island](/protocol/pypi#python-version) needs it as its interpreter, and also sets the default Python version for islands that don't specify `pythonVersion`. Because a single Python patch version may exist across multiple `python-build-standalone` builds, Yarn records the release tag in the lockfile (for example `@yarnpkg/python@builtin:3.13.1-20241206`). Ranges resolve against the latest release; pin a build-qualified version if you need an older release. Builds are fetched from [`pythonDownloadMirror`](/configuration/yarnrc#field-pythondownloadmirror).

Like other development dependencies, engines aren't installed during `--production` installs.

### Island version files

[Islands](/protocol/pypi) can override the root runtime versions: placing a `.node-version` or `.python-version` file inside any workspace belonging to an island overrides the root version files for that entire island while leaving the rest of the project untouched:

```text
.node-version            24
.python-version          3.13
packages/
  legacy-api/
    .node-version        20     (the island of legacy-api uses Node.js 20)
    .python-version      3.11   (and Python 3.11)
```

Island engines are resolved with the island, stored in the island's section of `yarn.lock`, and downloaded with the island rather than lazily. All workspaces in an island share one version per engine.

## Using the managed Node.js

Once configured, Yarn injects the managed `node` binary into your environment automatically:

- **Package scripts:** any script calling `node` (or a Node-based tool like `tsc` or `vitest`) uses the project's locked Node.js version.
- **Direct CLI commands:** `yarn node --version`, `yarn node script.js`, and `yarn exec node --version` all run the project's Node.js.

## Per-workspace versions and explicit `@yarnpkg/node`

The version in `.node-version` acts as the project-wide default. If a specific workspace needs a different major version (for example, a legacy service still on Node.js 22), declare `@yarnpkg/node` directly in that workspace's `devDependencies`:

```json
{
  "name": "@acme/legacy-web",
  "devDependencies": {
    "@yarnpkg/node": "builtin:^22.0.0"
  }
}
```

You can also run `yarn add --dev @yarnpkg/node@^22` (Yarn recognizes `@yarnpkg/node` as a builtin package automatically).

If several workspaces share an override in a monorepo, group it in a [workspace profile](/concepts/profiles):

```yaml
workspaceProfiles:
  legacy-node:
    devDependencies:
      "@yarnpkg/node": "builtin:^22.0.0"
```

Workspaces that add `"extends": ["legacy-node"]` to their `package.json` run on Node.js 22 while every other workspace continues using `.node-version`. A workspace's own `devDependencies` always wins over profiles and `.node-version`.

### Marking explicit `@yarnpkg/node` dependencies as lazy

Engines declared through `.node-version` are lazy automatically. If you declare `@yarnpkg/node` explicitly in `package.json` instead and want the same on-demand download behavior, mark it as lazy in the root `package.json`:

```json
{
  "dependenciesMeta": {
    "@yarnpkg/node": {
      "lazy": true
    }
  }
}
```

Any package with binaries can be marked `lazy: true` the same way. Regular npm packages are fetched once when added so `yarn.lock` records their checksum, then downloaded lazily on fresh clones; `@yarnpkg/node` skips that initial download because its platform-specific archives aren't checksummed in `yarn.lock`.

## Upgrading Node.js

Because the resolved Node.js version is locked in `yarn.lock`, Yarn won't silently upgrade it on regular installs. To update it:

```bash
# Move the lockfile to the latest release matching your current range (or .node-version)
yarn up -R @yarnpkg/node

# Upgrade an explicit @yarnpkg/node dependency to the latest Node.js release
yarn up @yarnpkg/node

# Switch an explicit dependency to a specific range
yarn up @yarnpkg/node@builtin:^24.0.0
```

When using `.node-version`, change the version in `.node-version` and run `yarn install` to move to a new major release.

## Platform support

`@yarnpkg/node` downloads the build matching your operating system, architecture, and C library:

- Linux (`x64`, `arm64`), both glibc and musl
- macOS (`x64`, `arm64`)
- Windows (`x64`, `arm64`)

On mixed-platform teams, Yarn records metadata for every target platform in `yarn.lock`, along with the checksums of the binaries of the systems listed in [`systemSet`](/configuration/yarnrc#field-systemset), while each developer only installs the binary for their own machine.

### Alpine and other musl-based systems

Official Node.js Linux builds link against glibc and won't run on musl-based distributions like Alpine. On musl systems, Yarn automatically installs the Node.js project's [unofficial musl builds](https://unofficial-builds.nodejs.org) without any extra configuration.

Both glibc and musl variants are recorded in `yarn.lock` together, so an Alpine container gets the musl binary while Ubuntu and macOS machines get the official builds. Because unofficial musl builds are published slightly after official releases (and not for every release), resolving on a musl system only picks versions that have a musl build; if a release resolved on glibc lacks a musl build yet, Yarn reports that clearly when installing on musl.

Both download sources can be pointed at internal mirrors via [`nodeDistUrl`](/configuration/yarnrc#field-nodedisturl) and [`nodeUnofficialDistUrl`](/configuration/yarnrc#field-nodeunofficialdisturl).
