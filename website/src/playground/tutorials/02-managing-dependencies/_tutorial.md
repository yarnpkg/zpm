You rarely need to edit dependencies in [package.json](file:package.json) by hand. Yarn has a command for each change, updating the manifest, the lockfile, and the install in one step. Keep `package.json` open as you go through this tutorial to watch it update.

## Add a dependency

`yarn add` looks up the latest release of a package and adds a compatible range to `dependencies`.

```sh
yarn add ms
```

## Add a development dependency

Tools only needed during development—formatters, linters, test runners—belong in `devDependencies`. Pass `--dev` (or `-D`):

```sh
yarn add --dev prettier
```

## Upgrade a package

This project pins an older release of `lodash` to an exact version. `yarn up` upgrades a package to its latest release everywhere the project declares it.

```sh
yarn up lodash
```

> To review what's outdated before upgrading anything, [`yarn upgrade-interactive`](/cli/upgrade-interactive) lists every dependency of the project along with the newest version its range accepts and its latest release, and lets you pick which ones to upgrade from the terminal.

## Remove a package

Finally, remove `left-pad`, which this project no longer needs.

```sh
yarn remove left-pad
```

## Review the changes

Four commands later, check git to see everything that changed in the manifest:

```sh
git diff package.json
```

> Editing `package.json` by hand works too—run `yarn install` afterwards (or let a lazy install handle it on the next script run) to update the lockfile and install.
