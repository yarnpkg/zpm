## Install the project

The project declares a single dependency in [package.json](file:package.json). Installing is what you'll do most often, so plain `yarn` does the same thing as this command.

```sh
yarn install
```

Two files are worth a look:

- [yarn.lock](file:yarn.lock), empty until now, records the exact version picked for every package. Commit it along with your code and every install will give the same result, on any machine.
- [.pnp.cjs](file:.pnp.cjs) is the *Plug'n'Play* map: one file telling Node.js where to find each package.

Just as interesting is what's missing: there is no `node_modules` folder. By default Yarn keeps packages as archives in a cache shared by all your projects, and lets Node.js load them straight from there. A later tutorial shows how to get a `node_modules` folder when you need one.

## See what to commit

Like every project in this playground, this one is a git repository, set up the way `yarn init` does it. Ask git what the install changed.

```sh
git status --short
```

Only the lockfile shows up: that's the file to commit. The Plug'n'Play files aren't listed because `yarn init` puts them in [.gitignore](file:.gitignore): they're generated from the lockfile, and point into the cache of the machine that wrote them.

What git ignores shows dimmed in the file tree: the Plug'n'Play files, and the `.yarn` folder, which holds data that's specific to this machine.

> Committing the Plug'n'Play files along with the cache itself, so that a fresh clone works without an install, is known as [zero-installs](/concepts/zero-installs). It's opt-in.
