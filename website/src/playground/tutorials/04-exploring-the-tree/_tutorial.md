Direct dependencies in `package.json` are only the tip of the iceberg—each package brings its own transitive dependencies along.

## Install the project

[package.json](file:package.json) lists just one dependency, `express`, yet dozens of packages get installed:

```sh
yarn install
```

Open [yarn.lock](file:yarn.lock) to see the full set. When one of those transitive packages shows up in a security advisory or bug report, the first question is usually *"why is this in my project?"*

## Ask why a package is installed

`yarn why` answers that by showing every package that depends on it:

```sh
yarn why debug
```

Several packages depend on `debug`, yet they all share the same resolved copy.

## Follow the full dependency chain

Add `--recursive` to trace the full path from your project down to a deeply nested package:

```sh
yarn why ms --recursive
```

## Inspect what a package depends on

`yarn info` goes in the opposite direction, showing a package's version and its own dependencies:

```sh
yarn info express
```

## Keep the tree tidy

Over time, ranges added at different points can resolve to multiple versions of the same package even when one version satisfies them all. `yarn dedupe` merges duplicates; `--check` reports whether anything can be deduplicated without modifying the lockfile, which is useful on CI.

```sh
yarn dedupe --check
```
