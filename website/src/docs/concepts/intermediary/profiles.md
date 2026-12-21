---
category: concepts
slug: concepts/profiles
title: Workspace profiles
description: Reuse configuration between your workspaces
sidebar:
  order: 4
---

When working with monorepos, you often find yourself repeating the same dev dependencies across multiple workspaces. Maybe all your TypeScript packages need `@types/node`, or all your React packages need `@testing-library/react`. Instead of duplicating these dependencies in every `package.json`, workspace profiles let you define reusable sets of dev dependencies that can be shared across workspaces.

## Defining profiles

Profiles are defined in your `.yarnrc.yml` file under the `workspaceProfiles` key. Each profile can contain dev dependencies and can extend other profiles:

```yaml
workspaceProfiles:
  typescript:
    devDependencies:
      "@types/node": "^20.0.0"
      "typescript": "^5.0.0"

  react:
    devDependencies:
      "@testing-library/react": "^14.0.0"
      "react": "^18.0.0"

  fullstack:
    extends:
      - typescript
      - react
    devDependencies:
      "eslint": "^8.0.0"
```

## Using profiles

To apply a profile to a workspace, add an `extends` field to its `package.json`:

```json
{
  "name": "my-package",
  "extends": ["typescript"]
}
```

You can extend multiple profiles, and they will all be merged together. The `default` profile is always automatically included, even if you don't specify it explicitly.

## Profile inheritance

Profiles can extend other profiles, allowing you to build up complex configurations from simpler building blocks. When a profile extends another, all of its dev dependencies are inherited.

## Precedence

When the same dependency is defined in several places, the most specific definition wins:

1. The workspace's own `devDependencies`.

2. Profiles listed directly in the workspace's `extends` field. If two listed profiles define the same dependency, the later one wins.

3. Profiles inherited transitively through `extends` chains. A profile always overrides the profiles it extends, and an inherited profile never overrides one the workspace lists directly. Between two profiles at the same depth, the one listed later wins (along with its ancestors).

4. The `default` profile and anything it extends. It only fills in dependencies that nothing else defines, even if named in an `extends` list.

For example, with this configuration:

```yaml
workspaceProfiles:
  default:
    devDependencies:
      "eslint": "^9.0.0"
      "prettier": "^3.6.0"

  legacy-lint:
    devDependencies:
      "eslint": "^8.57.0"
```

A workspace with `"extends": ["legacy-lint"]` gets ESLint 8 and Prettier 3, while every other workspace gets ESLint 9 and Prettier 3. A workspace listing `eslint` in its own `devDependencies` uses that range regardless of any profile.

## Upgrading profile dependencies

`yarn up` updates matching entries inside `workspaceProfiles` in `.yarnrc.yml` right alongside matching entries in workspace `package.json` files, preserving any `patch:` or alias wrapper:

```bash
# Updates `typescript` in every profile and workspace that declares it
yarn up typescript
```

## Limitations

- Profiles only apply to dev dependencies. Regular dependencies must still be declared in each workspace's `package.json`.

- If a workspace already declares a dev dependency in its `package.json`, profiles won't override it. This ensures that workspace-specific requirements always take precedence over shared profiles.
