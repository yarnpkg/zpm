You've reached the end of the tutorials—this last project is an open sandbox for you to experiment in.

A few things to try:

- Run `yarn add` with your favorite packages, then inspect the tree with `yarn why` and `yarn info`.
- Compare linkers on a larger project with `yarn config set nodeLinker node-modules`.
- Turn the project into a monorepo by adding a `workspaces` field to [package.json](file:package.json).
- Run JavaScript via `yarn node` (powered by [.node-version](file:.node-version)), or pin a different major version in a workspace with `yarn add --dev @yarnpkg/node@^22`.
- Explore Yarn's settings with `yarn config` and its commands with `yarn --help`.

### Good to know

- From the terminal, `code <file>` opens a file in the editor, creating it if needed.
- Reloading the page resets the sandbox; only your completed tutorial progress is saved locally.
- The sandbox can reach the npm registry and Node.js downloads, but not the rest of the internet—packages that download arbitrary URLs during install won't work.

Ready to use Yarn on your own machine? The [installation guide](/getting-started) takes a minute.
