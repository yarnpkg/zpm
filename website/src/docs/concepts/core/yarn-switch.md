---
category: concepts
slug: concepts/switch
title: Yarn Switch
description: A description of Yarn Switch, the official way to manage Yarn binaries across projects.
sidebar:
  order: 10
---

Yarn manages your dependency versions, but what about the Yarn version? That's the role of Yarn Switch.

Distributed as a lightweight binary alongside each Yarn release, Yarn Switch stands in for the `yarn` executable and makes sure everyone on your team runs the exact Yarn version configured for the active project.

Here is what happens when you run a Yarn command:

1. Yarn Switch (`~/.yarn/switch/bin/yarn`) gets called.
2. It finds the nearest `package.json` file containing a `packageManager` field or a named `devEngines.packageManager` entry, stopping at a Yarn lockfile if it finds one first.
3. It checks whether the project is configured for Yarn, and returns an error otherwise:
   - The Yarn version must be declared in the `packageManager` field (for example `"packageManager": "yarn@6.0.0"`, as written by `yarn set version`).
   - `devEngines.packageManager` is only recognized as a way for other package managers to claim a project: if it lists another package manager, Yarn Switch refuses to run.
   - Listing Yarn in `devEngines.packageManager` (as a single entry or as part of an array, with or without a `packageManager` field) isn't supported and is reported as an error; remove that entry and use the `packageManager` field instead.

   These checks apply even when a local or migration link is active, regardless of `onFail`. Only an explicit `yarn switch <selector> ...` invocation bypasses them.
4. It checks whether the requested version is cached locally, downloading it if needed.
5. It executes the cached binary, forwarding all CLI arguments.

:::note
Yarn Switch plays a role similar to [Corepack](https://github.com/nodejs/corepack), except it's maintained directly by the Yarn team and built specifically for Yarn.

With the Node.js TSC [phasing Corepack out of Node.js](https://github.com/nodejs/TSC/pull/1697#issuecomment-2737093616), we recommend using Yarn Switch instead of Corepack whenever possible.
:::

## Where are the binaries downloaded from?

Yarn Switch downloads the binaries from the official website. Your network administrators may need to allowlist the `repo.yarnpkg.com` domain for the endpoints to be available.

We don't offer proxy settings at the moment, but contributions to this effect are welcome.

## Configuring Yarn Switch for Docker images

As you won't want to rely on our endpoints for your runtime images, you should make sure to populate your images at build time with the Yarn version your project will need to run. You usually will face one of those two scenarios:

### You run your container as root

```docker
RUN curl -s https://repo.yarnpkg.com/install | bash
ENV PATH="/root/.yarn/switch/bin:$PATH"

# The --install flag makes sure your image contains
# the Yarn version used in your local project
RUN yarn switch cache --install
```

### Your runtime user is different from the build user

```docker
RUN curl -s https://repo.yarnpkg.com/install | bash
RUN mv ~/.yarn/switch/bin/yarn /usr/local/bin/yarn

USER node

# The --install flag makes sure your image contains
# the Yarn version used in your local project
RUN yarn switch cache --install
```

## Frequent questions

### How to upgrade to a new Yarn version?

Running `yarn switch up` will make Yarn Switch bump the `packageManager` field in your `package.json` file to the latest available release on the configured release line.

### Are the binaries signed?

The binaries aren't signed at the moment, but we're working on it and hope to have that set up before Yarn 6 reaches a stable release.
