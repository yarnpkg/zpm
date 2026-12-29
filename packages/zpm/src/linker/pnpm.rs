use std::{collections::{BTreeMap, BTreeSet}, str::FromStr};
use itertools::Itertools;
use rayon::prelude::*;
use zpm_primitives::{Ident, IdentGlob, Locator};
use zpm_sync::{PreserveExtra, SyncItem, SyncTree};
use zpm_utils::{CrossVolumeError, Hash64, Path, ToHumanString};

use crate::{
    build,
    error::Error,
    fetchers::PackageData,
    install::Install,
    linker::{self, LinkResult, package_map::{self, PackageMap, PnpmPackageMapBuilder, persist_package_map}},
    project::Project,
    tree_resolver::ResolutionTree,
};

/// The sync trees covering every folder the linker writes into: one per
/// workspace `node_modules` folder, plus one for the store. Entries are
/// routed to the innermost tree containing them, so a store kept inside a
/// `node_modules` folder gets its own tree.
struct LinkTrees {
    trees: Vec<(Path, SyncTree<'static>)>,
}

impl LinkTrees {
    fn new(project: &Project, store_path: &Path) -> Result<Self, Error> {
        let mut trees
            = Vec::new();

        let mut store_tree
            = SyncTree::new();

        store_tree.dry_run = false;
        store_tree.link_type = project.config.settings.win_link_type.value.into();

        // Store dot-entries (.modules.yaml, ...) aren't ours to remove;
        // neither is pnpm's own lockfile.
        store_tree.set_root_preserve_extra(PreserveExtra::Dots)?;
        store_tree.register_entry(Path::from_str("lock.yaml")?, SyncItem::Any)?;

        // This linker doesn't generate bin shims, so any found in the
        // hoisting folder come from another layout and may point to
        // removed packages.
        store_tree.register_entry(Path::from_str("node_modules/.bin")?, SyncItem::Missing)?;

        trees.push((store_path.clone(), store_tree));

        for workspace in project.package_json_workspaces() {
            let workspace_nm_path
                = workspace.path.with_join_str("node_modules");

            let mut workspace_nm_tree
                = SyncTree::new();

            workspace_nm_tree.dry_run = false;
            workspace_nm_tree.link_type = project.config.settings.win_link_type.value.into();
            workspace_nm_tree.set_root_preserve_extra(PreserveExtra::Dots)?;
            workspace_nm_tree.register_entry(Path::from_str(".bin")?, SyncItem::Missing)?;

            // Every workspace gets a tree, including those without any
            // dependency left, so their stale links get removed too. A
            // store kept in this folder is synced by its own tree; when
            // nested deeper, the folders leading to it aren't ours either.
            if let Some(store_rel_path) = store_path.forward_relative_to(&workspace_nm_path).filter(|path| !path.is_empty()) {
                let first_segment
                    = Path::from_str(store_rel_path.segments().next().unwrap())?;

                if first_segment != store_rel_path {
                    workspace_nm_tree.register_entry(first_segment, SyncItem::Folder {
                        template: None,
                        assume_up_to_date: false,
                        preserve_extra: PreserveExtra::All,
                    })?;
                }

                workspace_nm_tree.register_entry(store_rel_path, SyncItem::Any)?;
            }

            trees.push((workspace_nm_path, workspace_nm_tree));
        }

        Ok(Self {
            trees,
        })
    }

    fn register_entry(&mut self, abs_path: &Path, item: SyncItem<'static>) -> Result<(), Error> {
        let is_inside
            = |root_path: &Path| root_path != abs_path && root_path.contains(abs_path);

        // Most entries live in the store (the first tree), and no workspace
        // folder can be nested inside it; skip the scan for those.
        let (root_path, tree) = match is_inside(&self.trees[0].0) {
            true => &mut self.trees[0],
            false => self.trees.iter_mut()
                .filter(|(root_path, _)| is_inside(root_path))
                .max_by_key(|(root_path, _)| root_path.as_str().len())
                .unwrap_or_else(|| panic!("Expected {} to be inside a synced folder", abs_path.to_print_string())),
        };

        tree.register_entry(abs_path.relative_to(root_path)?, item)?;

        Ok(())
    }

    fn register_symlink(&mut self, link_abs_path: &Path, target_abs_path: &Path) -> Result<(), Error> {
        let link_abs_dirname
            = link_abs_path
                .dirname()
                .expect("Failed to get directory name");

        self.register_entry(link_abs_path, SyncItem::Symlink {
            target_path: target_abs_path.relative_to(&link_abs_dirname)
                .unwrap_or_else(CrossVolumeError::into_absolute),
        })
    }

    /// The trees cover disjoint folders, so they can run in parallel.
    /// Symlinks that already point at the right place are left untouched,
    /// which keeps warm installs from rewriting tens of thousands of them.
    fn run(self) -> Result<(), Error> {
        for (root_path, _) in &self.trees {
            root_path.fs_create_dir_all()?;
        }

        self.trees.par_iter().try_for_each(|(root_path, tree)| -> Result<(), Error> {
            tree.run(root_path.clone())?;
            Ok(())
        })
    }
}

/// Check if an ident matches any of the given glob patterns.
fn matches_patterns(ident: &Ident, patterns: &[IdentGlob]) -> bool {
    patterns.iter().any(|pattern| pattern.check(ident))
}

/// Collect all packages that should be hoisted based on patterns.
/// When several versions match, the one closest to the workspaces wins
/// (then the lowest locator), like pnpm which hoists in depth order: the
/// version the workspaces use directly is the one their transitive
/// dependencies most likely expect to find.
fn collect_hoistable_packages<'a>(tree: &'a ResolutionTree, patterns: &[IdentGlob], locations_by_package: &BTreeMap<Locator, Path>) -> BTreeMap<Ident, &'a Locator> {
    let depths
        = locator_depths(tree);

    let mut hoistable: BTreeMap<Ident, (usize, &'a Locator)>
        = BTreeMap::new();

    for locator in tree.locator_resolutions.keys() {
        // Skip local/workspace packages for hoisting
        if locator.reference.is_workspace_reference() {
            continue;
        }

        if !matches_patterns(&locator.ident, patterns) {
            continue;
        }

        // Only hoist packages that have a location in the store
        if !locations_by_package.contains_key(locator) {
            continue;
        }

        let depth
            = depths.get(locator).copied().unwrap_or(usize::MAX);

        let is_better = match hoistable.get(&locator.ident) {
            Some((existing_depth, existing_locator)) => (depth, locator) < (*existing_depth, *existing_locator),
            None => true,
        };

        if is_better {
            hoistable.insert(locator.ident.clone(), (depth, locator));
        }
    }

    hoistable.into_iter()
        .map(|(ident, (_, locator))| (ident, locator))
        .collect()
}

/// The distance of each package from the closest workspace (breadth-first).
fn locator_depths(tree: &ResolutionTree) -> BTreeMap<&Locator, usize> {
    let mut depths
        = BTreeMap::new();

    let mut queue: std::collections::VecDeque<(&Locator, usize)>
        = tree.locator_resolutions.keys()
            .filter(|locator| locator.reference.is_workspace_reference())
            .map(|locator| (locator, 0))
            .collect();

    while let Some((locator, depth)) = queue.pop_front() {
        if depths.contains_key(locator) {
            continue;
        }

        depths.insert(locator, depth);

        let Some(resolution) = tree.locator_resolutions.get(locator) else {
            continue;
        };

        for descriptor in resolution.dependencies.values() {
            if let Some((dependency_locator, _)) = tree.descriptor_to_locator.get(descriptor).and_then(|locator| tree.locator_resolutions.get_key_value(locator)) {
                if !depths.contains_key(dependency_locator) {
                    queue.push_back((dependency_locator, depth + 1));
                }
            }
        }
    }

    depths
}

pub async fn link_project_pnpm<'a>(project: &'a Project, install: &'a Install) -> Result<LinkResult, Error> {
    let tree
        = linker::helpers::main_linker_tree(install);
    let tree
        = tree.as_ref();

    let nm_path = project.project_cwd
        .with_join_str("node_modules");
    let store_path = project.project_cwd
        .with_join_str(&project.config.settings.pnpm_store_folder.value);

    let cas_index_root = project.config.settings.global_folder.value
        .with_join_str("index");

    // The previous package map records which locator and archive checksum
    // each store folder was materialized from. Store folders are keyed by
    // locator slug, so a matching entry means the folder can be kept as-is.
    let previous_map: Option<PackageMap>
        = (!install.force)
            .then(|| package_map::load_package_map(&project.package_map_path(None)))
            .flatten();

    let mut packages_by_location
        = BTreeMap::new();
    let mut locations_by_package
        = BTreeMap::new();
    let mut package_map_builder
        = PnpmPackageMapBuilder::new(project, install);

    let mut all_build_entries
        = Vec::new();
    let mut package_build_entries
        = BTreeMap::new();

    // Get dependencies meta from package.json
    let dependencies_meta
        = linker::helpers::TopLevelConfiguration::from_project(project);

    let mut link_trees
        = LinkTrees::new(project, &store_path)?;
    let mut extractions
        = Vec::new();

    // First pass: copy all packages to store
    for (locator, resolution) in &tree.locator_resolutions {
        let physical_package_data = install.package_data
            .get(&locator.physical_locator())
            .unwrap_or_else(|| panic!("Failed to find physical package data for {}", locator.physical_locator().to_print_string()));

        let package_base_path = store_path
            .with_join_str(&locator.slug());

        // Whether the store folder gets reconciled with the archive, which
        // removes the files the archive doesn't list (the ones the package
        // build wrote included); the package must then be built again
        let mut is_freshly_extracted
            = false;

        let package_location_abs = match &physical_package_data {
            PackageData::Local {..} => {
                physical_package_data.package_directory().clone()
            },

            _ => {
                let package_store_path = package_base_path
                    .with_join(&locator.ident.nm_subdir());

                // The package sits next to the links to its dependencies.
                // Its content is managed by the extraction below, but the
                // tree still syncs the links registered inside it (packages
                // depending on their own name).
                link_trees.register_entry(&package_store_path, SyncItem::Folder {
                    template: None,
                    assume_up_to_date: false,
                    preserve_extra: PreserveExtra::All,
                })?;

                link_trees.register_entry(&package_base_path.with_join_str("node_modules/.bin"), SyncItem::Missing)?;

                let physical_locator
                    = locator.physical_locator();

                let checksum: Option<&Hash64> = install.lockfile.entries
                    .get(&physical_locator)
                    .and_then(|entry| entry.checksum.as_ref())
                    .or_else(|| install.install_state.cache_checksums.get(&physical_locator));

                let package_id
                    = package_map::get_package_id(&nm_path, &package_store_path.without_trailing_separators());

                let assume_up_to_date = package_store_path.with_join_str(".ready").fs_exists()
                    && previous_map.as_ref().is_some_and(|previous_map| previous_map.matches_package(&package_id, locator, checksum));

                // Lazy packages we skipped are extracted here once needed
                // (cf the `lazy` module); the folder is kept as it is
                let is_lazy
                    = install.install_state.lazy_locators.contains(&physical_locator);

                if !assume_up_to_date && !is_lazy {
                    extractions.push((package_store_path.clone(), physical_locator));
                    is_freshly_extracted = true;
                }

                package_store_path
            },
        };

        let package_location_rel = package_location_abs
            .relative_to(&project.project_cwd)
            .unwrap_or_else(CrossVolumeError::into_absolute);

        packages_by_location.insert(
            package_location_rel.clone(),
            locator.clone(),
        );

        locations_by_package.insert(
            locator.clone(),
            package_location_rel.clone(),
        );

        package_map_builder.register_package(locator, package_location_abs.clone());

        // We don't create node_modules directories and we don't build
        // local packages that are not fully contained within the project
        if matches!(physical_package_data, PackageData::Local {package_directory, ..} if !project.project_cwd.contains(package_directory)) {
            continue;
        }

        // Handle build requirements (similar to PnP logic)
        let package_build_info = linker::helpers::get_package_internal_info(
            project,
            install,
            tree,
            &dependencies_meta,
            locator,
            resolution,
            physical_package_data,
        );

        if !package_build_info.build_step.is_noop() {
            // Virtualized locators share their build with the physical
            // counterpart — only the physical entry should drive a build.
            if !locator.reference.is_virtual_reference() {
                package_build_entries.insert(
                    locator.clone(),
                    all_build_entries.len(),
                );

                all_build_entries.push(build::BuildRequest {
                    cwd: package_location_rel,
                    locator: locator.clone(),
                    build_step: package_build_info.build_step,
                    island_id: None,
                    allowed_to_fail: tree.optional_builds.contains(locator),
                    force_rebuild: is_freshly_extracted,
                    inline_builds: install.inline_builds,
                });
            }
        }
    }

    let fallbacks
        = linker::helpers::CopyFallbacks::new();

    tokio::task::block_in_place(|| {
        extractions.par_iter().try_for_each(|(package_store_path, physical_locator)| -> Result<(), Error> {
            let package_data = install.package_data
                .get(physical_locator)
                .unwrap_or_else(|| panic!("Expected package data for {}", physical_locator.to_print_string()));

            linker::helpers::fs_reconcile_archive_with_cas(package_store_path, package_data, &cas_index_root, &fallbacks)?;

            Ok(())
        })
    })?;

    fallbacks.warn_if_any(Some(&cas_index_root), &project.project_cwd);

    let hoist_patterns
        = project.config.settings.pnpm_hoist_patterns
            .iter()
            .map(|s| s.value.clone())
            .collect_vec();

    let hoisted_packages
        = collect_hoistable_packages(tree, &hoist_patterns, &locations_by_package);

    let public_hoist_patterns
        = project.config.settings.pnpm_public_hoist_patterns
            .iter()
            .map(|s| s.value.clone())
            .collect_vec();

    let public_hoisted_packages
        = collect_hoistable_packages(tree, &public_hoist_patterns, &locations_by_package);

    // Create symlinks for hoisted packages in the store's shared node_modules
    // This is at node_modules/.yarn/store/node_modules/<package-name>
    for (ident, locator) in &hoisted_packages {
        let package_location = locations_by_package
            .get(*locator)
            .expect("Failed to find package location for hoisted package");

        let package_abs_path
            = project.project_cwd
                .with_join(package_location);

        let link_abs_path
            = store_path
                .with_join(&ident.nm_subdir());

        link_trees.register_symlink(&link_abs_path, &package_abs_path)?;
    }

    // Public hoisting targets the root node_modules, so only the root
    // workspace's own dependencies take precedence over it (as with pnpm);
    // other workspaces declaring the package get their own links, but
    // packages resolving from the root (for example a workspace importing
    // it through another workspace) still need the hoisted one
    let root_dependency_idents: BTreeSet<Ident>
        = tree.locator_resolutions.get(&project.root_workspace().locator())
            .map(|resolution| resolution.dependencies.keys().cloned().collect())
            .unwrap_or_default();

    for (ident, locator) in &public_hoisted_packages {
        if root_dependency_idents.contains(ident) {
            continue;
        }

        let package_location
            = locations_by_package
                .get(*locator)
                .expect("Failed to find package location for publicly hoisted package");

        let package_abs_path
            = project.project_cwd
                .with_join(package_location);

        let link_abs_path
            = project.project_cwd
                .with_join(&ident.nm_subdir());

        link_trees.register_symlink(&link_abs_path, &package_abs_path)?;
    }

    // A workspace source directory is shared by all virtual contexts. Only add
    // peer links when every consumed context agrees on the physical target.
    let mut workspace_peers: BTreeMap<(Path, Ident), Option<Path>> = BTreeMap::new();
    for (locator, resolution) in &tree.locator_resolutions {
        if !locator.reference.is_virtual_reference() {
            continue;
        }
        let Some(workspace) = project.try_workspace_by_locator(&locator.physical_locator())? else {
            continue;
        };
        for peer_name in resolution.peer_dependencies.keys() {
            let target = resolution.dependencies.get(peer_name)
                .and_then(|descriptor| tree.descriptor_to_locator.get(descriptor))
                .and_then(|locator| locations_by_package.get(locator))
                .cloned();
            workspace_peers.entry((workspace.path.clone(), peer_name.clone()))
                .and_modify(|existing| {
                    if *existing != target {
                        *existing = None;
                    }
                })
                .or_insert(target);
        }
    }

    // Existing direct dependencies (including peer fallbacks) take precedence.
    for (locator, resolution) in &tree.locator_resolutions {
        let Some(workspace) = project.try_workspace_by_locator(locator)? else {
            continue;
        };
        for (name, descriptor) in &resolution.dependencies {
            if let Some(candidate) = workspace_peers.get_mut(&(workspace.path.clone(), name.clone())) {
                let target = tree.descriptor_to_locator.get(descriptor)
                    .and_then(|locator| locations_by_package.get(locator));
                if candidate.as_ref() != target {
                    *candidate = None;
                }
            }
        }
    }

    // Second pass: create symlinks in node_modules directories
    for (locator, resolution) in &tree.locator_resolutions {
        let workspace
            = project.try_workspace_by_locator(locator)?;
        let physical_workspace
            = project.try_workspace_by_locator(&locator.physical_locator())?;

        let mut has_explicit_self_dependency
            = false;

        for (dep_name, descriptor) in &resolution.dependencies {
            if dep_name == &locator.ident {
                has_explicit_self_dependency = true;
            }

            let dep_locator
                = tree.descriptor_to_locator
                    .get(descriptor)
                    .expect("Failed to find dependency resolution");

            package_map_builder.register_dependency(locator, dep_name, dep_locator)?;

            // node_modules/.yarn/store/@types-no-deps-npm-1.0.0-xyz/node_modules/@types/no-deps
            let dep_rel_location
                = locations_by_package
                    .get(dep_locator)
                    .expect("Failed to find dependency location; it should have been registered a little earlier");

            // /path/to/project/node_modules/.yarn/store/@types-no-deps-npm-1.0.0-xyz/node_modules/@types/no-deps
            let dep_abs_path
                = project.project_cwd
                    .with_join(dep_rel_location);

            // /path/to/project/node_modules/@types/no-deps
            // Leave ambiguous peer contexts at their existing placement rather
            // than choosing one target for the shared source directory.
            let peer_workspace = physical_workspace.filter(|workspace| {
                resolution.peer_dependencies.contains_key(dep_name)
                    && workspace_peers.get(&(workspace.path.clone(), dep_name.clone()))
                        .and_then(|target| target.as_ref()) == Some(dep_rel_location)
            });
            let dependency_workspace = workspace.or(peer_workspace);
            let link_abs_path = match dependency_workspace {
                Some(workspace) => workspace.path.with_join(&dep_name.nm_subdir()),
                None if dep_name == &locator.ident => store_path.with_join_str(&locator.slug()).with_join(&locator.ident.nm_subdir()).with_join(&dep_name.nm_subdir()),
                None => store_path.with_join_str(&locator.slug()).with_join(&dep_name.nm_subdir()),
            };

            link_trees.register_symlink(&link_abs_path, &dep_abs_path)?;
        }

        if !has_explicit_self_dependency && !locator.reference.is_workspace_reference() {
            package_map_builder.register_dependency(locator, &locator.ident, locator)?;
        }
    }

    // Reconcile package contents first, then restore dependency links inside them.
    tokio::task::block_in_place(|| link_trees.run())?;

    persist_package_map(project, &package_map_builder.build()?)?;

    let package_build_dependencies = linker::helpers::populate_build_entry_dependencies(
        &package_build_entries,
        &tree.locator_resolutions,
        &tree.descriptor_to_locator,
    );

    let build_requests = build::BuildRequests {
        entries: all_build_entries,
        dependencies: package_build_dependencies?,
    };

    Ok(LinkResult {
        packages_by_location,
        build_requests,
    })
}
