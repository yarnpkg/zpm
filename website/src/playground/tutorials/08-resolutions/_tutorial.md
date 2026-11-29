Sooner or later, a security advisory lands on a package you never asked for: a dependency of one of your dependencies. The fix is out, but your project keeps installing the vulnerable version, and the `package.json` that asks for it isn't yours to edit. Which version gets installed is decided in your project, though, and Yarn gives you the last word.

Here, the advisory is about `minimist`, a small library that parses command-line arguments: versions before 1.2.6 are affected, and the fix also exists as 0.2.4 for the packages that still rely on the older versions.

## List the advisories

This project is an old command-line tool. [`yarn npm audit`](/cli/npm/audit) asks the registry which advisories are known for the versions a project installs. By itself it only looks at the dependencies the project lists; `--recursive` (or `-R`) covers the whole tree.

```sh fails
yarn npm audit --recursive
```

Every entry is about `minimist`, and `Tree Versions` shows that the project has two copies of it: the advisory from the introduction is reported for both 0.0.10 and 1.2.5, and an older one for 0.0.10 alone. The command exits with an error whenever it has something to report, which is what lets a CI job fail on it.

## Find who asks for it

`minimist` isn't in [package.json](file:package.json): something else brings it in. The audit named the `Dependents`; `yarn why` also tells what they ask for.

```sh
yarn why minimist
```

0.0.10 comes with `optimist`, 1.2.5 with `rc`. What follows `via` is the range each of them asks for, and it makes the two cases very different:

- `rc` asks for `^1.2.0`, which accepts the fixed 1.2.6 and every 1.x release after it. Only the lockfile keeps it on 1.2.5, the latest release when this project was last locked.
- `optimist` asks for `~0.0.1`: a 0.0.x release and nothing else, so the fix is out of its reach. Its own last release dates back to 2014; that range isn't going to change.

## Refresh what the range allows

Start with `rc`. There's nothing to override: its range already accepts the fix, the lockfile just has to pick again. `yarn up --recursive` (or `-R`) does that: it resolves again every range that points to the package you name, wherever it sits in the tree, without editing any `package.json`.

```sh
yarn up --recursive minimist
```

Yarn asked the registry again for the two ranges of `minimist` (`Resolved 2 packages`), and one of the answers was a version it didn't have yet (`fetched 1 package`).

## See what moved

Ask git what that changed.

```sh
git diff
```

A single entry of [yarn.lock](file:yarn.lock): `minimist@npm:^1.2.0` now resolves to 1.2.8 instead of 1.2.5, with the checksum that goes with it. No manifest was edited, because that range was fine all along. The entry for `~0.0.1` didn't move: 0.0.10 is the best that range has to offer.

> To choose the version yourself rather than take the latest, say because the newest release is broken, [`yarn set resolution`](/cli/set/resolution) points an entry of the lockfile to the version you name: `yarn set resolution minimist@npm:^1.2.0 npm:1.2.7`. It only touches the lockfile, and doesn't check that the range accepts the version. For anything outside the range, use what comes next.

## Override the range

For `optimist`, the range itself is the problem, so the project has to overrule it. That's what the [`resolutions`](/configuration/manifest#field-resolutions) field is for: each key selects dependencies in the tree, each value is the range to use *instead of* the one they declare.

Add it to [package.json](file:package.json):

```diff json
   "dependencies": {
     "optimist": "^0.6.1",
     "rc": "^1.2.8"
+  },
+  "resolutions": {
+    "optimist/minimist": "^0.2.4"
   }
 }
```

<!-- check: override -->

The key reads "`minimist`, when it's a dependency of `optimist`". A bare `minimist` key would apply to every dependency on that package, and take the copy of `rc` down to 0.2.4 as well; `minimist@~0.0.1` would apply wherever that exact range is declared. Then install.

```sh
yarn install
```

A single package was resolved again, and the fixed version downloaded. The value is a range like any other: `^0.2.4` accepts 0.2.4 and the 0.2.x releases that may follow, and the lockfile pins the one that was picked.

Open [yarn.lock](file:yarn.lock): a `dependencyOverrides` section appeared at the top, listing the overrides the lockfile was computed with. Commit both files together, since `yarn install --immutable` rejects a lockfile whose overrides aren't those of `package.json`.

## Check the result

Ask again who depends on `minimist`.

```sh
yarn why minimist
```

Both copies are past their fix, by different means, and `via` shows it: `rc` gets 1.2.8 through its own range, while `optimist` gets 0.2.4 through `^0.2.4` — the range you wrote, not the `~0.0.1` its manifest still declares.

That's also the risk: `optimist` now runs with a `minimist` its authors never tested it with, and Yarn won't warn you if the two don't get along. Pick the closest version that has the fix (0.2.4 here, rather than 1.x), keep the key as narrow as the problem, and run your tests.

## Audit again

Ask the registry once more.

```sh
yarn npm audit --recursive
```

`No audit suggestions`: nothing in the tree matches a known advisory anymore.

An override never expires by itself. Once the package in between asks for a fixed version, or once you've dropped it, delete the line and run `yarn install`: the tree goes back to what the packages ask for.
