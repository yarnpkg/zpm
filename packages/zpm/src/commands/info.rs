use std::collections::{BTreeMap, BTreeSet};

use clipanion::cli;
use indexmap::IndexMap;
use serde::Serialize;
use zpm_primitives::{DescriptorResolution, IdentResolution, Locator, Reference, ReferenceFilter};
use zpm_utils::{tree, AbstractValue, ToFileString, ToHumanString, Unit};

use crate::{
    cache::CompositeCache, error::Error, install::InstallState, project::{Project, Workspace}, resolvers::Resolution, sbom::{self, SbomFormat}, tree_resolver::ResolutionTree
};

/// A package that depends on the one described, along with the island it
/// does so in: each island has its own tree, in which a package can have
/// other dependencies (cf `InstallState::resolution_trees`). Nothing is said
/// for the tree of the workspaces outside of the islands.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct Dependent {
    locator: Locator,

    #[serde(skip_serializing_if = "Option::is_none")]
    island: Option<String>,
}

impl ToHumanString for Dependent {
    fn to_print_string(&self) -> String {
        match &self.island {
            Some(island) => format!("{} (island {})", self.locator.to_print_string(), island),
            None => self.locator.to_print_string(),
        }
    }
}

/// The packages each tree of the project is responsible for (cf
/// `InstallState::owned_resolutions`), by locator. A package can be in
/// several trees, with other dependencies in each.
struct OwnedResolutions<'a> {
    by_locator: BTreeMap<&'a Locator, Vec<(usize, &'a ResolutionTree, &'a Resolution)>>,
}

impl<'a> OwnedResolutions<'a> {
    fn new(install_state: &'a InstallState) -> Self {
        let mut by_locator: BTreeMap<_, Vec<_>>
            = BTreeMap::new();

        for (tree_idx, tree, resolution) in install_state.owned_resolutions() {
            by_locator.entry(&resolution.locator).or_default().push((tree_idx, tree, resolution));
        }

        Self {by_locator}
    }

    /// Looks for the first of the given packages that's in the given tree
    /// (an index in `InstallState::resolution_trees`), then for the first
    /// that's in any other tree.
    fn find(&self, preferred_tree_idx: usize, locators: &[&Locator]) -> Option<(&'a ResolutionTree, &'a Resolution)> {
        let entries = locators.iter()
            .filter_map(|locator| self.by_locator.get(*locator))
            .flatten();

        entries.clone()
            .find(|(tree_idx, _, _)| *tree_idx == preferred_tree_idx)
            .or_else(|| entries.min_by_key(|(tree_idx, _, _)| *tree_idx))
            .map(|(_, tree, resolution)| (*tree, *resolution))
    }
}

/// Inspect packages in the project dependency tree
///
/// This command prints information about packages matching the specified patterns.
///
/// By default, if the locator reference is missing, Yarn prints information about matching direct dependencies of the package for the active
/// workspace. To instead print all versions of the package that are direct dependencies of any workspace, use the `-A,--all` flag. Add
/// `-R,--recursive` to also report transitive dependencies.
///
/// Some fields will be hidden by default in order to keep the output readable, but can be selectively displayed by using additional options
/// (`--dependents`, `--manifest`, `--virtuals`, ...) described in the option descriptions.
///
/// With `--virtuals`, each instance of a package lists what it gets for its peer dependencies: the package that provides it, `✘` when
/// nothing provides a peer dependency the package requires, and `not provided (optional)` when nothing provides an optional one. The latter
/// includes the `@types` package of each peer dependency, which Yarn adds as an optional peer dependency so that the package can use
/// those types when its parent has them.
///
/// This command only prints information directly related to selected packages. To understand why a package is installed, use `yarn why`.
///
/// With `--sbom`, Yarn instead prints a Software Bill of Materials of the active workspace (or of the whole project with `-A,--all`): a
/// JSON document listing each package it depends on (directly or not) with its version, license and Package URL, along with the
/// dependencies between them, which vulnerability scanners and license compliance tools can consume. The `--format` option selects the
/// format of the document: `cyclonedx` (CycloneDX 1.6, the default) or `spdx` (SPDX 2.3). Packages only needed by development dependencies
/// are marked as such (`excluded` scope in CycloneDX, `DEV_DEPENDENCY_OF` relationships in SPDX). Set the `SOURCE_DATE_EPOCH` environment
/// variable to generate a reproducible document.
///
/// ## Examples
///
/// Show information about Lodash
///
/// `yarn info lodash`
///
/// Show the workspaces and packages that depend on Lodash
///
/// `yarn info lodash --dependents`
///
/// Show all versions of React used as direct dependencies by any workspace
///
/// `yarn info react -A`
///
/// List the names of all the packages in the project
///
/// `yarn info -AR --name-only`
///
/// Generate a CycloneDX SBOM of the active workspace
///
/// `yarn info --sbom > sbom.cdx.json`
///
/// Generate an SPDX SBOM of the whole project
///
/// `yarn info -A --sbom --format=spdx > sbom.spdx.json`
///
#[cli::command]
#[cli::path("info")]
#[cli::category("Dependency management")]
#[cli::usage(r#"
This command prints various information related to the specified packages, accepting glob patterns.

By default, if the locator reference is missing, Yarn prints information about matching direct dependencies of the package for the active workspace. To instead print all versions of the package that are direct dependencies of any workspace, use the `-A,--all` flag. Add `-R,--recursive` to also report transitive dependencies.

Some fields will be hidden by default in order to keep the output readable, but can be selectively displayed by using additional options (`--dependents`, `--manifest`, `--virtuals`, ...) described in the option descriptions.

With `--virtuals`, each instance of a package lists what it gets for its peer dependencies: the package that provides it, `✘` when nothing provides a peer dependency the package requires, and `not provided (optional)` when nothing provides an optional one. The latter includes the `@types` package of each peer dependency, which Yarn adds as an optional peer dependency so that the package can use those types when its parent has them.

With `--dependents`, a dependent found in the tree of an island (`unstableIslands`) is followed by the name of that island: each island resolves its dependencies on its own, so a package can depend on another version in each.

Note that this command will only print the information directly related to the selected packages - if you wish to know why the package is there in the first place, use `yarn why` which will do just that (it also provides a `-R,--recursive` flag that may be of some help).

With `--sbom`, Yarn instead prints a Software Bill of Materials of the active workspace (or of the whole project with `-A,--all`): a JSON document listing each package it depends on (directly or not) with its version, license and Package URL, along with the dependencies between them, which vulnerability scanners and license compliance tools can consume. The `--format` option selects the format of the document: `cyclonedx` (CycloneDX 1.6, the default) or `spdx` (SPDX 2.3). Packages only needed by development dependencies are marked as such (`excluded` scope in CycloneDX, `DEV_DEPENDENCY_OF` relationships in SPDX). Set the `SOURCE_DATE_EPOCH` environment variable to generate a reproducible document.
"#)]
pub struct Info {
    /// Print versions of a package from the whole project
    #[cli::option("-A,--all", default = false)]
    all: bool,

    /// Print information for all packages, including transitive dependencies
    #[cli::option("-R,--recursive", default = false)]
    recursive: bool,

    /// Extra data sections to include
    #[cli::option("-X,--extra", default = Vec::new())]
    extra: Vec<String>,

    /// Print information about the cache entry of a package (path, size, checksum)
    #[cli::option("--cache", default = false)]
    cache: bool,

    /// Print all dependents for each matching package
    #[cli::option("--dependents", default = false)]
    dependents: bool,

    /// Print data obtained by looking at the package archive (license, homepage, ...)
    #[cli::option("--manifest", default = false)]
    manifest: bool,

    /// Only print the name for the matching packages
    #[cli::option("--name-only", default = false)]
    name_only: bool,

    /// Print each instance of the virtual packages
    #[cli::option("--virtuals", default = false)]
    virtuals: bool,

    /// Format the output as an NDJSON stream
    #[cli::option("--json", default = false)]
    json: bool,

    /// Print a Software Bill of Materials of the dependency tree
    #[cli::option("--sbom", default = false)]
    sbom: bool,

    /// Format of the Software Bill of Materials (cyclonedx or spdx)
    #[cli::option("--format")]
    format: Option<SbomFormat>,

    /// Package patterns to match
    patterns: Vec<ReferenceFilter>,
}

impl Info {
    pub async fn execute(&self) -> Result<(), Error> {
        if self.sbom {
            return self.execute_sbom().await;
        }

        if self.format.is_some() {
            return Err(Error::ConflictingOptions("--format requires --sbom".to_string()));
        }

        let mut project = Project::new(None).await?;

        let active_workspace_idx = if !self.all {
            match project.active_workspace_idx() {
                Ok(idx) => Some(idx),
                Err(_) => return Err(Error::ProjectNotFound(project.shell_cwd.clone())),
            }
        } else {
            None
        };

        project
            .lazy_install().await?;

        let package_cache
            = project.package_cache()?;

        let mut extra_set
            = BTreeSet::new();

        for extra in &self.extra {
            extra_set.insert(extra.as_str());
        }

        if self.cache {
            extra_set.insert("cache");
        }

        if self.dependents {
            extra_set.insert("dependents");
        }

        if self.manifest {
            extra_set.insert("manifest");
        }

        let filter
            = self.get_filter()?;
        let selection
            = self.extract_selection(&project, active_workspace_idx, filter)?;

        if selection.is_empty() {
            return Err(Error::ConflictingOptions("No package matched your request".to_string()));
        }

        let dependent_map
            = self.build_dependent_map(&project, &selection)?;
        let virtual_map
            = self.build_virtual_map(&project, &selection)?;

        let install_state
            = project.install_state.as_ref()
                .ok_or(Error::InstallStateNotFound)?;

        let owned_resolutions
            = OwnedResolutions::new(install_state);

        // A package can be in several trees, with other dependencies in
        // each (cf `InstallState::resolution_trees`); it's described as it
        // is in the tree of the active workspace when it's there
        let preferred_tree_idx = active_workspace_idx
            .filter(|_| !self.all)
            .map(|idx| install_state.workspace_resolution_tree_index(&project.workspaces[idx].name))
            .unwrap_or_default();

        let mut root_children
            = vec![];

        for locator in selection {
            let virtual_instances
                = virtual_map.get(&locator);

            root_children.push(self.generate_info_node(
                &package_cache,
                install_state,
                &owned_resolutions,
                preferred_tree_idx,
                &dependent_map,
                &virtual_map,
                locator,
            ));

            if self.virtuals {
                if let Some(virtual_instances) = virtual_instances {
                    for virtual_instance in virtual_instances {
                        root_children.push(self.generate_vinfo_virtual_node(&owned_resolutions, preferred_tree_idx, &dependent_map, virtual_instance));
                    }
                }
            }
        }

        let root_node = tree::Node {
            label: None,
            value: None,
            children: Some(tree::TreeNodeChildren::Vec(root_children)),
        };

        let rendering
            = tree::TreeRenderer::new()
                .render(&root_node, self.json);

        print!("{}", rendering);

        Ok(())
    }

    fn generate_info_node(&self, package_cache: &CompositeCache, install_state: &InstallState, owned_resolutions: &OwnedResolutions<'_>, preferred_tree_idx: usize, dependent_map: &BTreeMap<Locator, BTreeSet<Dependent>>, virtual_map: &BTreeMap<Locator, BTreeSet<Locator>>, locator: Locator) -> tree::Node<'_> {
        let mut children
            = IndexMap::new();

        let virtual_instances
            = virtual_map.get(&locator)
                .map(|instances| instances.iter().map(|instance| instance.clone()).collect::<Vec<_>>())
                .unwrap_or_default();

        if !self.name_only {
            // A workspace is described as it is in the tree it gets its
            // dependencies from, whoever asks
            let description_tree_idx = install_state.locator_resolution_tree_index(&locator)
                .unwrap_or(preferred_tree_idx);

            // The virtual instances are the ones with the peer dependencies
            // resolved; they come from every tree, so we look for one that's
            // in the tree the package is described from before any other
            let candidates = virtual_instances.iter()
                .chain(std::iter::once(&locator))
                .collect::<Vec<_>>();

            let (resolution_tree, resolution)
                = owned_resolutions.find(description_tree_idx, &candidates)
                    .unwrap_or_else(|| panic!("Expected {} to be in the resolution tree", locator.to_file_string()));

            children.insert("Version".to_string(), tree::Node {
                label: Some("Version".to_string()),
                value: Some(AbstractValue::new(resolution.version.clone())),
                children: None,
            });

            if virtual_instances.len() > 0 {
                children.insert("Instances".to_string(), tree::Node {
                    label: Some("Instances".to_string()),
                    value: Some(AbstractValue::new(virtual_instances.len())),
                    children: None,
                });
            }

            if self.cache {
                let cache_path
                    = package_cache.key_path(&locator, ".zip");

                let cache_size = cache_path
                    .fs_metadata()
                    .ok()
                    .map(|metadata| metadata.len());

                let mut cache_children = vec![
                    tree::Node {
                        label: Some("Path".to_string()),
                        value: Some(AbstractValue::new(cache_path)),
                        children: None,
                    },
                ];

                if let Some(cache_size) = cache_size {
                    cache_children.push(tree::Node {
                        label: Some("Size".to_string()),
                        value: Some(AbstractValue::new(Unit::bytes(cache_size))),
                        children: None,
                    });
                }

                children.insert("Cache".to_string(), tree::Node {
                    label: Some("Cache".to_string()),
                    value: None,
                    children: Some(tree::TreeNodeChildren::Vec(cache_children)),
                });
            }

            let dep_children
                = resolution.dependencies.values()
                    .filter(|descriptor| !resolution.peer_dependencies.contains_key(&descriptor.ident))
                    .map(|descriptor| (descriptor, &resolution_tree.descriptor_to_locator[descriptor]))
                    .map(|(descriptor, locator)| {
                        // The descriptors are always reported as seen by the base package, but
                        // the locators keep their virtual instances when `--virtuals` is set.
                        if self.virtuals {
                            DescriptorResolution::new(descriptor.physical_descriptor(), locator.clone())
                        } else {
                            DescriptorResolution::new(descriptor.physical_descriptor(), locator.physical_locator())
                        }
                    })
                    .map(|descriptor_resolution| tree::Node::new_value(descriptor_resolution))
                    .collect::<Vec<_>>();

            if dep_children.len() > 0 {
                children.insert("Dependencies".to_string(), tree::Node {
                    label: Some("Dependencies".to_string()),
                    value: None,
                    children: Some(tree::TreeNodeChildren::Vec(dep_children)),
                });
            }

            if self.dependents {
                if let Some(dependents) = dependent_map.get(&locator) {
                    let dependent_nodes
                        = dependents
                            .iter()
                            .map(|dependent| tree::Node::new_value(dependent.clone()))
                            .collect::<Vec<_>>();

                    if dependent_nodes.len() > 0 {
                        children.insert("Dependents".to_string(), tree::Node {
                            label: Some("Dependents".to_string()),
                            value: None,
                            children: Some(tree::TreeNodeChildren::Vec(dependent_nodes)),
                        });
                    }
                }
            }
        }

        tree::Node {
            label: None,
            value: Some(AbstractValue::new(locator)),
            children: Some(tree::TreeNodeChildren::Map(children)),
        }
    }

    fn generate_vinfo_virtual_node(&self, owned_resolutions: &OwnedResolutions<'_>, preferred_tree_idx: usize, dependent_map: &BTreeMap<Locator, BTreeSet<Dependent>>, virtual_instance: &Locator) -> tree::Node<'_> {
        let mut children
            = IndexMap::new();

        let (resolution_tree, resolution)
            = owned_resolutions.find(preferred_tree_idx, &[virtual_instance])
                .expect("Expected the locator to be in the resolution tree");

        children.insert("Version".to_string(), tree::Node {
            label: Some("Version".to_string()),
            value: Some(AbstractValue::new(resolution.version.clone())),
            children: None,
        });

        let mut peer_dependencies_children
            = vec![];

        for ident in resolution.peer_dependencies.keys() {
            let dependency
                = resolution.dependencies.get(ident);

            let locator = dependency
                .map(|descriptor| resolution_tree.descriptor_to_locator[descriptor].clone());

            let is_optional
                = resolution.optional_peer_dependencies.contains(ident);

            peer_dependencies_children.push(tree::Node {
                label: None,
                value: Some(AbstractValue::new(IdentResolution::new(ident.clone(), locator.clone(), is_optional))),
                children: None,
            });
        }

        children.insert("Peer dependencies".to_string(), tree::Node {
            label: Some("Peer dependencies".to_string()),
            value: None,
            children: Some(tree::TreeNodeChildren::Vec(peer_dependencies_children)),
        });

        if self.dependents {
            if let Some(dependents) = dependent_map.get(virtual_instance) {
                let dependent_nodes
                    = dependents
                        .iter()
                        .map(|dependent| tree::Node::new_value(dependent.clone()))
                        .collect::<Vec<_>>();

                if dependent_nodes.len() > 0 {
                    children.insert("Dependents".to_string(), tree::Node {
                        label: Some("Dependents".to_string()),
                        value: None,
                        children: Some(tree::TreeNodeChildren::Vec(dependent_nodes)),
                    });
                }
            }
        }

        tree::Node {
            label: None,
            value: Some(AbstractValue::new(virtual_instance.clone())),
            children: Some(tree::TreeNodeChildren::Map(children)),
        }
    }

    async fn execute_sbom(&self) -> Result<(), Error> {
        // The document always describes the whole dependency tree of the
        // selected workspaces, in a fixed format
        let incompatible_options = [
            ("-R,--recursive", self.recursive),
            ("-X,--extra", !self.extra.is_empty()),
            ("--cache", self.cache),
            ("--dependents", self.dependents),
            ("--manifest", self.manifest),
            ("--name-only", self.name_only),
            ("--virtuals", self.virtuals),
            ("--json", self.json),
        ];

        for (name, is_set) in incompatible_options {
            if is_set {
                return Err(Error::ConflictingOptions(format!("--sbom can't be combined with {}", name)));
            }
        }

        if !self.patterns.is_empty() {
            return Err(Error::ConflictingOptions("--sbom can't be combined with package patterns; it always describes the whole dependency tree".to_string()));
        }

        let source_date_epoch
            = std::env::var("SOURCE_DATE_EPOCH").ok();

        let (timestamp, reproducible)
            = sbom::document_timestamp(source_date_epoch.as_deref())?;

        let mut project
            = Project::new(None).await?;

        if !self.all && project.active_workspace_idx().is_err() {
            return Err(Error::ProjectNotFound(project.shell_cwd.clone()));
        }

        project
            .lazy_install().await?;

        let sbom = sbom::collect::collect(&project, sbom::collect::CollectOptions {
            all: self.all,
            tool_version: zpm_switch::get_bin_version(),
            timestamp,
            reproducible,
        }).await?;

        print!("{}", sbom.render(self.format.unwrap_or_default())?);

        Ok(())
    }

    fn extract_selection(&self, project: &Project, active_workspace_idx: Option<usize>, filter: impl Fn(&Locator) -> bool) -> Result<BTreeSet<Locator>, Error> {
        if self.all {
            if self.recursive {
                return Ok(self.extract_packages_from_project(project, filter)?);
            } else {
                return Ok(self.extract_packages_from_project_dependencies(project, filter)?);
            }
        }

        let active_workspace_idx = active_workspace_idx
            .ok_or_else(|| Error::ProjectNotFound(project.shell_cwd.clone()))?;

        let workspace
            = &project.workspaces[active_workspace_idx];

        if self.recursive {
            Ok(self.extract_packages_from_recursive_traversal(project, &workspace, filter)?)
        } else {
            Ok(self.extract_packages_from_workspace_dependencies(project, &workspace, filter)?)
        }
    }

    fn extract_packages_from_project(&self, project: &Project, filter: impl Fn(&Locator) -> bool) -> Result<BTreeSet<Locator>, Error> {
        let install_state
            = project.install_state.as_ref()
                .ok_or(Error::InstallStateNotFound)?;

        let selection
            = install_state.owned_resolutions().into_iter()
                .map(|(_, _, resolution)| resolution.locator.physical_locator())
                .filter(filter)
                .collect::<BTreeSet<_>>();

        Ok(selection)
    }

    fn extract_packages_from_project_dependencies(&self, project: &Project, filter: impl Fn(&Locator) -> bool) -> Result<BTreeSet<Locator>, Error> {
        let mut selection
            = BTreeSet::new();

        for workspace in &project.workspaces {
            selection.extend(self.extract_packages_from_workspace_dependencies(project, workspace, &filter)?);
        }

        Ok(selection)
    }

    fn extract_packages_from_workspace_dependencies(&self, project: &Project, workspace: &Workspace, filter: impl Fn(&Locator) -> bool) -> Result<BTreeSet<Locator>, Error> {
        let install_state
            = project.install_state.as_ref()
                .ok_or(Error::InstallStateNotFound)?;

        // The workspace lists its dependencies in the tree it gets them from
        let tree_idx
            = install_state.workspace_resolution_tree_index(&workspace.name);

        let resolution_tree
            = install_state.workspace_resolution_tree(&workspace.name);

        let workspace_resolution
            = resolution_tree.locator_resolutions
                .get(&workspace.locator())
                .expect("Expected the workspace to be in the resolution tree");

        let selection
            = workspace_resolution.dependencies.values()
                .map(|descriptor| resolution_tree.descriptor_to_locator.get(descriptor).expect("Expected the descriptor to be in the resolution tree"))
                .map(|locator| install_state.followed_instance(tree_idx, locator).1.physical_locator())
                .filter(filter)
                .collect::<BTreeSet<_>>();

        Ok(selection)
    }

    fn extract_packages_from_recursive_traversal(&self, project: &Project, workspace: &Workspace, filter: impl Fn(&Locator) -> bool) -> Result<BTreeSet<Locator>, Error> {
        let install_state
            = project.install_state.as_ref()
                .ok_or(Error::InstallStateNotFound)?;

        let resolution_trees
            = install_state.resolution_trees().collect::<Vec<_>>();

        let mut seen
            = BTreeSet::new();
        let mut queue
            = vec![(install_state.workspace_resolution_tree_index(&workspace.name), workspace.locator())];

        while let Some((tree_idx, locator)) = queue.pop() {
            // A workspace of another tree is followed there: that's where
            // what it's installed with is
            let instance
                = install_state.followed_instance(tree_idx, &locator);

            if !seen.insert(instance.clone()) {
                continue;
            }

            let (tree_idx, locator)
                = instance;

            let resolution_tree
                = resolution_trees[tree_idx];

            if let Some(resolution) = resolution_tree.locator_resolutions.get(&locator) {
                for descriptor in resolution.dependencies.values() {
                    if let Some(dep_locator) = resolution_tree.descriptor_to_locator.get(descriptor) {
                        queue.push((tree_idx, dep_locator.clone()));
                    }
                }
            }
        }

        let traversed
            = seen.into_iter()
                .map(|(_, locator)| locator.physical_locator())
                .filter(|locator| filter(locator))
                .collect::<BTreeSet<_>>();

        Ok(traversed)
    }

    fn get_filter(&self) -> Result<impl Fn(&Locator) -> bool, Error> {
        let patterns = self.patterns.clone();

        Ok(move |locator: &Locator| {
            if patterns.is_empty() {
                return true;
            }

            patterns.iter().any(|p| p.check(locator))
        })
    }

    fn build_dependent_map(&self, project: &Project, selection: &BTreeSet<Locator>) -> Result<BTreeMap<Locator, BTreeSet<Dependent>>, Error> {
        let install_state
            = project.install_state.as_ref()
                .ok_or(Error::InstallStateNotFound)?;

        let mut dependent_map
            = BTreeMap::new();

        // What a tree knows of the workspaces of another one isn't what
        // they're installed with, so they aren't dependents there
        for (tree_idx, resolution_tree, resolution) in install_state.owned_resolutions() {
            let island
                = install_state.resolution_tree_island_id(tree_idx);

            for descriptor in resolution.dependencies.values() {
                let dependency = resolution_tree.descriptor_to_locator
                    .get(descriptor)
                    .expect("Expected the descriptor to be in the resolution tree");

                let (_, dependency)
                    = install_state.followed_instance(tree_idx, dependency);

                let physical_dependency
                    = dependency.physical_locator();

                if selection.contains(&physical_dependency) {
                    let relevant_dependency = if self.virtuals {
                        dependency
                    } else {
                        physical_dependency
                    };

                    dependent_map.entry(relevant_dependency)
                        .or_insert_with(BTreeSet::new)
                        .insert(Dependent {
                            locator: resolution.locator.clone(),
                            island: island.map(str::to_string),
                        });
                }
            }
        }

        Ok(dependent_map)
    }

    fn build_virtual_map(&self, project: &Project, selection: &BTreeSet<Locator>) -> Result<BTreeMap<Locator, BTreeSet<Locator>>, Error> {
        let install_state
            = project.install_state.as_ref()
                .ok_or(Error::InstallStateNotFound)?;

        let mut virtual_map
            = BTreeMap::new();

        for (_, _, resolution) in install_state.owned_resolutions() {
            let locator
                = &resolution.locator;

            if matches!(&locator.reference, Reference::Virtual(_)) {
                let physical_locator
                    = locator.physical_locator();

                if selection.contains(&physical_locator) {
                    virtual_map.entry(physical_locator)
                        .or_insert_with(BTreeSet::new)
                        .insert(locator.clone());
                }
            }
        }

        Ok(virtual_map)
    }
}
