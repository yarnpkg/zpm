A project's direct dependencies are only the tip of the iceberg: each of them brings its own.

## Install the project

[package.json](file:package.json) lists a single package here, but see how many get installed.

```sh
yarn install
```

Open [yarn.lock](file:yarn.lock) to see them all. When one of them shows up in a security advisory or a bug report, the first question is usually *"why do I have this?"*.

## Ask why a package is here

`yarn why` answers that question by listing everything that depends on a package.

```sh
yarn why debug
```

Five different packages depend on `debug`, yet they all share the same copy.

## Follow the whole path

With `--recursive`, Yarn prints the whole path from your project down to the package.

```sh
yarn why ms --recursive
```

## See what a package needs

`yarn info` goes the other way around, and details a package of the project and its dependencies.

```sh
yarn info express
```

## Keep the tree tidy

As projects grow, ranges added at different times can end up resolved to different versions even though a single one would satisfy them all. `yarn dedupe` merges them; its `--check` flag only reports whether there's anything to do, which is handy on CI.

```sh
yarn dedupe --check
```
