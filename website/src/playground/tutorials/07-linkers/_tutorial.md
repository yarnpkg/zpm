Once Yarn resolves which packages a project needs, it still has to expose them to Node.js. The component responsible for that is the *linker*, and Yarn ships with three.

## Install with Plug'n'Play

The default linker doesn't create a `node_modules` folder at all:

```sh
yarn install
```

All it generates is [.pnp.cjs](file:.pnp.cjs), which maps every package directly to its archive in Yarn's cache and records which dependencies each package is allowed to import. Skipping `node_modules` makes installs fast, and enforcing declared dependencies catches missing entries immediately instead of in production.

## Switch to `node_modules`

Some tools still assume packages live inside a `node_modules` directory. You can switch linkers in the project configuration:

```sh
yarn config set nodeLinker node-modules
```

That created [.yarnrc.yml](file:.yarnrc.yml), which stores project-level Yarn settings. Like `yarn.lock`, commit it to your repository.

## Install again

The new linker takes effect on the next install:

```sh
yarn install
```

`.pnp.cjs` is gone and a `node_modules` folder took its place—unfold it in the file tree to inspect the packages. It appears dimmed because git ignores it: just like `.pnp.cjs`, it's generated from the lockfile on each machine rather than committed.

> Yarn also includes a `pnpm` linker, which builds `node_modules` out of symlinks and hard links to a shared global store. See [Node.js linkers](/concepts/node-linkers) for a full comparison.
