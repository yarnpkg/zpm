You've reached the end of the tutorials — this last project is yours to experiment with.

A few things to try:

- `yarn add` your favorite packages, and inspect them with `yarn why` and `yarn info`.
- Compare the linkers on a larger project: `yarn config set nodeLinker node-modules`.
- Turn the project into a monorepo by adding a `workspaces` field to [package.json](file:package.json).
- Add Node.js with `yarn add --dev @yarnpkg/node@builtin:^{{NODE_MAJOR}}`, and run what you installed.
- Browse the settings Yarn supports with `yarn config`, and its commands with `yarn --help`.

## Good to know

- From the terminal, `code <file>` opens a file in the editor, creating it if needed.
- The sandbox is reset when the page is reloaded; nothing is kept between visits besides which tutorials you completed.
- It can reach the npm registry, but not the rest of the internet: packages that download something else while installing won't work.

Ready to use Yarn for real? The [installation guide](/getting-started) takes a minute to follow.
