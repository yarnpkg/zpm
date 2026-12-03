---
category: protocols
slug: protocol/exec
title: Exec Protocol
description: How exec dependencies work in Yarn.
---

The `exec:` protocol runs a Node.js script in a temporary directory at fetch time. The script populates a build directory provided in its environment, and Yarn packs the result into the package cache.

```sh
yarn add my-pkg@exec:./package-builder.js
```

:::caution
Only workspaces may depend on `exec:` packages. Because the generator runs arbitrary code during install, it follows the same safety rules as build scripts: it won't execute while [`enableScripts`](/configuration/yarnrc#field-enablescripts) is disabled unless explicitly allowed through [`dependenciesMeta[].built`](/configuration/manifest#field-dependenciesmeta).
:::

## When to use `exec:`

Standard fetchers download prebuilt packages from registries or pack git repositories via their `prepare`/`prepack` scripts. That falls short when you need custom build steps—cloning a specific branch, entering a subdirectory, generating code on the fly, or assembling platform-specific artifacts.

`exec:` lets you script package generation yourself without maintaining a separate registry or fork.

## Generator scripts and `require`

Because generators run at fetch time (before dependencies are linked to disk), they cannot import project dependencies or rely on the Plug'n'Play loader. Relative CommonJS `require` calls work normally; if a generator needs third-party packages, bundle it into a single file beforehand with a tool like esbuild, Rollup, or Webpack.

Node.js built-in modules (`fs`, `path`, `child_process`, etc.) are exposed as globals inside the generator—much like in the Node.js REPL—so you can use them without calling `require`.

## Runtime environment

Yarn injects a global `execEnv` object to tell your script where to work:

| Property   | Type     | Description                                                                                                                               |
| ---------- | -------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| `tempDir`  | `string` | Absolute path to an empty temporary directory your script can use for scratch work. Created automatically before the script runs.         |
| `buildDir` | `string` | Absolute path to an empty directory where your script should write the final package files. Created automatically before the script runs. |
| `locator`  | `string` | Stringified [locator](/appendix/lexicon#locator) identifying the generator package.                                                       |

Anything left in `execEnv.buildDir` when the script exits is archived and stored in Yarn's cache as the resolved package.

## Examples

Generate a minimal package:

```js
fs.writeFileSync(
  path.join(execEnv.buildDir, `package.json`),
  JSON.stringify({
    name: `hello-world`,
    version: `1.0.0`,
  }),
);

fs.writeFileSync(
  path.join(execEnv.buildDir, `index.js`),
  `module.exports = 'hello world!';\n`,
);
```

Clone a monorepo and pack one workspace from it:

```js
const pathToRepo = path.join(execEnv.tempDir, `repo`);
const pathToArchive = path.join(execEnv.tempDir, `archive.tgz`);
const pathToSubpackage = path.join(pathToRepo, `packages/foobar`);

// Clone the repository
child_process.execFileSync(`git`, [
  `clone`,
  `git@github.com:foo/bar`,
  pathToRepo,
]);

// Install dependencies
child_process.execFileSync(`yarn`, [`install`], {cwd: pathToRepo});

// Pack the target workspace
child_process.execFileSync(`yarn`, [`pack`, `--out`, pathToArchive], {
  cwd: pathToSubpackage,
});

// Extract the packed files into buildDir
child_process.execFileSync(`tar`, [
  `-x`,
  `-z`,
  `--strip-components=1`,
  `-f`,
  pathToArchive,
  `-C`,
  execEnv.buildDir,
]);
```
