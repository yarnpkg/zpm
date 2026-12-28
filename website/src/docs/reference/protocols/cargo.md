---
category: protocols
slug: protocol/cargo
title: Cargo Protocol
description: How the dependencies of Rust crates work in Yarn.
---

The `cargo:` protocol fetches crates from crates.io, or from git repositories. The crates of a project declare their dependencies in their `Cargo.toml`, as usual; Yarn reads them as `cargo:` ranges, which is how they're stored in the lockfile:

| `Cargo.toml` | Range |
| --- | --- |
| `serde = "1"` | `cargo:^1` |
| `serde = { version = "1", features = ["derive"] }` | `cargo:^1#features=derive` |
| `tokio = { version = "1", default-features = false }` | `cargo:^1#default-features=false` |
| `json = { package = "serde_json", version = "1" }` | `cargo:serde_json@^1` |
| `foo = { git = "https://example.org/foo.git", branch = "next" }` | `cargo:*#git=https://example.org/foo.git&branch=next` |

The requirements follow [Cargo's syntax](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html): a bare version is a caret requirement. Only the crates can depend on crates; the other workspaces and packages can't.

See [Migrating from Cargo](/getting-started/migrating-from-cargo) to install the crates of a Cargo workspace with Yarn.

## Resolution

The crates are resolved by islands using the `cargo` linker, the way Cargo would:

- a crate can be in several versions, one per compatibility line (`0.8`, `0.9`, `1`, ...), and each dependency gets the one of its requirement;
- the features of a crate are the ones all its dependents enable, which decide its optional dependencies;
- the crates that can't be used with the `rust-version` of the crates of the project are avoided, when their resolver honors it (the `3` one, the default of the 2024 edition).

```yaml
unstableIslands:
  rust:
    workspaces: ["*"]
    linker: cargo
```

An island only takes the workspaces of the ecosystem its linker installs, so `*` makes all the crates the workspaces of a Cargo island. A project has a single Cargo island.

## Git repositories

The crates of a git repository are found by their name, wherever they are in the repository. The `branch`, `tag`, and `rev` keys work as they do with Cargo:

```toml
[dependencies]
foo = { git = "https://github.com/example/foo.git" }
bar = { git = "https://github.com/example/bar.git", tag = "v1.2.0" }
```

They can also be added from the command line, with the same URLs as for the [other git dependencies](/protocol/git):

```sh
yarn add foo@https://github.com/example/foo.git
yarn add bar@https://github.com/example/bar.git#tag=v1.2.0
```

As for any git dependency, the project must approve the repositories (and their submodules) first:

```yaml
approvedSources:
  - "https://github.com/example/*"
```

The lockfile records the commit, which all the crates coming from the same branch or tag of a repository share. `yarn up foo` moves them to the current one.

Each crate is installed on its own: what its manifest inherits from the workspace of the repository is copied into it, but the files that are outside of its folder aren't available. Symlinks to them are fine.

## Registry

`cargoRegistryServer` is the sparse index the crates are read from (crates.io's by default; Cargo's `sparse+` prefix is optional). `cargoMinimalAgeGate` ignores the versions published more recently than the given duration, and can be overridden per crate through `packageRules`:

```yaml
cargoMinimalAgeGate: 2d

packageRules:
  - ecosystemFilter: cargo
    packageFilter: "mycompany-*"
    cargoMinimalAgeGate: 0s
```
