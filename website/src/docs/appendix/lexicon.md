---
category: appendix
slug: appendix/lexicon
title: Lexicon
description: Definitions of common terms used throughout the Yarn documentation.
sidebar:
  order: 6
---

### Build Scripts

Tasks executed right after packages are installed—typically the `postinstall` script in a package's `package.json`.

Build scripts should be reserved for native dependencies; pure JavaScript packages rarely need them. They carry security and performance costs (and are disabled by default in Yarn 6), so weigh carefully whether you actually need one.

See also: [Lifecycle Scripts](/appendix/lifecycle-scripts)

### Dependency

A relationship between two packages declared in the `dependencies` field of `package.json`.

When package A declares a dependency on B, Yarn guarantees that A can import a version of B satisfying its declared range. Regular dependencies do not guarantee that A receives the same version of B as other packages in the project.

See also: [Development Dependency](#development-dependency), [Peer Dependency](#peer-dependency)

### Descriptor

A combination of a package name (for example `lodash`) and a [range](#range) (for example `^4.17.21`). A descriptor identifies a set of candidate versions rather than a single resolved package.

### Development Dependency

A dependency listed in `devDependencies`. Development dependencies are only installed for local [workspaces](#workspace)—packages fetched from remote registries or referenced via `portal:` don't have their `devDependencies` installed.

See also: [Dependency](#dependency), [Peer Dependency](#peer-dependency)

### Fetcher

The component responsible for downloading or generating the package archive for a [locator](#locator)—for example, fetching a tarball from the npm registry, cloning a git repository, or running an `exec:` generator.

See also: [General Design](/contributing/design)

### Hoisting

Transforming a nested `node_modules` tree by lifting shared dependencies to higher directories to reduce duplication. Because hoisting relies on heuristics and filesystem structure, no layout guarantees exist beyond each package being able to resolve its declared [manifest](#manifest) dependencies.

Hoisting also allows packages to accidentally import undeclared dependencies ("ghost dependencies"). Yarn's [Plug'n'Play](#plugnplay) linker replaces hoisting with an explicit dependency map.

### Linker

The component that takes a resolved dependency tree and package data and writes the artifacts needed by the runtime (for example, `.pnp.cjs` for Plug'n'Play, a symlinked virtual store for `pnpm`, a `node_modules` tree for `node-modules`, or a `.venv` for Python islands).

See also: [Node.js linkers](/concepts/node-linkers), [General Design](/contributing/design)

### Local Cache

An optional project-local copy of every package archive stored in `.yarn/cache` (enabled by setting `enableGlobalCache: false`). Committing `.yarn/cache` lets installs run offline without hitting a registry, and when paired with Plug'n'Play enables [zero-installs](/concepts/zero-installs).

See also: [Zero Installs](/concepts/zero-installs)

### Locator

A combination of a package name (for example `lodash`) and a [reference](#reference) (for example `npm:4.17.21`). Unlike a [descriptor](#descriptor), a locator uniquely identifies one resolved package.

### Manifest

The file defining a package's metadata—name, version, scripts, and dependencies. In JavaScript projects, this is `package.json`.

### Monorepo

A repository containing multiple packages that live and evolve together. [Babel](https://github.com/babel/babel/tree/main/packages), [Jest](https://github.com/jestjs/jest/tree/main/packages), and [Yarn itself](https://github.com/yarnpkg/zpm/tree/main/packages) are examples of monorepos with dozens of interdependent packages.

Yarn supports monorepos natively through [workspaces](/concepts/workspaces), letting local packages depend on one another and share a single lockfile and install.

See also: [Workspaces](/concepts/workspaces), [Workspace](#workspace)

### Package

A node in the dependency graph—typically a directory containing source code and a `package.json` manifest at its root.

### Peer Dependency

A dependency listed in `peerDependencies`. Unlike a regular dependency, Yarn does not install a peer dependency on the package's behalf; instead, the package's ancestor in the dependency graph must provide a compatible version. In return, the package is guaranteed to receive the exact same instance as its ancestor—essential for plugins, React hooks, and `instanceof` checks.

See also: [Peer dependencies](/concepts/peer-dependencies), [Singleton Package](#singleton-package)

### Peer-Dependent Package

A package that declares one or more [peer dependencies](#peer-dependency).

See also: [Virtual Package](#virtual-package)

### Plug'n'Play

Yarn's default Node.js installation strategy. Instead of writing a `node_modules` directory, Plug'n'Play generates a `.pnp.cjs` loader file that maps each package directly to its archive in the cache and enforces declared dependency boundaries at runtime.

See also: [Yarn Plug'n'Play](/concepts/pnp)

### PnP

Short for [Plug'n'Play](#plugnplay).

### Portal

A dependency using the [`portal:`](/protocol/portal) protocol, pointing to a local package directory on disk. Unlike [`link:`](/protocol/link) (which treats the target as an opaque folder), a portal also resolves the target package's own dependencies and peer dependencies.

### Project

The full set of [workspaces](#workspace) and [worktrees](#worktree) sharing a root `package.json` and dependency tree.

See also: [Workspaces](/concepts/workspaces)

### Range

A string that, combined with a package name, selects candidate versions of a package (typically a semver range, or a [protocol](/concepts/protocols)-prefixed string such as `workspace:^` or `patch:...`).

See also: [Dependency protocols](/concepts/protocols)

### Reference

A string that, combined with a package name, pins a single resolved version of a package (for example `npm:4.17.21`).

See also: [Dependency protocols](/concepts/protocols)

### Resolver

The component that turns [descriptors](#descriptor) into [locators](#locator) and retrieves package metadata (for example, querying the npm or PyPI registry to find the highest version matching a range).

See also: [General Design](/contributing/design)

### Scope

A namespace prefix (such as `@yarnpkg` in `@yarnpkg/node`) inherited from the npm registry, grouping packages published by the same organization or project.

### Singleton Package

A package instantiated only once across a dependency graph. While not a separate package type, singleton behavior is achieved with [peer dependencies](#peer-dependency): because every package in a chain receives the same instance provided by its ancestor, sharing a peer dependency up to the workspace ensures a single runtime instance.

See also: [Peer Dependency](#peer-dependency)

### Transitive Dependency

A dependency of a package you depend on, rather than one listed directly in your own manifest.

### Unplugged Package

Under Plug'n'Play, most packages stay inside read-only zip archives in the cache. When a package must exist as normal files on disk—for instance, because it runs a build script or contains native addons—Yarn unpacks it into its own directory under `.yarn/unplugged`.

Packages are unplugged when:

- `dependenciesMeta[].unplugged` is set to `true`
- the package sets `preferUnplugged: true` in its manifest
- the package has build scripts that run
- the package contains native binaries

### Virtual Package

Because a [peer-dependent package](#peer-dependent-package) can be instantiated with different sets of peer dependencies in different parts of the graph, Yarn creates a distinct *virtual package* for each unique peer combination. Each virtual instance gets a unique virtual path (`.yarn/__virtual__/...`) so Node.js loads separate module instances while still reading from the same underlying archive on disk, without creating symlinks.

See also: [Virtual packages](/concepts/virtual-packages)

### Workspace

A local package inside a [project](#project) declared through the `workspaces` field (plus the root package itself).

See also: [Workspaces](/concepts/workspaces)

### Worktree

A workspace that declares child workspaces in its `workspaces` field.

See also: [Workspaces](/concepts/workspaces)

### Zero-Install

An opt-in workflow that commits both `.pnp.*` and a [local cache](#local-cache) (`.yarn/cache`) to version control so fresh clones work without running `yarn install`.

See also: [Zero Installs](/concepts/zero-installs)
