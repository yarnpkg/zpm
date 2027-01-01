### Running CLI integration tests

```
cargo build -r && yarn test:integration <jest options>
```

### Running ecosystem e2e tests

```
yarn test:e2e <e2e test name, minus the .sh>
```

### Changing the Rust dependencies

The crates are installed by Yarn, like the JavaScript packages: `yarn.lock` is what decides their versions, and `yarn install` writes `Cargo.lock` and the `members` of the root `Cargo.toml` from it. Don't use `cargo add` nor `cargo update`, whose changes to `Cargo.lock` are lost; commit what the install wrote instead.

```
yarn add serde                # from the folder of a crate
yarn up -e rs serde           # upgrades it everywhere, along with its requirement
yarn up -R -e rs clipanion    # moves to the latest commit of its repository
```

After editing a `Cargo.toml` by hand, run `yarn install`. The git dependencies can be added with `yarn add <crate>@<url>`; their repository must be in the `approvedSources` of `.yarnrc.yml`.

### Changing what the lockfile contains

This repository installs itself with Yarn, and with more than one build of it:

- people working on it get the build its `packageManager` field names;
- CI links the build of the pull request itself (`yarn switch link` in `.github/actions/prepare-node`) and installs with it. Installs are immutable on CI, and pull request workflows also run in hardened mode, which refreshes the lockfile: every entry gets resolved again rather than reused as it is.

A change to what Yarn writes in the lockfile (a new field, a different format, ...) thus breaks CI with "The lockfile would have been modified by this install", and makes the lockfile flip-flop between builds. Such a pull request must also:

1. point the `packageManager` field to a build of the pull request. CI publishes the build of each commit; its version is in the name of the "Build <version>" step of the "Building x86_64-unknown-linux-musl" job (`6.0.0-git.<date>.hash-<commit>`), and it can be downloaded from `https://repo.yarnpkg.com/releases/<version>/<target>`;
2. regenerate `yarn.lock` with that build, refreshing the lockfile so that the entries that a regular install would reuse get the change too: `yarn install --refresh-lockfile --no-immutable`;
3. check that CI will accept it, from an empty global folder: `CI=true YARN_ENABLE_HARDENED_MODE=1 YARN_GLOBAL_FOLDER=$(mktemp -d) yarn install`.

The commit doing this doesn't change the lockfile generation, so the build it points to (the one of the previous commit) generates the same lockfile as its own.
