---
category: getting-started
slug: getting-started/migrating-from-uv
title: Migrating from uv
description: Install your uv projects with Yarn, in the same monorepo as your JavaScript projects.
---

Yarn can install Python projects: each project becomes a Python workspace (`"ecosystem": "pypi"`) whose dependencies use the [`pypi:` protocol](/protocol/pypi), resolved by an island using the `venv` linker. Running `yarn install` creates a regular `.venv` in each project, usable by any Python tool.

## Importing projects

Run `yarn import uv` from the root of your Yarn project, passing the folders containing a `pyproject.toml`:

```sh
yarn import uv services/api --recursive --dry-run   # preview
yarn import uv services/api --recursive
yarn install
```

For each project, the command writes a `package.json` next to its `pyproject.toml`, adds it to the root `workspaces`, and registers an island in `.yarnrc.yml`. With `--recursive`, the local projects it depends on (path sources, uv workspace members) are imported as well.

The `pyproject.toml` and `uv.lock` files are left untouched; you can keep using uv while migrating. The command writes the versions of `uv.lock` to `yarn.lock`, which is all the installs read from then on: run `yarn import uv` again to bring the versions uv locked since.

| uv | Yarn |
| --- | --- |
| `project.dependencies` | `dependencies` (`pypi:` ranges) |
| `dependency-groups.dev`, `tool.uv.dev-dependencies` | `devDependencies` (other groups with `--group <name>`) |
| `pkg[extra]` | `pypi:<range>#extras=extra` |
| `pkg; sys_platform == 'darwin'` | `pypi:<range>#marker=...` |
| `tool.uv.sources` with `path` or `workspace = true` | `workspace:^`, installed in editable mode |
| `tool.uv.sources` with `index` | a `packageRules` entry routing the package to the index |
| `tool.uv.override-dependencies` | the workspace's `resolutions` (applied to its island) |
| `tool.uv.constraint-dependencies` | the island's `pypiConstraints` |
| `requires-python` | the island's `pythonVersion` |
| `uv.lock` | the island's entry in `yarn.lock`, with the versions uv had locked |
| `exclude-newer = "2 days"` (or `"P2D"`) | `pypiMinimalAgeGate: 2d` (global); absolute dates have no equivalent and are reported |
| `[[tool.uv.index]]` with `default = true`, `index-url` | `pypiRegistryServer` (global) |
| `exclude-newer-package = { pkg = false }` | a `packageRules` entry with `pypiMinimalAgeGate: 0s` |

The settings that apply to the whole project (`pypiRegistryServer`, `pypiMinimalAgeGate`) are written at the top level of `.yarnrc.yml`; when the imported projects disagree, the first one (in path order) wins and the others are reported. If `.yarnrc.yml` already sets one of them to a different value, the import fails without writing anything: remove that setting from `.yarnrc.yml` and run it again.

Some things aren't imported and are reported instead:

- Credentials (`UV_INDEX_<NAME>_USERNAME` / `UV_INDEX_<NAME>_PASSWORD`, keyring) must be added by hand, as `pypiAuthToken` / `pypiAuthIdent` (with `${ENV_VAR}` interpolation) in a `packageRules` or `sourceRules` entry, or at the top level for the default index.
- Yarn queries a single index per package: `extra-index-url` and the `[[tool.uv.index]]` entries that are neither `default` nor `explicit` are only used for the packages whose source points to them.

Optional dependencies aren't copied into the manifest: Yarn reads them from `pyproject.toml` when a dependent requests them (`mylib[server]` adds the requirements of that extra to the dependent).

## Configuration

A typical configuration, with a public mirror as default index and a private index for internal packages:

```yaml
pypiRegistryServer: https://socket-registry.example.com/pypi/simple/
pypiMinimalAgeGate: 2d
pythonVersion: "3.12"

# Lock wheels for the developers' and CI's platforms
systemSet:
  - {os: darwin, cpu: arm64}
  - {os: linux, cpu: x64, libc: glibc}
  - {os: linux, cpu: arm64, libc: glibc}

packageRules:
  - ecosystemFilter: pypi
    packageFilter: "mycompany-*"
    pypiRegistryServer: https://pypi.fury.io/mycompany/
    pypiAuthToken: ${GEMFURY_TOKEN:-}
    pypiMinimalAgeGate: 0s

unstableIslands:
  api:
    workspaces: [api]
    linker: venv
```

## One island per project, or shared islands

`yarn import uv` creates one island per project, which reproduces uv's behavior: each project resolves its dependencies independently, and can pick versions other projects don't. Workspaces can also share an island (list several workspaces in its `workspaces` field): they then get a single version of each package, which is what a uv workspace does. Shared islands make upgrades consistent across projects, at the cost of having to agree on versions.

## Day-to-day usage

```sh
yarn install                 # creates/updates every .venv
yarn python -m pytest        # runs the workspace's venv Python
.venv/bin/pytest             # the venv also works without Yarn
yarn workspace api run test  # scripts run with the venv activated
```

IDEs only need to be pointed at `<project>/.venv/bin/python`.

## Differences from uv

- Markers are evaluated for the systems listed in `systemSet` and the island's Python version, rather than solved for every possible environment: a lockfile generated for macOS and Linux won't contain Windows wheels unless Windows is listed.
- An island targets a single Python version (`pythonVersion`); uv's lockfiles can fork on `python_version` markers.
- Git and direct URL sources aren't supported yet; they're reported by the import command.
- Source distributions are built with pip's build isolation, inside a venv created from the island's interpreter.
- Venv islands aren't supported on Windows yet (see the [limitations](/protocol/pypi#limitations) of the `pypi:` protocol).
