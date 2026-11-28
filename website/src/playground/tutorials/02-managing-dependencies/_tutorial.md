You rarely need to edit the dependencies of [package.json](file:package.json) by hand: Yarn has a command for each change, which updates the manifest, the lockfile and the install in one go. Keep the file open while you go through this tutorial to see it change.

## Add a dependency

`yarn add` looks up the latest release of a package and records a range compatible with it.

```sh
yarn add ms
```

## Add a development dependency

Tools that are only needed while working on the project, such as formatters or test runners, belong to the `devDependencies`. That's what `--dev` (or `-D`) is for.

```sh
yarn add --dev prettier
```

## Upgrade a package

This project depends on an old release of lodash, pinned to an exact version. `yarn up` moves a package to its latest release, in every place where the project uses it.

```sh
yarn up lodash
```

## Remove a package

Finally, this project doesn't need `left-pad` anymore.

```sh
yarn remove left-pad
```

## Review the changes

Four commands later, ask git for everything that changed in the manifest.

```sh
git diff package.json
```

> Editing `package.json` yourself works too: run `yarn install` afterwards and Yarn will bring the lockfile and the install up to date.
