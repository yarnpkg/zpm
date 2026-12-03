---
category: contributing
slug: contributing/commands
title: Writing new commands
description: Learn how to write new commands for Yarn.
sidebar:
  order: 5
---

Yarn uses [Clipanion](https://github.com/arcanis/clipanion-rs)—a Rust port of the CLI framework originally written for Yarn Berry—to declare commands, parse options, and generate help text and website CLI docs.

## Example

Commands live under `packages/zpm/src/commands/`. Each command is a `pub struct` annotated with Clipanion macros:

```rs
use clipanion::cli;
use crate::error::Error;

#[cli::command]
#[cli::path("commit")]
#[cli::category("Miscellaneous commands")]
pub struct Commit {
  #[cli::option("-v,--verbose", default = false)]
  verbose: bool,

  #[cli::option("-m,--message")]
  message: Option<String>,

  files: Vec<String>,
}

impl Commit {
  pub async fn execute(&self) -> Result<(), Error> {
    // ...
    Ok(())
  }
}
```

Once defined, register the command module and add a variant to the `YarnCli` enum in `packages/zpm/src/commands/mod.rs` so the CLI can dispatch to it.

## Typed parameters

Any type implementing `FromStr` can be used as a positional or option parameter—including Yarn's `Ident`, `Descriptor`, `LooseDescriptor`, and `Locator` types:

```rs
#[cli::command]
#[cli::path("add")]
pub struct Add {
  descriptors: Vec<LooseDescriptor>,
}
```

## Documentation

Clipanion reads Rust [doc comments](https://doc.rust-lang.org/rust-by-example/meta/doc.html#doc-comments) on the struct and its fields to generate both `--help` output and the website CLI reference:

```rs
/// Commit changes to the repository.
///
/// This command commits all staged changes to the repository.
#[cli::command]
#[cli::path("commit")]
#[cli::category("Miscellaneous commands")]
pub struct Commit {
  /// Print detailed output.
  #[cli::option("-v,--verbose", default = false)]
  verbose: bool,

  /// Commit message.
  #[cli::option("-m,--message")]
  message: Option<String>,

  /// Files to commit.
  files: Vec<String>,
}
```
