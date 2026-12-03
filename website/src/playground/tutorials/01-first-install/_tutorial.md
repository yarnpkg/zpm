## Install the project

This project declares a single dependency in [package.json](file:package.json). Since installing is what you'll do most often, plain `yarn` is shorthand for `yarn install`.

```sh
yarn install
```

Two generated files are worth a look:

- [yarn.lock](file:yarn.lock), empty until now, records the exact version resolved for every package (including the Node.js runtime from [.node-version](file:.node-version), covered in a later tutorial). Commit it with your code so every machine gets the same install.
- [.pnp.cjs](file:.pnp.cjs) is the *Plug'n'Play* map: a single file telling Node.js where to find each package.

Notice what's missing: there is no `node_modules` folder. By default, Yarn keeps packages as archives in a cache shared across all your projects and lets Node.js load them directly from there. A later tutorial shows how to use `node_modules` when a tool requires it.

## See what to commit

Like every project in this playground, this repository was initialized by `yarn init`. Check what the install changed in git:

```sh
git status --short
```

Only `yarn.lock` shows up—that's what you commit. The Plug'n'Play files aren't listed because `yarn init` ignores them in [.gitignore](file:.gitignore): they're generated from the lockfile and point into your local machine's cache.

Git-ignored entries appear dimmed in the file tree: the Plug'n'Play files and the `.yarn` folder holding machine-specific state.

> Committing `.pnp.*` alongside a project-local cache so fresh clones work with no install step is called [zero-installs](/concepts/zero-installs). It's opt-in.
