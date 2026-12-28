use std::collections::{BTreeMap, BTreeSet};

use clipanion::cli;
use zpm_primitives::{CargoRangeParameters, Descriptor, EcosystemName, Ident, IdentGlob, Range};
use zpm_semver::RangeKind;
use zpm_utils::{FromFileString, ToFileString};

use crate::{
    declarations::{Declaration, DeclarationSource},
    descriptor_loose::{self, LooseDescriptor, LooseResolution, UpgradeRequest},
    ecosystems::{DependencyScope, EcosystemOption, EcosystemRange},
    error::Error,
    install::InstallContext,
    manifest_update::ManifestUpdate,
    project::{InstallMode, Project, RunInstallOptions},
    resolvers::catalog::catalog_name,
};

/// Update dependencies to the latest versions
///
/// This command upgrades the dependencies matching the specified descriptors, wherever the project declares them: in the `dependencies`,
/// `devDependencies` and `optionalDependencies` of its workspaces, and in the workspace profiles (`workspaceProfiles`) of its `.yarnrc.yml`.
/// `peerDependencies` are left unchanged. The command fails if one of the descriptors doesn't match any of those declarations.
///
/// Only the workspaces of the same ecosystem as the current one are upgraded. The ecosystem of a workspace is the one of its linker: `js`, `py` (the
/// islands using the `venv` linker), or `rs` (those using `cargo`). Use `-e,--ecosystem` to upgrade other ones instead; it can be repeated.
///
/// The entries of the catalogs (`catalog`, `catalogs`) are only upgraded on request, one catalog at a time: `--catalog` upgrades the matching entries
/// of the default catalog, and `--catalog=<name>` those of the named one. Nothing but that catalog is modified then. The name has to be attached to
/// the option with `=`: `yarn up --catalog react` upgrades the `react` entry of the default catalog.
///
/// What a declaration becomes depends on the range it's currently declared with:
///
/// - A descriptor that is only a package name (`yarn up lodash`) moves the declaration to the latest release of the package it points to: on the npm
///   registry for semver ranges and tags (including `npm:` aliases, which keep pointing to the same package), on JSR for `jsr:` ranges, on PyPI for
///   `pypi:` ranges, and among the Node.js distributions for `builtin:` ranges. Declarations that don't have a latest release to go to (`workspace:`, git repositories, URLs,
///   `file:`, `link:`, `portal:`, `exec:`) keep their range and are resolved again.
///
/// - A descriptor with a bare semver range or tag (`yarn up lodash@^4.17.0`) selects other versions of the package the declaration points to: an
///   alias keeps its target (`npm:other@^4.17.0`), and `jsr:`, `builtin:` and `workspace:` ranges keep their protocol (`workspace:^4.17.0`).
///   Declarations that don't have versions to select from (git repositories, URLs, `file:`, `link:`, `portal:`, `exec:`) are replaced by the range.
///
/// - A descriptor whose range names its protocol (`npm:`, `jsr:`, `workspace:`, a git repository, a path, ...) says where the package must come
///   from, and replaces the declared range whatever it was.
///
/// - Ranges without a protocol, whether declared or requested, are about the packages of the ecosystem of the workspace: `>=1.16` is a range of PyPI
///   packages in a Python workspace. The Python packages keep their extras and markers, and only go to versions their island can use. There, `^` is a
///   lower bound (`>=1.2.3`), `~` a compatible release (`~=1.2.3`), and an exact range a pin (`==1.2.3`).
///
/// - The crates of the `Cargo.toml` files follow the same rules, except that the ranges have the meaning Cargo gives them. They keep their features,
///   and those inherited from `[workspace.dependencies]` are upgraded there. The crates that don't come from the registry are left untouched.
///
/// - `patch:` ranges keep their patch in all those cases: the rules above apply to the package the patch is applied to. Only a `patch:` range
///   replaces them. If the patch doesn't apply to the new version, the install fails just like it does for any patch that doesn't apply.
///
/// - `catalog:` references are left untouched: the range they stand for is the entry of the catalog, which only `--catalog` upgrades (following the
///   same rules, according to the range of the entry). Only another `catalog:` reference replaces them. A descriptor that only matches `catalog:`
///   references is an error that tells which catalog to upgrade.
///
/// The lockfile always ends up on the best match for the resulting ranges, including when they're the same as before.
///
/// The manifests and the configuration file are updated before running the install. If the install fails before the lockfile is updated (for example
/// because a package can't be resolved), they are restored to what they were before the command.
///
/// If `-R,--recursive` is set, Yarn refreshes all lockfile resolutions matching the selected packages without editing manifests. Depending on the
/// goal, you may want to run both `yarn up` and `yarn up -R`. Since it doesn't edit anything, `-R,--recursive` can't be used with `--catalog`; the
/// other options apply to catalog entries like they do to any other declaration.
///
/// The `-C,--caret`, `-E,--exact`, and `-T,--tilde` options have the same meaning as in `yarn add`: they choose the range modifier used when the
/// requested descriptor has no explicit range or uses a tag.
///
/// The `--no-time-gate` and `--no-trust-gate` options also have the same meaning as in `yarn add`: they respectively disable `npmMinimalAgeGate`
/// (which holds back the versions published too recently) and `npmTrustPolicy` (which rejects the versions published with weaker trust evidence
/// than earlier versions), including the overrides set in `npmScopes`, `sourceRules`, and `packageRules`, for all the ranges the command
/// resolves. They don't change the configuration: later commands apply the checks again when they resolve ranges, and keep the versions recorded
/// in the lockfile as usual.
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
/// Upgrade a crate from any workspace
///
/// `yarn up -e rs serde`
///
/// Refresh the lockfile resolutions of lodash without changing the manifests
///
/// `yarn up -R lodash`
///
/// Upgrade the lodash entry of the default catalog to the latest release
///
/// `yarn up --catalog lodash`
///
/// Upgrade all the entries of the catalog named `tooling`
///
/// `yarn up --catalog=tooling '*'`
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

    /// Upgrade the workspaces of this ecosystem (`js`, `py`, or `rs`) rather than of the current one; can be repeated
    #[cli::option("-e,--ecosystem", default = vec![])]
    ecosystems: Vec<EcosystemOption>,

    /// Upgrade the entries of a catalog (the default one unless a name is given as `--catalog=<name>`) rather than the other declarations
    #[cli::option("--catalog")]
    catalog: Option<Option<String>>,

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

    // ---

    /// Package descriptors or patterns to update
    descriptors: Vec<LooseDescriptor>,
}

/// What the command line requests for a package.
struct PackageRequest {
    ident: Ident,

    /// The ecosystem of the package, when the command line names it. The
    /// ecosystems have packages of the same name.
    ecosystem: Option<EcosystemName>,

    request: UpgradeRequest,
}

impl PackageRequest {
    fn new(ident: Ident, request: UpgradeRequest) -> Self {
        Self {ident, ecosystem: None, request}
    }

    fn is_about(&self, declaration: &Declaration) -> bool {
        self.ident == declaration.ident
            && self.ecosystem.is_none_or(|ecosystem| ecosystem == declaration.ecosystem())
    }
}

/// How the messages name what a descriptor of the command line matches.
fn pattern_name(descriptor: &LooseDescriptor) -> String {
    descriptor.name_pattern()
        .map_or_else(|| descriptor.to_file_string(), |(_, _, name)| name)
}

impl Up {
    pub async fn execute(&self) -> Result<(), Error> {
        // The value of the option is the name of the catalog, which is
        // optional; `--catalog react` is thus the `react` entry of the
        // default catalog, and other catalogs are named as `--catalog=<name>`.
        let catalog = self.catalog.as_ref()
            .map(|name| name.as_deref().unwrap_or("default"));

        if self.recursive {
            if catalog.is_some() {
                return Err(Error::ConflictingOptions("--catalog upgrades the entries of a catalog, whereas -R,--recursive only refreshes the lockfile".to_string()));
            }

            return self.execute_recursive().await;
        }

        let mut project
            = Project::new(None).await?;

        if self.no_time_gate {
            project.config.settings.disable_age_gate();
        }

        if self.no_trust_gate {
            project.config.settings.disable_trust_gate();
        }

        if let Some(catalog) = catalog && !project.config.settings.catalogs.contains_key(catalog) {
            return Err(Error::CatalogNotFound(catalog.to_string()));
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
            // Each declaration has its own
            scope: DependencyScope::default(),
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
        //
        // The entries of the catalogs are the exception: a catalog is a set
        // of ranges curated on purpose, often several per package, so they
        // only change when the user names the catalog to upgrade. Nothing
        // else is upgraded then.
        let ecosystems
            = project.select_ecosystems(&self.ecosystems);

        let (declarations, other_declarations): (Vec<_>, Vec<_>)
            = Declaration::list(&project, &ecosystems)?
                .into_iter()
                .partition(|declaration| match (&declaration.source, catalog) {
                    (DeclarationSource::Catalog(name), Some(catalog)) => name == catalog,
                    (DeclarationSource::Catalog(_), None) => false,
                    (_, Some(_)) => false,
                    (_, None) => true,
                });

        // Catalog entries are still matched when no catalog is named, to
        // tell the user why nothing happens to them
        let matched_idents = declarations.iter()
            .chain(other_declarations.iter().filter(|declaration| catalog.is_none() && matches!(declaration.source, DeclarationSource::Catalog(_))))
            .map(|declaration| declaration.ident.clone())
            .collect::<BTreeSet<_>>();

        let pattern_requests
            = self.list_requests(&install_context, &resolve_options, &matched_idents).await?;

        if let Err(error) = Self::check_requests(catalog, &pattern_requests, &declarations, &other_declarations) {
            return Err(self.explain_unmatched_patterns(&project, &ecosystems, error)?);
        }

        let requests = pattern_requests.into_iter()
            .flat_map(|(_, requests)| requests)
            .collect::<Vec<_>>();

        // What a declaration becomes is resolved from the package it stands
        // for, patches set aside, and from what's requested for it
        let upgraded_declarations = declarations.iter()
            .filter_map(|declaration| Some((declaration, Self::find_request(&requests, declaration)?)))
            .map(|(declaration, request)| (declaration, (declaration.scope.clone(), declaration.descriptor().unpatched().clone(), request.clone())))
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

            // Ranges that don't change keep the way they're written
            if let Some(range) = declaration.range_change(&resolution.descriptor.range)? {
                changes.push((*declaration, range));
            }
        }

        install_upgrades(&project, &changes, resolutions_by_upgrade.into_values(), self.mode, self.no_time_gate, self.no_trust_gate).await
    }

    /**
     * Turn each descriptor of the command line into what it requests, for
     * each of the package names it matches.
     */
    async fn list_requests<'a>(&self, install_context: &'a InstallContext<'a>, resolve_options: &'a descriptor_loose::ResolveOptions, matched_idents: &BTreeSet<Ident>) -> Result<Vec<(String, Vec<PackageRequest>)>, Error> {
        let mut pattern_requests
            = Vec::new();

        for descriptor in &self.descriptors {
            match descriptor {
                LooseDescriptor::Ident(params) => {
                    let requests = LooseDescriptor::expand_ident(&params.ident, matched_idents)
                        .into_iter()
                        .map(|ident| PackageRequest::new(ident, UpgradeRequest::Latest))
                        .collect();

                    pattern_requests.push((pattern_name(descriptor), requests));
                },

                LooseDescriptor::Descriptor(params) => {
                    let requests = LooseDescriptor::expand_ident(&params.descriptor.ident, matched_idents)
                        .into_iter()
                        .map(|ident| PackageRequest::new(ident, UpgradeRequest::Range(params.descriptor.range.clone())))
                        .collect();

                    pattern_requests.push((pattern_name(descriptor), requests));
                },

                LooseDescriptor::Cargo(params) => {
                    let request = match (&params.selector, &params.parameters) {
                        (None, None) => UpgradeRequest::Latest,

                        (None, Some(parameters)) => {
                            let parameters = CargoRangeParameters::from_file_string(parameters)
                                .map_err(|_| Error::InvalidRange(format!("cargo:{}#{}", params.ident.to_file_string(), parameters)))?;

                            UpgradeRequest::LatestCrate(parameters)
                        },

                        (Some(selector), parameters) => {
                            let range = format!("cargo:{}{}", selector, parameters.as_ref().map(|parameters| format!("#{parameters}")).unwrap_or_default());

                            UpgradeRequest::Range(Range::from_file_string(&range).map_err(|_| Error::InvalidRange(range.clone()))?)
                        },
                    };

                    let requests = LooseDescriptor::expand_ident(&params.ident, matched_idents)
                        .into_iter()
                        .map(|ident| PackageRequest {ident, ecosystem: Some(EcosystemName::Cargo), request: request.clone()})
                        .collect();

                    pattern_requests.push((pattern_name(descriptor), requests));
                },

                // Those only tell which package they're about once resolved
                // (it's the one the tarball contains, for instance)
                LooseDescriptor::Jsr(_) |
                LooseDescriptor::Range(_) => {
                    let resolution
                        = LooseDescriptor::resolve_all(install_context, resolve_options, std::slice::from_ref(descriptor)).await?
                            .remove(0);

                    let requests
                        = vec![PackageRequest::new(resolution.descriptor.ident, UpgradeRequest::Range(resolution.descriptor.range))];

                    pattern_requests.push((descriptor.to_file_string(), requests));
                },
            }
        }

        Ok(pattern_requests)
    }

    /**
     * Fail when a descriptor of the command line wouldn't upgrade anything:
     * it's most likely a typo or a misunderstanding, and succeeding would
     * let it go unnoticed.
     */
    fn check_requests(catalog: Option<&str>, pattern_requests: &[(String, Vec<PackageRequest>)], declarations: &[Declaration], other_declarations: &[Declaration]) -> Result<(), Error> {
        let mut unmatched_patterns
            = Vec::new();
        let mut catalog_patterns
            = Vec::new();
        let mut catalogs
            = BTreeSet::new();

        for (pattern, requests) in pattern_requests {
            let find_request = |declaration: &Declaration| requests.iter()
                .find(|request| request.is_about(declaration))
                .map(|request| &request.request);

            if catalog.is_some() && requests.iter().any(|request| matches!(request.request, UpgradeRequest::Range(Range::Catalog(_)))) {
                return Err(Error::ConflictingOptions("--catalog upgrades the entries of a catalog, which can't be references to a catalog themselves".to_string()));
            }

            // References to a catalog are kept as they are (unless they're
            // asked to reference another one), so they don't count as
            // something the descriptor upgrades
            let referenced_catalogs = declarations.iter()
                .filter_map(|declaration| Some((declaration.descriptor(), find_request(declaration)?)))
                .map(|(descriptor, request)| match (&descriptor.unpatched().range, request) {
                    (Range::Catalog(_), UpgradeRequest::Range(Range::Catalog(_))) => None,
                    (Range::Catalog(params), _) => Some(catalog_name(params).to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>();

            if referenced_catalogs.iter().any(|referenced_catalog| referenced_catalog.is_none()) {
                continue;
            }

            let mut pattern_catalogs = referenced_catalogs.into_iter()
                .flatten()
                .collect::<BTreeSet<_>>();

            // Without any reference, the descriptor may still be about
            // catalog entries that nothing uses yet
            if pattern_catalogs.is_empty() && catalog.is_none() {
                let matched_catalogs = other_declarations.iter()
                    .filter(|declaration| find_request(declaration).is_some())
                    .filter_map(|declaration| match &declaration.source {
                        DeclarationSource::Catalog(name) => Some(name.clone()),
                        _ => None,
                    });

                pattern_catalogs.extend(matched_catalogs);
            }

            if pattern_catalogs.is_empty() {
                unmatched_patterns.push(pattern.clone());
            } else {
                catalog_patterns.push(pattern.clone());
                catalogs.extend(pattern_catalogs);
            }
        }

        if !unmatched_patterns.is_empty() {
            return Err(match catalog {
                Some(catalog) => Error::UnmatchedCatalogPatterns {catalog: catalog.to_string(), patterns: unmatched_patterns},
                None => Error::UnmatchedDependencyPatterns(unmatched_patterns),
            });
        }

        if !catalog_patterns.is_empty() {
            return Err(Error::CatalogDependencyPatterns {
                patterns: catalog_patterns,
                catalogs: catalogs.into_iter().collect(),
            });
        }

        Ok(())
    }

    /**
     * The patterns may only match what the workspaces of other ecosystems
     * depend on, in which case that's what the user has to be told. The
     * patterns that don't match anything at all are reported first.
     */
    fn explain_unmatched_patterns(&self, project: &Project, ecosystems: &BTreeSet<EcosystemName>, error: Error) -> Result<Error, Error> {
        let Error::UnmatchedDependencyPatterns(patterns) = &error else {
            return Ok(error);
        };

        let other_ecosystems = EcosystemName::ALL.iter().copied()
            .filter(|ecosystem| !ecosystems.contains(ecosystem))
            .collect::<BTreeSet<_>>();

        let mut idents_by_ecosystem: BTreeMap<EcosystemName, BTreeSet<Ident>>
            = BTreeMap::new();

        for declaration in Declaration::list(project, &other_ecosystems)? {
            if !matches!(declaration.source, DeclarationSource::Catalog(_)) {
                idents_by_ecosystem.entry(declaration.scope.ecosystem)
                    .or_default()
                    .insert(declaration.ident);
            }
        }

        let mut unmatched_patterns
            = Vec::new();
        let mut ecosystem_patterns
            = Vec::new();
        let mut matching_ecosystems
            = BTreeSet::new();

        for descriptor in &self.descriptors {
            let Some((ident, pattern_ecosystem, pattern)) = descriptor.name_pattern() else {
                continue;
            };

            if !patterns.contains(&pattern) {
                continue;
            }

            let pattern_ecosystems = idents_by_ecosystem.iter()
                .filter(|(ecosystem, _)| pattern_ecosystem.is_none_or(|pattern_ecosystem| pattern_ecosystem == **ecosystem))
                .filter(|(_, idents)| !LooseDescriptor::expand_ident(ident, idents).is_empty())
                .map(|(ecosystem, _)| *ecosystem)
                .collect::<Vec<_>>();

            match pattern_ecosystems.is_empty() {
                true => unmatched_patterns.push(pattern),
                false => ecosystem_patterns.push(pattern),
            }

            matching_ecosystems.extend(pattern_ecosystems);
        }

        if !unmatched_patterns.is_empty() {
            return Ok(Error::UnmatchedDependencyPatterns(unmatched_patterns));
        }

        if ecosystem_patterns.is_empty() {
            return Ok(error);
        }

        Ok(Error::UnmatchedEcosystemPatterns {
            patterns: ecosystem_patterns,
            ecosystems: matching_ecosystems.into_iter().collect(),
        })
    }

    /**
     * Return what's requested for a declaration, if anything. The last
     * matching descriptor of the command line wins.
     */
    fn find_request<'a>(requests: &'a [PackageRequest], declaration: &Declaration) -> Option<&'a UpgradeRequest> {
        requests.iter()
            .rev()
            .find(|request| request.is_about(declaration))
            .map(|request| &request.request)
    }

    async fn execute_recursive(&self) -> Result<(), Error> {
        use zpm_utils::ToFileString;

        let patterns = self.descriptors.iter()
            .map(|descriptor| match descriptor.name_pattern() {
                Some((ident, ecosystem, _)) => Ok((IdentGlob::new(&ident.to_file_string())?, ecosystem)),
                None => Ok((IdentGlob::new(&descriptor.to_file_string())?, None)),
            })
            .collect::<Result<Vec<_>, Error>>()?;

        let mut project = Project::new(None).await?;

        if self.no_time_gate {
            project.config.settings.disable_age_gate();
        }

        if self.no_trust_gate {
            project.config.settings.disable_trust_gate();
        }

        let lockfile = project.lockfile()?;

        let ecosystems
            = project.select_ecosystems(&self.ecosystems);

        // What the islands resolve isn't shared with the rest of the project
        let is_selected_tree = |island_id: Option<&str>| match island_id {
            None => ecosystems.contains(&EcosystemName::DEFAULT),
            Some(island_id) => project.island_ecosystem(island_id)
                .is_some_and(|ecosystem| ecosystems.contains(&ecosystem)),
        };

        let enforced_resolutions = lockfile.tree_descriptors(is_selected_tree)
            .filter(|descriptor| patterns.iter().any(|(pattern, ecosystem)| {
                pattern.check(&descriptor.ident) && ecosystem.is_none_or(|ecosystem| EcosystemRange::of(&descriptor.range).is_some_and(|range| range.ecosystem() == ecosystem))
            }))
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

/**
 * Write the new ranges of upgraded declarations, then run the install that
 * applies them. The resolutions computed for the new ranges are enforced,
 * so that the lockfile ends up on the versions they were resolved to (the
 * ones the user was told about) rather than on whatever it recorded for
 * them before; this is also true for ranges that didn't change.
 *
 * The files are restored if the install shows that the new ranges can't be
 * used.
 */
pub(super) async fn install_upgrades(project: &Project, changes: &[(&Declaration, Range)], resolutions: impl IntoIterator<Item = LooseResolution>, mode: Option<InstallMode>, no_time_gate: bool, no_trust_gate: bool) -> Result<(), Error> {
    let mut manifest_update
        = ManifestUpdate::new();

    Declaration::write_ranges(project, &mut manifest_update, changes)?;

    let mut project
        = Project::new(None).await?;

    if no_time_gate {
        project.config.settings.disable_age_gate();
    }

    if no_trust_gate {
        project.config.settings.disable_trust_gate();
    }

    let lockfile
        = project.lockfile()?;

    let mut enforced_resolutions
        = BTreeMap::new();

    for LooseResolution {descriptor, locator} in resolutions {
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
        //
        // The islands record the aliases, however.
        let recorded_descriptors = [Some(descriptor), aliased_descriptor].into_iter()
            .flatten()
            .collect::<Vec<_>>();

        let locked_descriptors = lockfile.all_descriptors()
            .filter(|locked| recorded_descriptors.iter().any(|recorded| is_same_dependency(locked, recorded)));

        for locked_descriptor in locked_descriptors {
            enforced_resolutions.insert(locked_descriptor.clone(), None);
        }
    }

    manifest_update.install(&mut project, RunInstallOptions {
        mode,
        enforced_resolutions,
        ..Default::default()
    }).await?;

    Ok(())
}

/// The features asked for don't change what a crate resolves to, and the
/// upgrades don't know about those of the manifests. Neither does the name of
/// the dependency, which the lockfile may have changed (cf
/// `declare_dependencies`).
fn is_same_dependency(locked: &Descriptor, recorded: &Descriptor) -> bool {
    match (&locked.range, &recorded.range) {
        (Range::Cargo(locked_range), Range::Cargo(recorded_range)) => {
            locked_range.ident.as_ref().unwrap_or(&locked.ident) == recorded_range.ident.as_ref().unwrap_or(&recorded.ident)
                && locked_range.requirement == recorded_range.requirement
                && locked_range.source.as_ref().map(|source| source.canonical()) == recorded_range.source.as_ref().map(|source| source.canonical())
        },

        _ => locked.ident == recorded.ident && locked.range == recorded.range,
    }
}
