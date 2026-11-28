Welcome! This playground is a small Linux machine running entirely in this browser tab, with Yarn {{YARN_VERSION}} installed. Feel free to experiment: nothing here can break anything, and the reset button at the bottom of the activity bar puts a tutorial back in its initial state.

A quick tour before we start:

- The **terminal** is a regular shell, opened in the project folder. Commands can be typed there, or started from their *Run* button.
- The **file tree** lists the files of the project. Opening one brings up the **editor**, with the terminal moving underneath; the *Terminal* tab gives it the whole space back.

## Install the project

The project declares a single dependency in [package.json](file:package.json). Let's install it:

```sh
yarn install
```

Since installing is what you'll do most often, plain `yarn` does the same thing.

## What just happened?

Two files are worth a look:

- [yarn.lock](file:yarn.lock), empty until now, records the exact version picked for every package. Commit it along with your code and every install will give the same result, on any machine.
- [.pnp.cjs](file:.pnp.cjs) is the *Plug'n'Play* map: one file telling Node.js where to find each package.

Just as interesting is what's missing: there is no `node_modules` folder. By default Yarn keeps packages as archives in a cache shared by all your projects, and lets Node.js load them straight from there. A later tutorial shows how to get a `node_modules` folder when you need one.

## What to commit

Like every project in this playground, this one is a git repository, set up the way `yarn init` does it. Ask git what the install changed:

```sh
git status --short
```

The lockfile was modified, and the Plug'n'Play files are new. All of them are meant to be committed: with the map in the repository, a fresh clone knows where its packages are before anything is installed.

What git ignores shows dimmed in the file tree, like the `.yarn` folder here: it holds data that's specific to this machine.
