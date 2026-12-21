---
category: protocols
slug: protocol/portal
title: Portal Protocol
description: How portal dependencies work in Yarn.
---

The `portal:` protocol is similar to [`link:`](/protocol/link) (it references a local folder directly without copying files), except the target must be a valid [package](/appendix/lexicon#package). Both relative and absolute local paths are accepted.

```sh
yarn add react-dom@portal:./my-react-dom
```

## Portals vs links

Links assume the target directory may not exist until after install finishes, so Yarn cannot read a `package.json` inside it or resolve its dependencies.

Portals must exist at resolution time (otherwise Yarn reports an error). That lets Yarn read the target's `package.json` and include its dependencies and peer dependencies in the graph—while still referencing the local folder directly instead of copying it like [`file:`](/protocol/file).
