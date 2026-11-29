use std::collections::{BTreeMap, BTreeSet};

use clipanion::cli;
use zpm_parsers::{Document, JsonDocument, Value};
use zpm_primitives::{Descriptor, Ident, IdentGlob, Range};
use zpm_semver::RangeKind;
use zpm_utils::ToFileString;

use crate::{
    descriptor_loose::{self, LooseDescriptor, LooseResolution},
    error::Error,
    install::InstallContext,
    project::{InstallMode, Project, RunInstallOptions, Workspace}
};

/// Update dependencies to the latest versions
///
/// This command upgrades packages matching the specified descriptors across the whole project. It updates `dependencies` and `devDependencies`;
/// `peerDependencies` are left unchanged.
///
/// A descriptor with a range (`lodash@^4.17.0`, `@yarnpkg/node@builtin:^24`) replaces the ranges the workspaces declare for that package, and the
/// lockfile is updated to the best match for this range, whatever its protocol.
///
/// A descriptor that is only a package name upgrades each dependency to the latest release available through the protocol it's declared with: the
/// npm registry for semver ranges, tags and `npm:` aliases (which keep pointing to the same package), JSR for `jsr:` ranges, and the Node.js
/// distributions for `builtin:` ranges. Dependencies declared through protocols that don't have a notion of latest release (`git`, `file:`,
/// `portal:`, `workspace:`, `patch:`, `catalog:`, ...) keep their range and are resolved again.
///
/// If `-R,--recursive` is set, Yarn refreshes all lockfile resolutions matching the selected packages without editing manifests. Depending on the
/// goal, you may want to run both `yarn up` and `yarn up -R`.
///
/// The `-C,--caret`, `-E,--exact`, and `-T,--tilde` options have the same meaning as in `yarn add`: they choose the range modifier used when the
/// requested descriptor has no explicit range or uses a tag.
///
/// If the `--mode=<mode>` option is set, Yarn will change which artifacts are generated. The modes currently supported are:
///
/// - `skip-build` will not run the build scripts at all. Note that this is different from setting `enableScripts` to false because the latter will
///   disable build scripts, and thus affect the content of the artifacts generated on disk, whereas the former will just disable the build step but
///   not the scripts themselves, which just won't run.
///
/// - `update-lockfile` will skip the link step altogether, and only fetch packages that are missing from the lockfile (or that have no associated
///   checksums). This mode is typically used by tools like Renovate or Dependabot to keep a lockfile up-to-date without incurring the full install
///   cost.
///
/// You can think of `yarn up` as the Yarn 6 counterpart to `yarn upgrade --latest` in Yarn 1: it ignores the ranges previously listed in your
/// manifests. Unlike `yarn upgrade`, which only upgraded dependencies in the current workspace, `yarn up` upgrades all workspaces at the same time.
///
/// This command accepts glob patterns as arguments (if valid Descriptors and supported by micromatch). Make sure to escape the patterns, to prevent
/// your own shell from trying to expand them.
///
/// **Note:** The ranges have to be static, only the package scopes and names can contain glob patterns.
///
/// ## Examples
///
/// Upgrade all instances of lodash to the latest release
///
/// `yarn up lodash`
///
/// Upgrade all instances of lodash to 4.17.21
///
/// `yarn up lodash@4.17.21`
///
/// Upgrade all instances of packages with the `@babel` scope to the latest release
///
/// `yarn up '@babel/*'`
///
/// Refresh the lockfile resolutions of lodash without changing the manifests
///
/// `yarn up -R lodash`
///
#[cli::command]
#[cli::path("up")]
#[cli::category("Dependency management")]
pub struct Up {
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

    /// Refresh matching lockfile resolutions without editing manifests
    #[cli::option("-R,--recursive", default = false)]
    recursive: bool,

    // ---

    /// Disable the minimum release age check for this command
    #[cli::option("--no-time-gate", default = false)]
    no_time_gate: bool,

    /// Select which install artifacts Yarn should generate
    #[cli::option("--mode")]
    mode: Option<InstallMode>,

    // ---

    /// Package descriptors or patterns to update
    descriptors: Vec<LooseDescriptor>,
}

struct Upgrade {
    /// Set when the upgrade only applies to the dependencies declared with this exact range
    declared_range: Option<Range>,
    resolution: LooseResolution,
}

impl Upgrade {
    fn applies_to(&self, descriptor: &Descriptor) -> bool {
        self.resolution.descriptor.ident == descriptor.ident
            && self.declared_range.as_ref().is_none_or(|declared_range| declared_range == &descriptor.range)
    }
}

impl Up {
    pub async fn execute(&self) -> Result<(), Error> {
        if self.recursive {
            return self.execute_recursive().await;
        }

        let mut project
            = Project::new(None).await?;

        if self.no_time_gate {
            project.config.settings.disable_age_gate();
        }

        let all_idents = project.workspaces.iter()
            .flat_map(|workspace| self.list_workspace_idents(workspace))
            .collect::<BTreeSet<_>>();

        let expanded_descriptors = self.descriptors.iter()
            .flat_map(|descriptor| descriptor.expand(&all_idents))
            .collect::<Vec<_>>();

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
            range_kind,
            resolve_tags: !self.fixed,
            allow_reuse: false,
        };

        let package_cache
            = project.package_cache()?;

        let install_context = InstallContext::default()
            .with_package_cache(Some(&package_cache))
            .with_project(Some(&project));

        // Descriptors that come with a range replace whatever the workspaces
        // currently declare. Those that are only a name are upgraded within
        // the protocol of each range they're declared with, since the name
        // doesn't tell where to look for the releases of the package.
        let (named_descriptors, ranged_descriptors): (Vec<_>, Vec<_>)
            = expanded_descriptors.into_iter()
                .partition(|descriptor| matches!(descriptor, LooseDescriptor::Ident(_)));

        let declared_descriptors = project.workspaces.iter()
            .flat_map(|workspace| workspace.manifest.iter_hard_dependencies())
            .map(|dependency| dependency.descriptor)
            .filter(|descriptor| named_descriptors.iter().any(|named| matches!(named, LooseDescriptor::Ident(params) if params.ident == descriptor.ident)))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();

        let ranged_resolutions
            = LooseDescriptor::resolve_all(&install_context, &resolve_options, &ranged_descriptors).await?;
        let latest_resolutions
            = LooseDescriptor::resolve_all_latest(&install_context, &resolve_options, &declared_descriptors).await?;

        let upgrades = ranged_resolutions.into_iter()
            .map(|resolution| Upgrade {declared_range: None, resolution})
            .chain(declared_descriptors.into_iter().zip(latest_resolutions).map(|(declared, resolution)| Upgrade {declared_range: Some(declared.range), resolution}))
            .collect::<Vec<_>>();

        for workspace in &project.workspaces {
            let manifest_path = workspace.path
                .with_join_str("package.json");

            let manifest_content = manifest_path
                .fs_read_prealloc()?;

            let mut document
                = JsonDocument::new(manifest_content)?;

            for dependency in workspace.manifest.iter_hard_dependencies() {
                for upgrade in upgrades.iter().filter(|upgrade| upgrade.applies_to(dependency.descriptor)) {
                    let upgraded_range
                        = upgrade.resolution.descriptor.range.to_anonymous_range();

                    // Ranges that don't change keep the way they're written in the manifest
                    if upgraded_range == dependency.descriptor.range.to_anonymous_range() {
                        continue;
                    }

                    document.update_path(
                        &zpm_parsers::Path::from_segments(vec![dependency.kind.to_str().to_string(), dependency.ident.to_file_string()]),
                        Value::String(upgraded_range.to_file_string()),
                    )?;
                }
            }

            manifest_path
                .fs_change(&document.input, false)?;
        }

        let mut project
            = Project::new(None).await?;

        if self.no_time_gate {
            project.config.settings.disable_age_gate();
        }

        let lockfile
            = project.lockfile()?;

        let mut enforced_resolutions
            = BTreeMap::new();

        for upgrade in upgrades {
            let LooseResolution {descriptor, locator}
                = upgrade.resolution;

            if locator.is_some() {
                enforced_resolutions.insert(descriptor, locator);
                continue;
            }

            // Ranges that weren't resolved upfront are left to the install,
            // which must resolve them again rather than reuse what the
            // lockfile recorded for them (once per dependent for the ranges
            // that are relative to the package declaring them).
            let locked_descriptors = lockfile.resolutions.keys()
                .filter(|locked| locked.ident == descriptor.ident && locked.range == descriptor.range);

            for locked_descriptor in locked_descriptors {
                enforced_resolutions.insert(locked_descriptor.clone(), None);
            }
        }

        project.run_install(RunInstallOptions {
            mode: self.mode,
            enforced_resolutions,
            ..Default::default()
        }).await?;

        Ok(())
    }

    async fn execute_recursive(&self) -> Result<(), Error> {
        use zpm_utils::ToFileString;

        let patterns = self.descriptors.iter()
            .map(|descriptor| IdentGlob::new(&descriptor.to_file_string()))
            .collect::<Result<Vec<_>, _>>()?;

        let mut project = Project::new(None).await?;

        if self.no_time_gate {
            project.config.settings.disable_age_gate();
        }

        let lockfile = project.lockfile()?;

        let enforced_resolutions = lockfile.resolutions.keys()
            .filter(|descriptor| {
                patterns.iter().any(|pattern| pattern.check(&descriptor.ident))
            })
            .map(|descriptor| (descriptor.clone(), None))
            .collect();

        project.run_install(RunInstallOptions {
            enforced_resolutions,
            mode: self.mode,
            ..Default::default()
        }).await?;

        Ok(())
    }

    fn list_workspace_idents(&self, workspace: &Workspace) -> Vec<Ident> {
        let mut idents = Vec::new();

        for dependency in workspace.manifest.remote.dependencies.values() {
            idents.push(dependency.ident.clone());
        }

        for dependency in workspace.manifest.remote.optional_dependencies.values() {
            idents.push(dependency.ident.clone());
        }

        for dependency in workspace.manifest.dev_dependencies.values() {
            idents.push(dependency.ident.clone());
        }

        idents
    }
}
