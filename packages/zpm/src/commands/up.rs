use std::collections::{BTreeMap, BTreeSet};

use clipanion::cli;
use zpm_primitives::{Ident, IdentGlob, Range};
use zpm_semver::RangeKind;
use zpm_utils::ToFileString;

use crate::{
    declarations::{Declaration, DeclarationSource},
    descriptor_loose::{self, LooseDescriptor, LooseResolution, UpgradeRequest},
    error::Error,
    install::InstallContext,
    project::{InstallMode, Project, RunInstallOptions}
};

/// Update dependencies to the latest versions
///
/// This command upgrades the dependencies matching the specified descriptors, wherever the project declares them: in the `dependencies`,
/// `devDependencies` and `optionalDependencies` of its workspaces, and in the workspace profiles (`workspaceProfiles`) and the catalogs (`catalog`,
/// `catalogs`) of its `.yarnrc.yml`. `peerDependencies` are left unchanged. The command fails if one of the descriptors doesn't match any of those
/// declarations.
///
/// What a declaration becomes depends on the range it's currently declared with:
///
/// - A descriptor that is only a package name (`yarn up lodash`) moves the declaration to the latest release of the package it points to: on the npm
///   registry for semver ranges and tags (including `npm:` aliases, which keep pointing to the same package), on JSR for `jsr:` ranges, and among the
///   Node.js distributions for `builtin:` ranges. Declarations that don't have a latest release to go to (`workspace:`, git repositories, URLs,
///   `file:`, `link:`, `portal:`, `exec:`) keep their range and are resolved again.
///
/// - A descriptor with a bare semver range or tag (`yarn up lodash@^4.17.0`) selects other versions of the package the declaration points to: an
///   alias keeps its target (`npm:other@^4.17.0`), and `jsr:`, `builtin:` and `workspace:` ranges keep their protocol (`workspace:^4.17.0`).
///   Declarations that don't have versions to select from (git repositories, URLs, `file:`, `link:`, `portal:`, `exec:`) are replaced by the range.
///
/// - A descriptor whose range names its protocol (`npm:`, `jsr:`, `workspace:`, a git repository, a path, ...) says where the package must come
///   from, and replaces the declared range whatever it was.
///
/// - `patch:` ranges keep their patch in all those cases: the rules above apply to the package the patch is applied to. Only a `patch:` range
///   replaces them. If the patch doesn't apply to the new version, the install fails just like it does for any patch that doesn't apply.
///
/// - `catalog:` references are left untouched: the range they stand for is the entry of the catalog, which is upgraded like any other declaration.
///   Only another `catalog:` reference replaces them, and it leaves the entries of the catalogs alone.
///
/// The lockfile always ends up on the best match for the resulting ranges, including when they're the same as before.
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

        // Everything below works on what the project declares, wherever it
        // declares it; the manifests are only one of those places.
        let declarations
            = Declaration::list(&project)?;

        let declared_idents = declarations.iter()
            .map(|declaration| declaration.ident.clone())
            .collect::<BTreeSet<_>>();

        let requests
            = self.list_requests(&install_context, &resolve_options, &declared_idents).await?;

        // What a declaration becomes is resolved from the package it stands
        // for, patches set aside, and from what's requested for it
        let upgraded_declarations = declarations.iter()
            .filter_map(|declaration| Some((declaration, Self::find_request(&requests, declaration)?)))
            .map(|(declaration, request)| (declaration, (declaration.descriptor().unpatched().clone(), request.clone())))
            .collect::<Vec<_>>();

        let upgrades = upgraded_declarations.iter()
            .map(|(_, upgrade)| upgrade.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();

        let resolutions
            = LooseDescriptor::resolve_all_upgrades(&install_context, &resolve_options, &upgrades).await?;

        let resolutions_by_upgrade = upgrades.into_iter()
            .zip(resolutions)
            .collect::<BTreeMap<_, _>>();

        let mut changes
            = Vec::new();

        for (declaration, upgrade) in &upgraded_declarations {
            let resolution
                = &resolutions_by_upgrade[upgrade];

            // The patches that wrap the declared range keep being applied
            let range = resolution.descriptor.range
                .to_anonymous_range()
                .replacing(&declaration.range);

            // Ranges that don't change keep the way they're written
            if range != declaration.range.to_anonymous_range() {
                changes.push((*declaration, range));
            }
        }

        Declaration::write_ranges(&changes)?;

        let mut project
            = Project::new(None).await?;

        if self.no_time_gate {
            project.config.settings.disable_age_gate();
        }

        let lockfile
            = project.lockfile()?;

        let mut enforced_resolutions
            = BTreeMap::new();

        for LooseResolution {descriptor, locator} in resolutions_by_upgrade.into_values() {
            // The lockfile records the package an alias points to rather
            // than the alias itself
            let aliased_descriptor
                = descriptor.range.inner_descriptor();

            if let (Some(locator), None) = (&locator, &aliased_descriptor) {
                enforced_resolutions.insert(descriptor, Some(locator.clone()));
                continue;
            }

            // Ranges that weren't resolved upfront are left to the install,
            // which must resolve them again rather than reuse what the
            // lockfile recorded for them (once per dependent for the ranges
            // that are relative to the package declaring them).
            let recorded_descriptor
                = aliased_descriptor.unwrap_or(descriptor);

            let locked_descriptors = lockfile.resolutions.keys()
                .filter(|locked| locked.ident == recorded_descriptor.ident && locked.range == recorded_descriptor.range);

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

    /**
     * Turn the descriptors of the command line into what's requested for
     * each package name. A descriptor that doesn't match any declaration is
     * most likely a typo; succeeding would let it go unnoticed.
     */
    async fn list_requests<'a>(&self, install_context: &'a InstallContext<'a>, resolve_options: &'a descriptor_loose::ResolveOptions, declared_idents: &BTreeSet<Ident>) -> Result<Vec<(Ident, UpgradeRequest)>, Error> {
        let mut requests
            = Vec::new();
        let mut unmatched_descriptors
            = Vec::new();

        for descriptor in &self.descriptors {
            match descriptor {
                LooseDescriptor::Ident(params) => {
                    let idents
                        = LooseDescriptor::expand_ident(&params.ident, declared_idents);

                    if idents.is_empty() {
                        unmatched_descriptors.push(params.ident.to_file_string());
                    }

                    requests.extend(idents.into_iter().map(|ident| (ident, UpgradeRequest::Latest)));
                },

                LooseDescriptor::Descriptor(params) => {
                    let idents
                        = LooseDescriptor::expand_ident(&params.descriptor.ident, declared_idents);

                    if idents.is_empty() {
                        unmatched_descriptors.push(params.descriptor.ident.to_file_string());
                    }

                    requests.extend(idents.into_iter().map(|ident| (ident, UpgradeRequest::Range(params.descriptor.range.clone()))));
                },

                // Those only tell which package they're about once resolved
                // (it's the one the tarball contains, for instance)
                LooseDescriptor::Jsr(_) |
                LooseDescriptor::Range(_) => {
                    let resolution
                        = LooseDescriptor::resolve_all(install_context, resolve_options, std::slice::from_ref(descriptor)).await?
                            .remove(0);

                    if !declared_idents.contains(&resolution.descriptor.ident) {
                        unmatched_descriptors.push(descriptor.to_file_string());
                    }

                    requests.push((resolution.descriptor.ident, UpgradeRequest::Range(resolution.descriptor.range)));
                },
            }
        }

        if !unmatched_descriptors.is_empty() {
            return Err(Error::UnmatchedDependencyPatterns(unmatched_descriptors));
        }

        Ok(requests)
    }

    /**
     * Return what's requested for a declaration, if anything. The last
     * matching descriptor of the command line wins.
     */
    fn find_request<'a>(requests: &'a [(Ident, UpgradeRequest)], declaration: &Declaration) -> Option<&'a UpgradeRequest> {
        let (_, request) = requests.iter()
            .rev()
            .find(|(ident, _)| ident == &declaration.ident)?;

        // Catalog entries are what the references to a catalog stand for;
        // they can't become references themselves
        if matches!((&declaration.source, request), (DeclarationSource::Catalog(_), UpgradeRequest::Range(Range::Catalog(_)))) {
            return None;
        }

        Some(request)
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
}
