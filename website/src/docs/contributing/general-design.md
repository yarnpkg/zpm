---
category: contributing
slug: contributing/design
title: General design
description: Overview of the design decisions made in Yarn.
sidebar:
  order: 3
---

The ZPM codebase shares a similar high-level design with the Berry codebase. Installs work as follows:

1. We start with a queue containing a set of root descriptors. Typically that will be the descriptors for the workspaces in the project.

2. For each descriptor, we pass it down to the `resolve_descriptor` function, which will select the proper resolver function for the given range. This resolver function will then return us a resolution object.

3. Each resolution we receive triggers two events:

    - First, we enqueue new descriptors into our queue for each dependency listed in the resolution.

    - Second, we forward the resolution's locator to the [`fetch_locator`](https://github.com/yarnpkg/zpm/blob/main/packages/zpm/src/fetchers/mod.rs) function. It will select the proper fetch function for the given reference, which will then pull the package data (either as a cache reference, or local path reference).

4. Once all descriptors are resolved and locators fetched (and peer dependencies expanded into virtual packages), Yarn enters the link phase by calling [`link_project`](https://github.com/yarnpkg/zpm/blob/main/packages/zpm/src/linker/mod.rs). What happens there depends on the configured [linker](/concepts/node-linkers) (plus any resolution islands, such as Python `venv` islands), yielding two things:

    - A map of on-disk locations for each package in the dependency graph. For the Yarn PnP and pnpm linkers there is one location per (virtual) locator, whereas the `node-modules` linker may place multiple copies to satisfy hoisting.

    - A list of build requests—instructions for running build scripts on packages laid out on disk—with dependency edges between them.

5. Finally, the core executes those build requests in parallel while respecting their dependency order.
