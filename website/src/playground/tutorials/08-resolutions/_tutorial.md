Sooner or later, a security advisory hits a transitive dependency—a package you never listed yourself. A patched release exists, yet your project keeps installing the vulnerable version because an upstream package's `package.json` asks for it. Even when you don't own that manifest, Yarn lets your project override which version gets installed.

In this project, the advisory affects `minimist`, a small CLI argument parser: versions before `1.2.6` are vulnerable, and a backported fix exists in `0.2.4` for older `0.x` consumers.

## Audit the dependency tree

This project is an older CLI tool. [`yarn npm audit`](/cli/npm/audit) checks the registry for advisories affecting your dependencies; by default it inspects direct dependencies only, so pass `--recursive` (or `-R`) to scan the entire tree:

```sh fails
yarn npm audit --recursive
```

Every advisory points to `minimist`, and `Tree Versions` shows two copies installed: `0.0.10` and `1.2.5`. The command exits non-zero whenever advisories are found, letting CI jobs fail on them.

## Find what brings `minimist` in

`minimist` isn't in [package.json](file:package.json). `yarn why` shows which packages depend on it and what ranges they declare:

```sh
yarn why minimist
```

`0.0.10` comes from `optimist`, and `1.2.5` comes from `rc`. The ranges after `via` show two different situations:

- `rc` asks for `^1.2.0`, which already allows `1.2.6` and newer `1.x` releases—only `yarn.lock` is holding it back at `1.2.5`.
- `optimist` asks for `~0.0.1`, which only permits `0.0.x` releases. Because `optimist` hasn't been updated since 2014, its range won't change upstream.

## Refresh what the range already allows

Start with `rc`. Its range already accepts the fix, so `yarn.lock` just needs to re-resolve it. `yarn up --recursive` (or `-R`) re-resolves every lockfile entry matching a package name without editing any `package.json`:

```sh
yarn up --recursive minimist
```

Yarn queried the registry for both `minimist` ranges (`Resolved 2 packages`) and fetched the newer release (`fetched 1 package`).

## Inspect the diff

Check what changed in git:

```sh
git diff
```

Only one entry in [yarn.lock](file:yarn.lock) moved: `minimist@npm:^1.2.0` now resolves to `1.2.8` instead of `1.2.5`. No manifest changed because `rc`'s range was fine all along. Meanwhile `~0.0.1` stayed on `0.0.10`, the highest version that range allows.

> To pin a specific version in `yarn.lock` instead of taking the latest—for instance if the newest release has a bug—use [`yarn set resolution`](/cli/set/resolution) (for example `yarn set resolution minimist@npm:^1.2.0 npm:1.2.7`). It only edits the lockfile and doesn't validate the range; to override outside a range persistently, use `resolutions` next.

## Override the locked range

For `optimist`, the declared range itself blocks the fix. The [`resolutions`](/configuration/manifest#field-resolutions) field in [package.json](file:package.json) lets your project replace specific dependency ranges anywhere in the tree:

```diff json
   "dependencies": {
     "optimist": "^0.6.1",
     "rc": "^1.2.8"
-  }
+  },
+  "resolutions": {
+    "optimist/minimist": "^0.2.4"
+  }
 }
```

<!-- check: override -->

The selector `optimist/minimist` targets `minimist` only when requested by `optimist`. A bare `"minimist"` key would downgrade `rc`'s copy to `0.2.4` as well, while `"minimist@~0.0.1"` would target any package requesting that exact range. Run `yarn install` to apply the override:

```sh
yarn install
```

Yarn resolved the overridden range and fetched `0.2.4`. Because the value is a normal range (`^0.2.4`), `yarn.lock` pins the resolved version.

Open [yarn.lock](file:yarn.lock): a `dependencyOverrides` section now records the overrides used to build the lockfile. Commit both files together—`yarn install --immutable` rejects a lockfile whose overrides don't match `package.json`.

## Verify the resolved versions

Run `yarn why` again:

```sh
yarn why minimist
```

Both copies are now on patched versions: `rc` resolves `1.2.8` through its own range, and `optimist` gets `0.2.4` via your `^0.2.4` override instead of its `~0.0.1` manifest range.

Keep overrides narrow and test thoroughly: `optimist` is now running against a `minimist` version its maintainers never tested it with, and Yarn won't warn if behavior changed.

## Re-run the audit

Verify that no advisories remain:

```sh
yarn npm audit --recursive
```

`No audit suggestions`: every vulnerable version is gone.

Overrides never expire automatically. Once you upgrade or drop the parent package, remove the `resolutions` entry and run `yarn install` to return to normal resolution.
