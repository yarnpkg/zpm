Yarn is already installed in this sandbox so you can try commands right away, and you can also run the real installer below. This tutorial walks through setting Yarn up on your own machine—installing [Yarn Switch](/concepts/switch), enabling shell completion, creating your first project, and managing Yarn versions.

## Install Yarn Switch

Instead of installing a single global Yarn version, you install [Yarn Switch](/concepts/switch)—a lightweight `yarn` launcher that reads each project's `packageManager` field, downloads and caches the exact Yarn binary it expects, and forwards commands to it.

On macOS and Linux, run the installer:

```sh
curl -sS https://repo.yarnpkg.com/install | bash
```

The installer downloads Yarn Switch into `~/.yarn/switch/bin` and updates your shell profile (`~/.bashrc`, `~/.zshrc`, or `~/.config/fish/config.fish`)—on your own machine, restart your terminal and IDE for the `PATH` change to take effect.

On Windows, run the PowerShell installer instead:

```powershell
powershell -c "irm https://repo.yarnpkg.com/install.ps1 | iex"
```

Once installed, `yarn --version` prints the project's configured Yarn release, `yarn switch --version` prints Switch's own version, and `yarn switch update` updates Switch itself.

## Register shell completion

Yarn includes dynamic tab completion for commands, options, workspaces, and package scripts. Running `yarn --clipanion-completion-script` prints the setup script for your shell (`bash`, `zsh`, or `fish`, detected from `$SHELL` or selected with `--shell`).

Load it into this terminal session:

```sh
eval "$(yarn --clipanion-completion-script)"
```

Tab completion is now active—try typing `yarn npm ` and pressing `Tab` to list the available subcommands, or `yarn ad` followed by `Tab` to complete `yarn add`.

To enable it permanently on your own machine, add the line for your shell and reload it:

**Bash** (`~/.bashrc`):

```bash snippet
eval "$(yarn --clipanion-completion-script --shell bash)"
```

**Zsh** (`~/.zshrc`):

```bash snippet
eval "$(yarn --clipanion-completion-script --shell zsh)"
```

**Fish**:

```bash snippet
yarn --clipanion-completion-script --shell fish > ~/.config/fish/completions/yarn.fish
```

Because Yarn Switch forwards completion requests to the active project's binary, tab completion automatically matches whichever Yarn release that repository uses.

## Create your first project

The project directory in the file tree is empty right now. `yarn init` scaffolds a new project in the current directory (pass `-n <name>` to pick a name, `-p` for a private package, or `-w` for a workspace root):

```sh
yarn init
```

Watch the file tree fill up. `yarn init` created:

- [package.json](file:package.json), with `"type": "module"` and `"packageManager"` pinned to this Yarn release.
- [yarn.lock](file:yarn.lock) and [.node-version](file:.node-version), locking the project's Node.js runtime and dependencies.
- [.gitignore](file:.gitignore), [.gitattributes](file:.gitattributes), [.editorconfig](file:.editorconfig), [README.md](file:README.md), and an initial Git commit.

Open [package.json](file:package.json) to see the `packageManager` field—that's what Yarn Switch reads whenever anyone runs `yarn` inside this repository.

## Manage Yarn versions

Committing `packageManager` in [package.json](file:package.json) keeps every developer and CI runner on the exact same Yarn release. To pin a different version, run `yarn set version <selector>` with an exact version, a semver range, or a release line (`zpm`, `berry`, `zpm-canary`).

Try pinning an exact release here:

```sh
yarn set version 6.0.0-rc.23
```

Open [package.json](file:package.json) (or run `git diff package.json`) to see `"packageManager"` updated to `yarn@6.0.0-rc.23`. On your own machine, Yarn Switch downloads and runs that release on the next `yarn` command.

Day-to-day commands for managing Yarn versions on your own machine:

Upgrade the current project to the latest Yarn release on its release line:

```bash snippet
yarn switch up
```

Migrate an existing project to Yarn 6:

```bash snippet
yarn switch zpm set version zpm
```

Run a one-off command with a specific Yarn version without changing `package.json`:

```bash snippet
yarn switch berry --version
```

> See [Installation](/getting-started) and [Yarn Switch](/concepts/switch) for Docker images, GitHub Actions (`yarnpkg/setup-action`), and Corepack compatibility.
