None of the tutorials ran any JavaScript so far, and for a good reason: this sandbox doesn't have Node.js. See for yourself by starting the project:

```sh fails
yarn start
```

On a real machine, the situation is usually the opposite: Node.js is there, but not necessarily the release the project was written for. Version managers such as nvm help, as long as everyone remembers to use them.

## Node.js as a dependency

Yarn's take is that the runtime is a dependency like any other. It's declared with the `builtin:` protocol:

```sh
yarn add --dev @yarnpkg/node@builtin:^{{NODE_MAJOR}}
```

Node.js weighs over a hundred megabytes, so this one takes a few seconds. Once it's done, have a look at what changed:

- [package.json](file:package.json) lists `@yarnpkg/node` among the development dependencies, with the range you asked for.
- [yarn.lock](file:yarn.lock) records the exact release that was picked, {{NODE_VERSION}}. Everyone installing the project gets that one, until someone decides to upgrade it.

## Using it

`yarn node` runs the project's Node.js:

```sh
yarn node --version
```

Scripts get it too, without anything to configure:

```sh
yarn start
```

> Starting Node.js takes a while in here, because the sandbox emulates the processor it runs on. It's instant on a real machine!

No setup step, no version manager, no "which Node.js are you on?": cloning the project and running `yarn install` is all it takes, on a laptop as on CI.

> This playground can only install Node.js {{NODE_VERSION}}; on your machine, any release works. In a monorepo, the dependency is usually declared once for all workspaces — see [Node.js versioning](/concepts/nvm).
