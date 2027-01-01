//! What the commands do to the `package.json` files, which every linker
//! reads but Cargo's.

use std::collections::{BTreeMap, HashMap, HashSet};

use wax::{Glob, Program};
use zpm_parsers::{Document, JsonDocument, Value};
use zpm_primitives::{AnonymousSemverRange, Descriptor, EcosystemName, Ident, PeerRange, Range};
use zpm_utils::{FromFileString, Path, ToFileString, ToHumanString};

use crate::{
    algolia::query_algolia,
    declarations::{Declaration, DeclarationSource},
    descriptor_loose::{self, DescriptorLooseDescriptor, LooseDescriptor, LooseResolution},
    ecosystems::EcosystemExt,
    error::Error,
    install::InstallContext,
    island::{ResolvedIsland, normalize_workspace_dependencies},
    manifests::{AddOptions, DeclaredDependency, DependencyKind, ManifestFormat, ManifestKind, WorkspaceDependencies},
    manifest_update::ManifestUpdate,
    manifest::{HardDependencyKind, Manifest},
    project::{MANIFEST_NAME, Project, Workspace},
};

impl ManifestFormat for Manifest {
    const KIND: ManifestKind = ManifestKind::PackageJson;
    const FILE_NAME: &'static str = MANIFEST_NAME;

    type Island = ();

    fn describe_island(_project: &Project, _island_id: &str, _workspaces: &[&Workspace]) -> Result<(), Error> {
        Ok(())
    }

    /// The dependencies and, unless they're pruned, the development ones,
    /// with the engines of the island's own version files.
    fn island_dependencies(&self, ctx: &InstallContext<'_>, island: &ResolvedIsland, _described: &(), workspace: &Workspace) -> Result<WorkspaceDependencies, Error> {
        let mut deps
            = self.remote.dependencies.clone();

        if !ctx.prune_dev_dependencies {
            for (ident, descriptor) in &self.dev_dependencies {
                deps.insert(ident.clone(), descriptor.clone());
            }

            // The engines of the island's own version files are development
            // dependencies of its workspaces, whose binaries then take
            // precedence over those of the engines of the project
            if let Some(engines) = ctx.project.and_then(|project| project.island_engines.get(&island.id)) {
                for descriptor in engines.descriptors() {
                    let is_declared
                        = self.iter_hard_dependencies().any(|dependency| dependency.ident == &descriptor.ident);

                    if !is_declared {
                        deps.insert(descriptor.ident.clone(), descriptor);
                    }
                }
            }
        }

        Ok(WorkspaceDependencies {
            normalized: normalize_workspace_dependencies(ctx, workspace, &deps)?,
            declared: Some(deps),
            requirements: None,
        })
    }

    fn dependencies(&self) -> Vec<DeclaredDependency> {
        self.iter_hard_dependencies()
            .map(|dependency| DeclaredDependency {
                kind: match dependency.kind {
                    HardDependencyKind::Dependency => DependencyKind::Regular,
                    HardDependencyKind::OptionalDependency => DependencyKind::Optional,
                    HardDependencyKind::DevDependency => DependencyKind::Dev,
                },
                descriptor: dependency.descriptor.clone(),
            })
            .collect()
    }

    fn peer_dependencies(&self) -> Vec<(Ident, PeerRange)> {
        self.iter_peer_dependencies()
            .map(|dependency| (dependency.ident.clone(), dependency.range.clone()))
            .collect()
    }

    /// Their regular dependencies only, never their development ones (as for
    /// uv's editable path dependencies); none when the island leaves them to
    /// their own tree.
    fn foreign_dependencies(&self, ctx: &InstallContext<'_>, workspace: &Workspace) -> Result<BTreeMap<Ident, Descriptor>, Error> {
        if ctx.leaf_workspaces.contains(&workspace.name) {
            return Ok(BTreeMap::new());
        }

        normalize_workspace_dependencies(ctx, workspace, &self.remote.dependencies)
    }

    async fn add_dependencies(&self, context: &InstallContext<'_>, workspace: &Workspace, descriptors: &[LooseDescriptor], options: &AddOptions, manifest_update: &mut ManifestUpdate) -> Result<Vec<LooseResolution>, Error> {
        let manifest_path = workspace.path
            .with_join_str(MANIFEST_NAME);

        if let Some(descriptor) = descriptors.iter().find(|descriptor| descriptor.is_crate()) {
            return Err(unsupported_crate(descriptor.to_print_string(), &manifest_path));
        }

        let resolutions
            = LooseDescriptor::resolve_all(context, &options.resolve_options, descriptors).await?;

        let mut requests = vec![];

        for resolution in &resolutions {
            let mut dev = options.dev;
            let mut optional = options.optional;
            let mut prod = false;

            // FUTURE: We probably should use a similar logic as for the dev/optional/prod flags, where
            // we check if the dependency is already listed in the manifest, and if so, we set the flag
            // to true. But since we always set peer dependencies to `*` at the moment, it's not very
            // useful. In the future I'd like to instead set it to the current major/rc.
            let peer = options.peer;

            if !dev && !optional && !peer {
                if self.dev_dependencies.contains_key(&resolution.descriptor.ident) {
                    dev = true;
                }
                if self.remote.optional_dependencies.contains_key(&resolution.descriptor.ident) {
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
            = expand_with_types(context, &options.resolve_options, requests).await?;

        let manifest_content = manifest_path
            .fs_read_prealloc()?;

        let mut document
            = JsonDocument::new(manifest_content)?;

        for (descriptor, request) in &requests {
            if request.dev && self.remote.dependencies.contains_key(&descriptor.ident) {
                return Err(Error::ConflictingOptions(format!("{} is already listed as a regular dependency of this workspace", descriptor.ident.to_print_string())));
            }

            if request.optional && self.remote.dependencies.contains_key(&descriptor.ident) {
                return Err(Error::ConflictingOptions(format!("{} is already listed as an regular dependency of this workspace", descriptor.ident.to_print_string())));
            }

            if request.peer && self.remote.dependencies.contains_key(&descriptor.ident) {
                return Err(Error::ConflictingOptions(format!("{} is already listed as a regular dependency of this workspace", descriptor.ident.to_print_string())));
            }

            if request.prod && self.remote.peer_dependencies.contains_key(&descriptor.ident) {
                return Err(Error::ConflictingOptions(format!("{} is already listed as a peer dependency of this workspace", descriptor.ident.to_print_string())));
            }

            // A dependency that's already listed is upgraded in place; the
            // patch it may be declared with must keep being applied
            let range_replacing = |existing_dependencies: &BTreeMap<Ident, Descriptor>| {
                let ecosystem
                    = options.resolve_options.scope.ecosystem;

                match existing_dependencies.get(&descriptor.ident) {
                    Some(existing_descriptor) => ecosystem.declare_range(&descriptor.range, Some(&existing_descriptor.unpatched().range)).replacing(&existing_descriptor.range),
                    None => ecosystem.declare_range(&descriptor.range, None),
                }
            };

            if request.dev {
                document.set_path(
                    &zpm_parsers::Path::from_segments(vec!["devDependencies".to_string(), descriptor.ident.to_file_string()]),
                    Value::String(range_replacing(&self.dev_dependencies).to_file_string()),
                )?;
            }

            if request.optional {
                document.set_path(
                    &zpm_parsers::Path::from_segments(vec!["optionalDependencies".to_string(), descriptor.ident.to_file_string()]),
                    Value::String(range_replacing(&self.remote.optional_dependencies).to_file_string()),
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
                    Value::String(range_replacing(&self.remote.dependencies).to_file_string()),
                )?;
            }
        }

        manifest_update
            .write(&manifest_path, &document.input)?;

        Ok(resolutions)
    }

    fn declarations(&self, project: &Project, workspace: &Workspace) -> Result<Vec<Declaration>, Error> {
        let manifest_path
            = workspace.manifest_path();

        let scope
            = project.dependency_scope(workspace);

        let declarations = self.iter_hard_dependencies().map(|dependency| Declaration {
            source: DeclarationSource::Manifest(dependency.kind),
            workspace: Some(workspace.name.clone()),
            file_path: manifest_path.clone(),
            field_path: zpm_parsers::Path::from_segments(vec![dependency.kind.to_str().to_string(), dependency.ident.to_file_string()]),
            ident: dependency.ident.clone(),
            range: dependency.descriptor.range.clone(),
            scope: scope.clone(),
        });

        Ok(declarations.collect())
    }

    fn write_ranges(&self, manifest_update: &mut ManifestUpdate, manifest_path: &Path, changes: &[&(&Declaration, Range)]) -> Result<(), Error> {
        for (declaration, range) in changes {
            if matches!(range, Range::Cargo(_) | Range::CargoGit(_)) && !matches!(declaration.range, Range::Cargo(_) | Range::CargoGit(_)) {
                return Err(unsupported_crate(Descriptor::new(declaration.ident.clone(), range.clone()).to_print_string(), manifest_path));
            }
        }

        let manifest_content = manifest_path
            .fs_read_prealloc()?;

        let mut document
            = JsonDocument::new(manifest_content)?;

        for (declaration, range) in changes {
            document.update_path(
                &declaration.field_path,
                Value::String(range.to_file_string()),
            )?;
        }

        manifest_update
            .write(manifest_path, &document.input)?;

        Ok(())
    }

    fn remove_dependencies(&self, project: &Project, workspace: &Workspace, patterns: &[&Glob<'_>], manifest_update: &mut ManifestUpdate) -> Result<(), Error> {
        let all_dependencies = dependency_names(self)
            .collect::<HashSet<_>>();

        let mut removed_dependencies = all_dependencies.into_iter()
            .filter(|ident| patterns.iter().any(|glob| glob.is_match(ident.as_str())))
            .cloned()
            .collect::<Vec<_>>();

        if project.config.settings.enable_auto_types.value {
            removed_dependencies = removed_dependencies.into_iter()
                .flat_map(|ident| vec![ident.type_ident(), ident])
                .collect::<Vec<_>>();
        }

        let manifest_path = workspace.path
            .with_join_str(MANIFEST_NAME);

        let manifest_content = manifest_path
            .fs_read_prealloc()?;

        let mut document
            = JsonDocument::new(manifest_content)?;

        for ident in removed_dependencies.iter() {
            document.set_path(
                &zpm_parsers::Path::from_segments(vec!["dependencies".to_string(), ident.to_file_string()]),
                Value::Undefined,
            )?;

            document.set_path(
                &zpm_parsers::Path::from_segments(vec!["optionalDependencies".to_string(), ident.to_file_string()]),
                Value::Undefined,
            )?;

            document.set_path(
                &zpm_parsers::Path::from_segments(vec!["peerDependencies".to_string(), ident.to_file_string()]),
                Value::Undefined,
            )?;

            document.set_path(
                &zpm_parsers::Path::from_segments(vec!["devDependencies".to_string(), ident.to_file_string()]),
                Value::Undefined,
            )?;
        }

        manifest_update
            .write(&manifest_path, &document.input)?;

        Ok(())
    }
}


/// The names of the dependencies of the package.json, whatever their kind.
fn dependency_names(manifest: &Manifest) -> impl Iterator<Item = &Ident> {
    manifest.remote.dependencies.keys()
        .chain(manifest.remote.optional_dependencies.keys())
        .chain(manifest.remote.peer_dependencies.keys())
        .chain(manifest.dev_dependencies.keys())
}

fn unsupported_crate(descriptor: String, manifest_path: &Path) -> Error {
    Error::UnsupportedManifestDependency(
        descriptor,
        manifest_path.clone(),
        "crates can only be added to the Cargo.toml of a workspace that's in an island using the cargo linker".to_string(),
    )
}

#[derive(Clone, Debug)]
struct AddRequest {
    prod: bool,
    peer: bool,
    dev: bool,
    optional: bool,
}

async fn expand_with_types<'a>(install_context: &InstallContext<'a>, resolve_options: &descriptor_loose::ResolveOptions, requests: Vec<(Descriptor, AddRequest)>) -> Result<Vec<(Descriptor, AddRequest)>, Error> {
    let project = install_context.project
        .expect("Project not found");

    // Only the packages of npm have their types published on their own
    if !project.config.settings.enable_auto_types.value || resolve_options.scope.ecosystem != EcosystemName::Npm {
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

        for manifest in project.workspaces.iter().filter_map(|workspace| workspace.package_json()) {
            let existing_target_dep
                = manifest.iter_hard_dependencies()
                    .find(|dependency| dependency.descriptor.ident == descriptor.ident);

            let Some(existing_target_dep) = existing_target_dep else {
                continue;
            };

            let matching_type_dependency
                = manifest.iter_hard_dependencies()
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
        if loose.resolve(install_context, resolve_options).await.is_err() {
            continue;
        }

        type_requests.push((descriptor, request));
    }

    Ok(type_requests)
}
