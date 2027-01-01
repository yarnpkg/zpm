---
category: contributing
slug: contributing/building
title: Building & testing
description: How to build Yarn from source and run its tests.
sidebar:
  order: 1
---

## Installing dependencies

| Software | How to install |
| --- | --- |
| Yarn | [Installation guide](/getting-started) |
| Rust / Rustup | https://rust-lang.org/tools/install |

## Building Yarn

Clone the repository and enter it:

```bash
git clone https://github.com/yarnpkg/zpm.git
cd zpm
```

Install the dependencies, including those of the Rust crates:

```bash
yarn install
```

Build the release binaries:

```bash
cargo build --release -p zpm-switch -p zpm
```

We build in release mode even during development, because debug builds of Yarn are significantly slower when running the test suite.

To make Yarn Switch use your locally built binary inside this repository, link it:

```bash
yarn switch link target/release/yarn-bin
```

If you also plan to run the benchmark scripts (`scripts/bench-run.sh`), create a `local` symlink pointing to the release output directory:

```bash
ln -s target/release local
```

## Testing Yarn

Run the Rust unit tests with Cargo:

```bash
cargo test
```

The CLI integration tests run against the compiled release binary. From the repository root:

```bash
cargo build -r && yarn test:integration <jest options>
```

For example, to run only the install command tests:

```bash
yarn test:integration commands/install.test.ts
```

Ecosystem end-to-end tests are shell scripts under `tests/e2e`. Run them by name, without the `.sh` suffix:

```bash
yarn e2e <e2e test name>
```
