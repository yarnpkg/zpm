Welcome! This playground is a small Linux machine running entirely in this browser tab, with Yarn {{YARN_VERSION}} installed. Feel free to experiment: nothing here can break anything, and the reset button at the bottom of the activity bar puts a tutorial back in its initial state.

A quick tour before we start:

- The **file tree** lists the files of the current project, and the **editor** next to it lets you change them. Changes are saved as you type.
- The **terminal** under them is a regular shell, opened in the project folder. Its tab, left of the opened files, gives it the whole space.

## Install the project

The project declares a single dependency in [package.json](file:package.json). Let's install it — you can type the command in the terminal, or press its *Run* button:

```sh
yarn install
```

Since installing is what you'll do most often, plain `yarn` does the same thing.

## What just happened?

A few files appeared in the explorer. Two of them matter:

- [yarn.lock](file:yarn.lock) records the exact version picked for every package. Commit it along with your code and every install will give the same result, on any machine.
- [.pnp.cjs](file:.pnp.cjs) is the *Plug'n'Play* map: one file telling Node.js where to find each package.

Just as interesting is what's missing: there is no `node_modules` folder. By default Yarn keeps packages as archives in a cache shared by all your projects, and lets Node.js load them straight from there. A later tutorial shows how to get a `node_modules` folder when you need one.
