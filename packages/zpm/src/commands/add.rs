use clipanion::cli;
use zpm_semver::RangeKind;

use crate::{
    descriptor_loose::{self, LooseDescriptor},
    error::Error,
    install::InstallContext,
    manifests::AddOptions,
    manifest_update::ManifestUpdate,
    project::{self, InstallMode}
};

/// Add new dependencies to the project
///
/// This command adds packages to the nearest workspace manifest and then runs an install. If the install fails before the lockfile is updated (for
/// example because a package can't be resolved), the manifest is restored to what it was before the command.
///
/// - If a package wasn't listed before, it is added to `dependencies` by default. Use `-D,--dev` to add it to `devDependencies`, or `-P,--peer` to
///   add it to `peerDependencies`.
///
/// - If a package is already listed in `dependencies` or `devDependencies`, it is upgraded in place. Peer dependencies are only changed when
///   `-P,--peer` is used.
///
/// - If a package is already listed through the `patch:` protocol, it keeps its patch: only the range of the patched package is replaced, unless the
///   added range is itself a `patch:` range.
///
/// - `--prefer-dev` behaves like a flexible `-D,--dev`: it adds new packages to `devDependencies`, but upgrades an existing `dependencies` entry in
///   place instead of failing.
///
/// - `-O,--optional` adds the package to `optionalDependencies`. Combined with `-P,--peer`, it marks the peer as optional through
///   `peerDependenciesMeta`.
///
/// - If the added package doesn't specify a range, Yarn resolves the `latest` tag and uses the returned version to generate a semver range. The
///   range uses the `^` modifier by default, unless `defaultSemverRangePrefix`, `-T,--tilde`, or `-E,--exact` selects a different modifier. There
///   are two exceptions: workspace packages use their local version, and `-P,--peer` defaults to `*` without resolving the range (unless the
///   range references a catalog, such as `catalog:` or `catalog:<name>`, in which case it's kept as-is).
///
/// - Packages that Yarn provides itself, such as `@yarnpkg/node`, aren't published on the registry: asked for by name or with a bare range
///   (`@yarnpkg/node@^24`), they're added through the `builtin:` protocol.
///
/// - If the added package specifies a range (such as `^1.0.0`, `latest`, or `rc`), Yarn will add this range as-is in the resulting package.json entry (in particular, tags such as `rc` will be encoded as-is rather than being converted into a semver range).
///
/// The packages asked for without a protocol are those of the ecosystem of the workspace. In the islands using the `venv` linker, they come from PyPI,
/// and have the ranges of Python (`yarn add 'httpx@>=0.27'`); the `^` modifier stands for a lower bound (`>=1.2.3`), `~` for a compatible release
/// (`~=1.2.3`), and exact ranges for a pin (`==1.2.3`). Use the `npm:` protocol to add a package of the npm registry there.
///
/// The workspaces that are crates (those of the islands using the `cargo` linker) get their `Cargo.toml` updated instead:
///
/// - The packages are crates, whose ranges have the meaning Cargo gives them (`1.2` accepts `1.3`). The features to enable can follow the range, as in
///   `tokio@cargo:^1#features=rt,macros`.
///
/// - A crate declared by the `[workspace.dependencies]` of the project is inherited from there unless a range is given, and a crate of the same island
///   is added by path.
///
/// - `-D,--dev` adds the crate to `[dev-dependencies]`, and `-O,--optional` marks it as optional. The other types of dependencies (`-P,--peer`, npm
///   packages, git repositories, ...) are errors.
///
/// The versions that `npmMinimalAgeGate` holds back (published too recently) and those that `npmTrustPolicy` rejects (published with weaker
/// trust evidence than earlier versions) are skipped when resolving ranges, and the command fails if nothing else matches. `--no-time-gate` and
/// `--no-trust-gate` respectively disable those checks, including the overrides set in `npmScopes`, `sourceRules`, and `packageRules`, for all
/// the ranges the command resolves. They don't change the configuration: later commands apply the checks again when they resolve ranges, and keep
/// the versions recorded in the lockfile as usual.
///
/// If the `--mode=<mode>` option is set, Yarn will change which artifacts are generated. The modes currently supported are:
///
/// - `skip-build` will not run the build scripts at all. Note that this is different from setting `enableScripts` to false because the latter will disable build scripts, and thus affect the content of the artifacts generated on disk, whereas the former will just disable the build step - but not the scripts themselves, which just won't run.
///
/// - `update-lockfile` will skip the link step altogether, and only fetch packages that are missing from the lockfile (or that have no associated checksums). This mode is typically used by tools like Renovate or Dependabot to keep a lockfile up-to-date without incurring the full install cost.
///
/// For a compilation of all the supported protocols, please consult the dedicated page from our website: https://yarnpkg.com/concepts/protocols.
///
/// ## Examples
///
/// Add a regular package to the current workspace
///
/// `yarn add lodash`
///
/// Add a specific version for a package to the current workspace
///
/// `yarn add lodash@4.17.21`
///
/// Add a package to the `devDependencies` of the current workspace
///
/// `yarn add -D typescript`
///
/// Add a crate with some of its features to a crate of the project
///
/// `yarn add tokio@cargo:^1#features=rt,macros`
///
/// Add a local package (gzipped tarball format) to the current workspace
///
/// `yarn add local-package-name@file:../path/to/local-package-name-v0.1.2.tgz`
///
#[cli::command]
#[cli::path("add")]
#[cli::category("Dependency management")]
pub struct Add {
    /// Store dependency tags as-is instead of resolving them to versions
    #[cli::option("-F,--fixed", default = false)]
    fixed: bool,

    /// Use an exact semver range for resolved versions
    #[cli::option("-E,--exact", default = false)]
    exact: bool,

    /// Use the `~` semver modifier on the resolved range
    #[cli::option("-T,--tilde", default = false)]
    tilde: bool,

    /// Use the `^` semver modifier on the resolved range
    #[cli::option("-C,--caret", default = false)]
    caret: bool,

    // ---

    /// Add a package as a peer dependency
    #[cli::option("-P,--peer", default = false)]
    peer: bool,

    /// Add a package as a dev dependency
    #[cli::option("-D,--dev", default = false)]
    dev: bool,

    /// Add or upgrade a package as an optional dependency or optional peer dependency
    #[cli::option("-O,--optional", default = false)]
    optional: bool,

    /// Prefer `devDependencies` for new packages while preserving existing dependency fields
    #[cli::option("--prefer-dev", default = false)]
    prefer_dev: bool,

    // ---

    /// Disable the minimum release age check for this command
    #[cli::option("--no-time-gate", default = false)]
    no_time_gate: bool,

    /// Disable the trust downgrade check (`npmTrustPolicy`) for this command
    #[cli::option("--no-trust-gate", default = false)]
    no_trust_gate: bool,

    /// Select which install artifacts Yarn should generate
    #[cli::option("--mode")]
    mode: Option<InstallMode>,

    /// Hide any output but errors
    #[cli::option("--silent", default = false)]
    silent: bool,

    // ---

    /// Package descriptors to add
    descriptors: Vec<LooseDescriptor>,
}

impl Add {
    pub async fn execute(&self) -> Result<(), Error> {
        let mut project
            = project::Project::new(None).await?;

        if self.no_time_gate {
            project.config.settings.disable_age_gate();
        }

        if self.no_trust_gate {
            project.config.settings.disable_trust_gate();
        }

        let range_kind = if self.fixed {
            RangeKind::Exact
        } else if self.exact {
            RangeKind::Exact
        } else if self.tilde {
            RangeKind::Tilde
        } else if self.caret {
            RangeKind::Caret
        } else {
            project.config.settings.default_semver_range_prefix.value
        };

        let resolve_options = descriptor_loose::ResolveOptions {
            active_workspace_ident: project.active_workspace()?.name.clone(),
            scope: project.dependency_scope(project.active_workspace()?),
            range_kind,
            resolve_tags: !self.fixed,
            allow_reuse: true,
        };

        let package_cache
            = project.package_cache()?;

        let install_context = InstallContext::default()
            .with_package_cache(Some(&package_cache))
            .with_project(Some(&project));

        let options = AddOptions {
            dev: self.dev,
            optional: self.optional,
            peer: self.peer,
            resolve_options,
        };

        let mut manifest_update
            = ManifestUpdate::new();

        let active_workspace
            = project.active_workspace()?;

        let resolutions
            = active_workspace.manifest.add_dependencies(&install_context, active_workspace, &self.descriptors, &options, &mut manifest_update).await?;

        let mut project
            = project::Project::new(None).await?;

        if self.no_time_gate {
            project.config.settings.disable_age_gate();
        }

        if self.no_trust_gate {
            project.config.settings.disable_trust_gate();
        }

        let enforced_resolutions
            = resolutions.into_iter()
                .filter_map(|resolution| resolution.locator.map(|locator| (resolution.descriptor, Some(locator))))
                .collect();

        manifest_update.install(&mut project, project::RunInstallOptions {
            mode: self.mode,
            enforced_resolutions,
            silent_or_error: self.silent,
            ..Default::default()
        }).await?;

        Ok(())
    }
}
