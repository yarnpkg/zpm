---
category: protocols
slug: protocol/cargo
title: Cargo Protocol
description: How the dependencies of Rust crates work in Yarn.
---

The `cargo:` protocol fetches crates from crates.io and from git repositories. The crates of a project declare their dependencies in their `Cargo.toml`, as usual; Yarn reads them as `cargo:` ranges, which is how they're stored in the lockfile:

| `Cargo.toml` | Range |
| --- | --- |
| `serde = "1"` | `cargo:^1` |
| `serde = { version = "1", features = ["derive"] }` | `cargo:^1#features=derive` |
| `tokio = { version = "1", default-features = false }` | `cargo:^1#default-features=false` |
| `json = { package = "serde_json", version = "1" }` | `cargo:serde_json@^1` |
| `foo = { git = "https://example.org/foo" }` | `cargo:git+https://example.org/foo` |
| `foo = { git = "https://example.org/foo", branch = "next", version = "1" }` | `cargo:git+https://example.org/foo?branch=next#version=^1` |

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

The `git` dependencies can use a `branch`, a `tag`, or a `rev`, as with Cargo; without any they use the default branch. The crate is looked for by name in the whole repository, whatever folder it's in, and what it inherits from its workspace is applied.

The lockfile stores the commit. All the crates of a repository that are asked for the same way come from the same one, so `yarn up -R` on one of them upgrades them all (with `-e rs` from the root of the project, which is a package). The crates a crate has by `path` are from the same repository too.

They can be added from the command line, with the same URLs as for the [other git dependencies](/protocol/git). The crate must be named, as a repository can have several:

```sh
yarn add foo@https://github.com/mycompany/foo.git
yarn add bar@https://github.com/mycompany/bar.git#tag=v1.2.0
```

As for any other git dependency, the repository must be one of the [`approvedSources`](/configuration/yarnrc#field-approvedsources). So must its submodules, which are fetched along with it:

```yaml
approvedSources:
  - https://github.com/mycompany/*
```

A crate only gets the files of its own folder, like with `cargo vendor`, so its build can't read the other ones of the repository. The files that the repository leaves out of its archives (the `export-ignore` ones of its `.gitattributes`) aren't there either.

## Registry

`cargoRegistryServer` is the sparse index the crates are read from (crates.io's by default; Cargo's `sparse+` prefix is optional). `cargoMinimalAgeGate` ignores the versions published more recently than the given duration, and can be overridden per crate through `packageRules`:

```yaml
cargoMinimalAgeGate: 2d

packageRules:
  - ecosystemFilter: cargo
    packageFilter: "mycompany-*"
    cargoMinimalAgeGate: 0s
```
