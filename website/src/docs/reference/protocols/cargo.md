---
category: protocols
slug: protocol/cargo
title: Cargo Protocol
description: How the dependencies of Rust crates work in Yarn.
---

The `cargo:` protocol fetches crates from crates.io. The crates of a project declare their dependencies in their `Cargo.toml`, as usual; Yarn reads them as `cargo:` ranges, which is how they're stored in the lockfile:

| `Cargo.toml` | Range |
| --- | --- |
| `serde = "1"` | `cargo:^1` |
| `serde = { version = "1", features = ["derive"] }` | `cargo:^1#features=derive` |
| `tokio = { version = "1", default-features = false }` | `cargo:^1#default-features=false` |
| `json = { package = "serde_json", version = "1" }` | `cargo:serde_json@^1` |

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

## Registry

`cargoRegistryServer` is the sparse index the crates are read from (crates.io's by default; Cargo's `sparse+` prefix is optional). `cargoMinimalAgeGate` ignores the versions published more recently than the given duration, and can be overridden per crate through `packageRules`:

```yaml
cargoMinimalAgeGate: 2d

packageRules:
  - ecosystemFilter: cargo
    packageFilter: "mycompany-*"
    cargoMinimalAgeGate: 0s
```
