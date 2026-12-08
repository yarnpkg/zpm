use std::collections::{BTreeMap, BTreeSet};

use clipanion::cli;
use indexmap::IndexMap;
use itertools::Itertools;
use zpm_primitives::{Descriptor, DescriptorResolution, Locator, Reference, VersionFilter};
use zpm_utils::{AbstractValue, ToFileString, tree};

use crate::{
    error::Error,
    install::InstallState,
    project::Project,
    tree_resolver::ResolutionTree,
};

/// A package as it is in one of the trees of the project (the index is the
/// one of the tree in `InstallState::resolution_trees`); the same package
/// can depend on other things from a tree to the next.
type Instance = (usize, Locator);

/// Display the reason why a package is needed
///
/// This command prints the exact reasons why a package appears in the dependency tree.
///
/// The package can be followed by a semver range (`<package>@<range>`), in which case only the instances of the package whose resolved version
/// satisfies the range are reported. This is particularly useful when trying to find out why your project depends on older versions of a package.
/// The range must be a valid semver range; protocols (`npm:^1.0.0`) and tags (`latest`) aren't accepted. The package name itself can be a glob
/// pattern (`@babel/*`).
///
/// A dependency is reported when the name matches the one it is declared under or the one of the package it resolved to. The two differ for
/// aliases (`my-lodash@npm:lodash@^4`) and for packages installed through a platform-specific variant (`@yarnpkg/node`, which resolves to
/// `@yarnpkg/node-linux-x64` and the like).
///
/// By default, it will print all packages that directly depend on the specified package. If you want to see all transitive
/// paths that lead to the package (going through all workspaces), use the `-R,--recursive` flag.
///
/// Note that the recursive display is optimized to avoid printing the same package subtree multiple times. If you see a
/// package without children in one branch, it means its subtree was already printed elsewhere in the tree.
///
/// ## Examples
///
/// Explain why lodash is used in your project
///
/// `yarn why lodash`
///
/// Explain why version 3.3.1 of lodash is in your project
///
/// `yarn why lodash@3.3.1`
///
/// Explain why versions 3.x of lodash are in your project
///
/// `yarn why lodash@^3`
///
/// Print all the dependency paths that lead to lodash
///
/// `yarn why lodash -R`
///
#[cli::command]
#[cli::path("why")]
#[cli::category("Dependency management")]
pub struct Why {
    /// List all dependency paths from each workspace
    #[cli::option("-R,--recursive", default = false)]
    recursive: bool,

    /// Format the output as an NDJSON stream
    #[cli::option("--json", default = false)]
    json: bool,

    /// Also print peer dependencies that match the specified name
    #[cli::option("--peers", default = false)]
    peers: bool,

    /// The package to search for, optionally followed by a semver range
    pattern: VersionFilter,
}

impl Why {
    pub async fn execute(&self) -> Result<(), Error> {
        let mut project
            = Project::new(None).await?;

        project.lazy_install().await?;

        let install_state = project
            .install_state
            .as_ref()
            .ok_or(Error::InstallStateNotFound)?;

        let root_node = if self.recursive {
            self.why_recursive(&project, install_state)?
        } else {
            self.why_simple(&project, install_state)?
        };

        let rendering
            = tree::TreeRenderer::new()
                .render(&root_node, self.json);

        print!("{}", rendering);

        Ok(())
    }

    /// Whether a dependency is one the user asked about, be it by the name
    /// it is declared under or by the name of the package it resolved to.
    /// The resolved package alone isn't enough: one that has platform
    /// variants is replaced in the tree by the variant for this system
    /// (`@yarnpkg/node` by `@yarnpkg/node-linux-x64`), and the name the
    /// project depends on would never match.
    fn is_target(&self, descriptor: Option<&Descriptor>, locator: &Locator, resolution_tree: &ResolutionTree) -> bool {
        let Some(resolution) = resolution_tree.locator_resolutions.get(locator) else {
            return false;
        };

        // An alias keeps the name it was declared under once resolved; the
        // package it points to is only named by its reference.
        let aliased_ident = match locator.reference.physical_reference() {
            Reference::Registry(params) => Some(&params.ident),
            _ => None,
        };

        let declared_ident
            = descriptor.map(|descriptor| &descriptor.ident);

        [Some(&locator.ident), aliased_ident, declared_ident].into_iter()
            .flatten()
            .any(|ident| self.pattern.check(ident, &resolution.version))
    }

    fn why_simple(&self, project: &Project, install_state: &InstallState) -> Result<tree::Node<'_>, Error> {
        // The dependents are sorted by locator; a package that's in
        // several trees lists what depends on the target in each of them
        let mut dependents: BTreeMap<&Locator, IndexMap<String, tree::Node<'_>>>
            = BTreeMap::new();

        for (tree_idx, resolution_tree) in install_state.resolution_trees().enumerate() {
            for (locator, resolution) in &resolution_tree.locator_resolutions {
                // What a tree knows of the workspaces of another one isn't
                // what they're installed with
                if install_state.locator_resolution_tree_index(locator).is_some_and(|workspace_tree_idx| workspace_tree_idx != tree_idx) {
                    continue;
                }

                for (ident, descriptor) in &resolution.dependencies {
                    if !self.peers && resolution.peer_dependencies.contains_key(ident) {
                        continue;
                    }

                    let dep_locator
                        = resolution_tree.descriptor_to_locator
                            .get(descriptor);

                    if let Some(dep_locator) = dep_locator {
                        if self.is_target(Some(descriptor), dep_locator, resolution_tree) {
                            let display_dep_locator
                                = project.displayable_locator(dep_locator);

                            let descriptor_resolution
                                = DescriptorResolution::new(descriptor.clone(), display_dep_locator.clone());

                            dependents.entry(locator).or_default().insert(
                                display_dep_locator.to_file_string(),
                                tree::Node::new_value(descriptor_resolution),
                            );
                        }
                    }
                }
            }
        }

        let root_children = dependents.into_iter()
            .map(|(locator, children_map)| tree::Node {
                label: None,
                value: Some(AbstractValue::new(project.displayable_locator(locator))),
                children: Some(tree::TreeNodeChildren::Map(children_map)),
            })
            .collect_vec();

        Ok(tree::Node {
            label: None,
            value: None,
            children: Some(tree::TreeNodeChildren::Vec(root_children)),
        })
    }

    fn why_recursive(&self, project: &Project, install_state: &InstallState) -> Result<tree::Node<'_>, Error> {
        let mut seen
            = BTreeSet::new();
        let mut dependents
            = BTreeSet::new();

        let resolution_trees
            = install_state.resolution_trees().collect_vec();

        // The packages that match by themselves (which is the only way for
        // a workspace nothing depends on), then those that match through
        // the name a dependent declares them under.
        let targets: BTreeSet<Instance> = resolution_trees.iter().enumerate()
            .flat_map(|(tree_idx, resolution_tree)| {
                resolution_tree.locator_resolutions.keys()
                    .filter(|locator| self.is_target(None, locator, resolution_tree))
                    .chain(resolution_tree.descriptor_to_locator.iter()
                        .filter(|(descriptor, locator)| self.is_target(Some(descriptor), locator, resolution_tree))
                        .map(|(_, locator)| locator))
                    .map(move |locator| (tree_idx, locator.clone()))
            })
            .collect();

        if targets.is_empty() {
            return Ok(tree::Node {
                label: None,
                value: None,
                children: None,
            });
        }

        // Each workspace is followed in the tree it gets its dependencies from
        let workspace_instances = project.workspaces.iter()
            .map(|workspace| (install_state.workspace_resolution_tree_index(&workspace.name), workspace.locator()))
            .collect_vec();

        for instance in &workspace_instances {
            self.mark_all_dependents(
                instance,
                install_state,
                &resolution_trees,
                &targets,
                &mut seen,
                &mut dependents,
            );
        }

        let mut printed
            = BTreeSet::new();
        let mut root_children
            = IndexMap::new();

        for instance in &workspace_instances {
            self.print_all_dependents(
                instance,
                None,
                &resolution_trees,
                project,
                &dependents,
                &mut printed,
                &mut root_children,
            );
        }

        // Convert the map to a vec for the root node
        let root_children_vec
            = root_children.into_iter()
                .map(|(_, node)| node)
                .collect_vec();

        Ok(tree::Node {
            label: None,
            value: None,
            children: Some(tree::TreeNodeChildren::Vec(root_children_vec)),
        })
    }

    fn mark_all_dependents(&self, instance: &Instance, install_state: &InstallState, resolution_trees: &[&ResolutionTree], targets: &BTreeSet<Instance>, seen: &mut BTreeSet<Instance>, dependents: &mut BTreeSet<Instance>) -> bool {
        if seen.contains(instance) {
            return dependents.contains(instance);
        }

        seen.insert(instance.clone());

        if targets.contains(instance) {
            dependents.insert(instance.clone());
            return true;
        }

        let (tree_idx, locator)
            = instance;

        // A workspace of another tree depends on what it has there, rather
        // than on what this tree resolved for it
        let workspace_tree_idx = install_state.locator_resolution_tree_index(locator)
            .filter(|workspace_tree_idx| workspace_tree_idx != tree_idx);

        if let Some(workspace_tree_idx) = workspace_tree_idx {
            let depends
                = self.mark_all_dependents(&(workspace_tree_idx, locator.physical_locator()), install_state, resolution_trees, targets, seen, dependents);

            if depends {
                dependents.insert(instance.clone());
            }

            return depends;
        }

        let resolution_tree
            = resolution_trees[*tree_idx];

        let resolution = match resolution_tree.locator_resolutions.get(locator) {
            Some(res) => res,
            None => return false,
        };

        let mut depends
            = false;

        for (ident, descriptor) in &resolution.dependencies {
            if !self.peers && resolution.peer_dependencies.contains_key(ident) {
                continue;
            }

            let dep_locator =
                resolution_tree.descriptor_to_locator.get(descriptor);

            if let Some(dep_locator) = dep_locator {
                if self.mark_all_dependents(&(*tree_idx, dep_locator.clone()), install_state, resolution_trees, targets, seen, dependents) {
                    depends = true;
                }
            }
        }

        if depends {
            dependents.insert(instance.clone());
        }

        depends
    }

    fn print_all_dependents(&self, instance: &Instance, descriptor: Option<&zpm_primitives::Descriptor>, resolution_trees: &[&ResolutionTree], project: &Project, dependents: &BTreeSet<Instance>, printed: &mut BTreeSet<Instance>, parent_children: &mut IndexMap<String, tree::Node<'_>>) {
        if !dependents.contains(instance) {
            return;
        }

        let (tree_idx, locator)
            = instance;

        let resolution_tree
            = resolution_trees[*tree_idx];

        let resolution
            = resolution_tree.locator_resolutions
                .get(locator)
                .expect("Locator not found in resolution tree; where does it come from?");

        let is_workspace
            = project.workspaces.iter()
                .any(|ws| ws.locator() == *locator);

        let mut node_children
            = IndexMap::new();

        let should_print_children = (!printed.contains(instance) || is_workspace)
            && !(descriptor.is_some() && is_workspace);

        if should_print_children {
            printed.insert(instance.clone());

            for (ident, dep_descriptor) in &resolution.dependencies {
                if !self.peers && resolution.peer_dependencies.contains_key(ident) {
                    continue;
                }

                let dep_locator
                    = resolution_tree.descriptor_to_locator
                        .get(dep_descriptor);

                if let Some(dep_locator) = dep_locator {
                    self.print_all_dependents(&(*tree_idx, dep_locator.clone()), Some(dep_descriptor), resolution_trees, project, dependents, printed, &mut node_children);
                }
            }
        }

        let display_locator = project.displayable_locator(locator);

        let node_value = if let Some(desc) = descriptor {
            AbstractValue::new(DescriptorResolution::new(desc.clone(), display_locator.clone()))
        } else {
            AbstractValue::new(display_locator.clone())
        };

        parent_children.insert(
            display_locator.to_file_string(),
            tree::Node {
                label: None,
                value: Some(node_value),
                children: Some(tree::TreeNodeChildren::Map(node_children)),
            },
        );
    }
}

