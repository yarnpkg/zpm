Once Yarn knows which packages a project needs, it still has to make them available to Node.js. The component in charge of that is called the *linker*, and Yarn comes with several.

## Install with Plug'n'Play

The default linker writes no package to the project at all.

```sh
yarn install
```

All it generates is [.pnp.cjs](file:.pnp.cjs), which maps every package to its location in Yarn's cache and lists what each one is allowed to import. There's no folder to populate, so installs are fast; and because a package can only import what it declares in its own dependencies, mistakes that would have gone unnoticed until production are caught right away.

## Switch to node_modules

Some tools insist on finding their dependencies in a `node_modules` folder. For those, the linker can be changed in the project's configuration.

```sh
yarn config set nodeLinker node-modules
```

That command created [.yarnrc.yml](file:.yarnrc.yml), the file holding the settings of a project. Like the lockfile, it's meant to be committed.

## Install again

The setting applies from the next install.

```sh
yarn install
```

The Plug'n'Play map is gone, and a `node_modules` folder took its place: unfold it in the file tree to look at the packages. It shows dimmed because git ignores it — unlike the Plug'n'Play map, it's rebuilt on each machine rather than committed.

> A third linker, `pnpm`, builds `node_modules` out of links to a shared store. The [linkers documentation](/concepts/node-linkers) compares them in detail.
