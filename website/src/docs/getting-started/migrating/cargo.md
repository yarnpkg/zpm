---
category: getting-started
slug: getting-started/migrating-from-cargo
title: Migrating from Cargo
description: Install the crates of your Cargo workspace with Yarn, in the same monorepo as your JavaScript projects.
---

Yarn can install the dependencies of Rust crates: each crate becomes a workspace whose dependencies are resolved by an island using the `cargo` linker. Cargo still builds the crates; Yarn gives it the versions to use (`Cargo.lock`) and their sources, so that `cargo build` doesn't download anything.

## Importing a Cargo workspace

The Cargo workspace is the one at the root of your Yarn project. Run `yarn import cargo` from there:

```sh
yarn import cargo
yarn install
cargo build
```

The command adds the crates to the `workspaces` of the root `package.json`, adds a Cargo island to `.yarnrc.yml`, and writes the versions of `Cargo.lock` to `yarn.lock`:

| Cargo | Yarn |
| --- | --- |
| `[workspace].members` | the `workspaces` of the root `package.json` |
| `[workspace].exclude` | the same patterns, negated (`!crates/old`), in `workspaces` |
| `Cargo.lock` | the island's entry in `yarn.lock`, with the versions Cargo had locked |
| the crates | a `rust` island with the `cargo` linker (or the Cargo island the project already has) |

Nothing is written when Yarn can't install the crates: the command reports what's missing first (see the limitations below).

The root of your Yarn project is a package (its `package.json`), so it can't be a crate as well: a workspace is either a package or a crate. A crate at the root of the Cargo workspace (the layout of `cargo new`) must move to a folder of its own, listed in `members`, before it's imported. The same goes for any folder that has both a `package.json` and a `Cargo.toml`.

## What Yarn writes

From then on, `yarn.lock` is what decides the versions of the crates; the other files are written from it by each install:

- the `members` of the root `Cargo.toml`, which lists the crates of the island;
- `Cargo.lock`, the way Cargo would write it, for `cargo build --locked` to accept it;
- `.cargo/config.toml`, which includes a file telling Cargo to use the crates Yarn installed rather than to download them. The include is optional, so Cargo still works as usual when the project isn't installed.

Commit them along with `yarn.lock`. A `Cargo.lock` changed by Cargo itself (`cargo update`, say) is overwritten by the next install; use `yarn up` to upgrade the crates instead.

Cargo reads the included file from version 1.94 on; the older versions download the crates on their own, and the install warns about it.

## Day-to-day usage

```sh
yarn install               # installs the crates for Cargo
yarn add serde             # from a crate: adds `serde = "1.0.219"` to its Cargo.toml
yarn up serde              # upgrades it, in every crate
yarn workspaces list -e rs # lists the crates
cargo build                # builds with what Yarn installed
```

The crates depend on each other through their `path` dependencies, which Yarn follows like the dependencies between workspaces (`yarn workspaces foreach --recursive`, `yarn workspaces focus`, ...). A package can't depend on a crate, nor the other way around.

## Differences from Cargo

- The crates come from crates.io (or the sparse index set by `cargoRegistryServer`) and from git repositories; other registries aren't supported yet.
- The git repositories have to be [approved](/protocol/cargo#git-repositories) by the project, and their crates can't use the files that are outside of their folder.
- `[patch]` and `[replace]` aren't supported yet.
- The `path` dependencies of a crate must be crates of the same island.
- A project has a single Cargo workspace, at its root, and a single Cargo island.
