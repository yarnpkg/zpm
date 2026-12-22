use std::collections::{BTreeMap, HashMap, HashSet};

use clipanion::cli;
use zpm_parsers::{Document, JsonDocument, Value};
use zpm_primitives::{AnonymousSemverRange, Descriptor, Ident, Range};
use zpm_semver::RangeKind;
use zpm_utils::{FromFileString, ToFileString, ToHumanString};

use crate::{
    algolia::query_algolia,
    descriptor_loose::{self, DescriptorLooseDescriptor, LooseDescriptor},
    error::Error,
    install::InstallContext,
    manifest_update::ManifestUpdate,
    project::{self, InstallMode}
};

#[derive(Clone, Debug)]
struct AddRequest {
    prod: bool,
    peer: bool,
    dev: bool,
    optional: bool,
}

async fn expand_with_types<'a>(install_context: &InstallContext<'a>, _resolve_options: &descriptor_loose::ResolveOptions, requests: Vec<(Descriptor, AddRequest)>) -> Result<Vec<(Descriptor, AddRequest)>, Error> {
    let project = install_context.project
        .expect("Project not found");

    if !project.config.settings.enable_auto_types.value {
        return Ok(requests);
    }

    let mut type_requests
        = requests.clone();

    let ident_set = requests.iter()
        .map(|(descriptor, _)| descriptor.ident.clone())
        .collect::<HashSet<_>>();

    let mut search_space
        = Vec::new();
    let mut candidate_requests
        = HashMap::new();

    'request_loop: for (descriptor, request) in &requests {
        let type_ident
            = descriptor.ident.type_ident();

        // We don't want to check for types if the dependency is being explicitly added in the same command
        if ident_set.contains(&type_ident) {
            continue;
        }

        let type_request = AddRequest {
            prod: false,
            peer: request.peer,
            dev: true,
            optional: false,
        };

        for workspace in &project.workspaces {
            let existing_target_dep
                = workspace.manifest.iter_hard_dependencies()
                    .find(|dependency| dependency.descriptor.ident == descriptor.ident);

            let Some(existing_target_dep) = existing_target_dep else {
                continue;
            };

            let matching_type_dependency
                = workspace.manifest.iter_hard_dependencies()
                    .find(|dependency| dependency.descriptor.ident == type_ident);

            let Some(matching_type_dependency) = matching_type_dependency else {
                continue;
            };

            // Only reuse the existing @types entry when the underlying package
            // hasn't changed major version. Otherwise the existing entry is
            // stale and we need to fall through to regenerate it.
            let majors_match = existing_target_dep.descriptor.range.to_semver_range()
                .and_then(|range| range.range_min().map(|v| v.major))
                .zip(descriptor.range.to_semver_range().and_then(|range| range.range_min().map(|v| v.major)))
                .map(|(existing_major, new_major)| existing_major == new_major)
                .unwrap_or(false);

            if majors_match {
                type_requests.push((matching_type_dependency.descriptor.clone(), type_request));
                continue 'request_loop;
            }
        }

        // We only want to check for types if the dependency is a semver range or a tag, since other things may not map to DefinitelyTyped
        let Some(semver_range) = descriptor.range.to_semver_range() else {
            continue;
        };

        let Some(range_min) = semver_range.range_min() else {
            continue;
        };

        let type_descriptor = Descriptor::new(
            descriptor.ident.type_ident(),
            AnonymousSemverRange {
                // TODO: We don't use `caret` here to match the Yarn Berry testsuite; we
                // should clean that up once we can afford to update the tests.
                range: zpm_semver::Range::from_file_string(&format!("^{}", range_min.major)).unwrap(),
            }.into(),
        );

        search_space.push(descriptor.ident.clone());
        candidate_requests.insert(descriptor.ident.clone(), (type_descriptor, type_request));
    }

    let type_idents
        = query_algolia(&search_space, &project.config, &project.http_client).await;

    for (ident, _) in type_idents {
        let Some((descriptor, request)) = candidate_requests.remove(&ident) else {
            continue;
        };

        // Skip the @types entry if the registry can't actually resolve it: the
        // user shouldn't see a hard failure just because we tried to be helpful.
        let loose = LooseDescriptor::Descriptor(DescriptorLooseDescriptor { descriptor: descriptor.clone() });
        if loose.resolve(install_context, _resolve_options).await.is_err() {
            continue;
        }

        type_requests.push((descriptor, request));
    }

    Ok(type_requests)
}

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
            range_kind,
            resolve_tags: !self.fixed,
            allow_reuse: true,
        };

        let package_cache
            = project.package_cache()?;

        let install_context = InstallContext::default()
            .with_package_cache(Some(&package_cache))
            .with_project(Some(&project));

        let resolutions
            = LooseDescriptor::resolve_all(&install_context, &resolve_options, &self.descriptors).await?;

        let mut requests = vec![];

        let active_workspace
            = project.active_workspace()?;

        for resolution in &resolutions {
            let mut dev = self.dev;
            let mut optional = self.optional;
            let mut prod = false;

            // FUTURE: We probably should use a similar logic as for the dev/optional/prod flags, where
            // we check if the dependency is already listed in the manifest, and if so, we set the flag
            // to true. But since we always set peer dependencies to `*` at the moment, it's not very
            // useful. In the future I'd like to instead set it to the current major/rc.
            let peer = self.peer;

            // Same as `--dev`, except that the dependencies already listed in another field stay there
            if self.prefer_dev && !optional
                && !active_workspace.manifest.remote.dependencies.contains_key(&resolution.descriptor.ident)
                && !active_workspace.manifest.remote.optional_dependencies.contains_key(&resolution.descriptor.ident) {
                dev = true;
            }

            if !dev && !optional && !peer {
                if active_workspace.manifest.dev_dependencies.contains_key(&resolution.descriptor.ident) {
                    dev = true;
                }
                if active_workspace.manifest.remote.optional_dependencies.contains_key(&resolution.descriptor.ident) {
                    optional = true;
                }
                if !dev && !optional && !peer {
                    prod = true;
                }
            }

            requests.push((resolution.descriptor.clone(), AddRequest {
                prod, peer, dev, optional
            }));
        }

        let requests
            = expand_with_types(&install_context, &resolve_options, requests).await?;

        let manifest_path = active_workspace.path
            .with_join_str(project::MANIFEST_NAME);

        let manifest_content = manifest_path
            .fs_read_prealloc()?;

        let mut document
            = JsonDocument::new(manifest_content)?;

        for (descriptor, request) in &requests {
            if request.dev && active_workspace.manifest.remote.dependencies.contains_key(&descriptor.ident) {
                return Err(Error::ConflictingOptions(format!("{} is already listed as a regular dependency of this workspace", descriptor.ident.to_print_string())));
            }

            if request.optional && active_workspace.manifest.remote.dependencies.contains_key(&descriptor.ident) {
                return Err(Error::ConflictingOptions(format!("{} is already listed as an regular dependency of this workspace", descriptor.ident.to_print_string())));
            }

            if request.peer && active_workspace.manifest.remote.dependencies.contains_key(&descriptor.ident) {
                return Err(Error::ConflictingOptions(format!("{} is already listed as a regular dependency of this workspace", descriptor.ident.to_print_string())));
            }

            if request.prod && active_workspace.manifest.remote.peer_dependencies.contains_key(&descriptor.ident) {
                return Err(Error::ConflictingOptions(format!("{} is already listed as a peer dependency of this workspace", descriptor.ident.to_print_string())));
            }

            // A dependency that's already listed is upgraded in place; the
            // patch it may be declared with must keep being applied
            let range_replacing = |existing_dependencies: &BTreeMap<Ident, Descriptor>| {
                let range
                    = descriptor.range.to_anonymous_range();

                match existing_dependencies.get(&descriptor.ident) {
                    Some(existing_descriptor) => range.replacing(&existing_descriptor.range),
                    None => range,
                }
            };

            if request.dev {
                document.set_path(
                    &zpm_parsers::Path::from_segments(vec!["devDependencies".to_string(), descriptor.ident.to_file_string()]),
                    Value::String(range_replacing(&active_workspace.manifest.dev_dependencies).to_file_string()),
                )?;
            }

            if request.optional {
                document.set_path(
                    &zpm_parsers::Path::from_segments(vec!["optionalDependencies".to_string(), descriptor.ident.to_file_string()]),
                    Value::String(range_replacing(&active_workspace.manifest.remote.optional_dependencies).to_file_string()),
                )?;
            }

            if request.peer {
                // Catalog references are kept as-is, as they're resolved
                // into the catalog's range at install time
                let peer_range = match &descriptor.range {
                    Range::Catalog(_) => descriptor.range.to_file_string(),
                    _ => "*".to_string(),
                };

                document.set_path(
                    &zpm_parsers::Path::from_segments(vec!["peerDependencies".to_string(), descriptor.ident.to_file_string()]),
                    Value::String(peer_range),
                )?;
            }

            if request.prod {
                document.set_path(
                    &zpm_parsers::Path::from_segments(vec!["dependencies".to_string(), descriptor.ident.to_file_string()]),
                    Value::String(range_replacing(&active_workspace.manifest.remote.dependencies).to_file_string()),
                )?;
            }
        }

        let mut manifest_update
            = ManifestUpdate::new();

        manifest_update
            .write(&manifest_path, &document.input)?;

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
