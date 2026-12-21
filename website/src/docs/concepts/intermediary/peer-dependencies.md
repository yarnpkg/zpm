---
category: concepts
slug: concepts/peer-dependencies
title: Peer dependencies
description: A primer on peer dependencies, when to use them, and how to manage them.
sidebar:
  order: 3
---

Peer dependencies are often a feared tool due to subtle differences in how different package managers treat them. But they're also a powerful tool that addresses a very common problem: singleton packages. How to use them effectively is what we'll cover in this article.

## The dependency contract

Package managers turn the packages contained in your project into a dependency graph that's then turned into disk artifacts. The way the graph is constructed depends on the dependencies you declare. To make this process deterministic, package managers define a set of rules that govern how dependencies are connected to one another. We call these rules the dependency contract.

The most simple contract is the one enforced by dependencies listed in the `dependencies` field. Through this field the package informs the package manager that for the install to be valid, the package must be able to require the provided package and obtain in response a version that satisfies the semver range they requested (or the exact package they reference, in the case of [special protocols](/concepts/protocols)). That's it. Package managers are free to choose any way they want to satisfy it, as long as this cardinal rule is respected.

In particular, you'll note this requirement doesn't mention anything about other projects in the dependency graph. Since it's not part of the contract, package managers are under no obligation to ensure that the versions provided to the same dependencies from different packages are the same. This freedom isn't accidental - it's part of what allows package managers to compute efficient hoisting layouts.

## Peer dependencies

Regular dependencies work well when you don't care whether two packages share the same copy of a library. Sometimes, though, you do care:

- You're writing a dev server with integrations for optional packages. You don't want to install all of them by default, only import them when the user has them.

- You're writing a library (`my-react-component`) built on top of a core library (`react`), and you need the exact same instance as the host application so shared state (like React context or hooks) works.

- Your public API exposes types from another package (`@types/node` or `@types/react`) whose definitions differ across major versions.

In those cases `dependencies` isn't enough, because it only guarantees *a* matching version—not necessarily the *same* instance the host uses. That's what `peerDependencies` are for.

Peer dependencies look similar to regular dependencies, but behave very differently. They only accept semver ranges (plus `workspace:` and `catalog:`), because the package manager never installs them for you—it wires your package to the version provided by its *parent package*.

Put formally, the peer dependency contract says: *"If the install is valid, a package declaring a peer dependency is guaranteed to receive the exact same instance of that dependency as its parent in the dependency graph."*

In short: instead of installing the dependency yourself, you let the package that consumes you provide it. The consumer controls the version (validated against your semver range), and you share the same instance as every sibling package declaring the same peer dependency.
