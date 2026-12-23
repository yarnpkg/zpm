---
category: protocols
slug: protocol/npm
title: Npm Protocol
description: How npm dependencies work in Yarn.
---

The `npm:` protocol fetches packages from the configured npm registry ([`npmRegistryServer`](/configuration/yarnrc#field-npmregistryserver), or a scope-specific registry via [`npmScopes`](/configuration/yarnrc#field-npmscopes)). It is the default protocol whenever a dependency range has no protocol prefix, except in the Python workspaces, where the default is [`pypi:`](/protocol/pypi).

```sh
yarn add react@^19.0.0
```

You can also use `npm:` explicitly to install a package under an alias (for example, to keep two major versions side by side):

```json
{
  "dependencies": {
    "react-18": "npm:react@^18.0.0",
    "react": "^19.0.0"
  }
}
```
