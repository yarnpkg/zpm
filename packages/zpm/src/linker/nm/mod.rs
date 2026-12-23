use std::collections::{BTreeMap, BTreeSet};

use zpm_primitives::{VersionFilter, Ident, Locator, Reference};
use zpm_sync::{PreserveExtra, SyncItem, SyncTemplate, SyncTree};
use zpm_utils::{CrossVolumeError, FromFileString, IoResultExt, Path, ToHumanString};

use crate::{
    build::{self, BuildRequest, BuildRequests}, content_flags, error::Error, fetchers::PackageData, install::Install, linker::{self, LinkResult, helpers::PackageMeta, nm::hoist::{Hoister, WorkTree}, package_map::{self, NodeModulesPackageMapBuilder, PackageMap, persist_package_map, persist_package_map_at}}, project::Project, shims::{make_relative_cmd_shim, make_relative_sh_shim, read_shebang, RelativeShimTarget}, tree_resolver::ResolutionTree
};

pub mod hoist;

const EXPECT_CHILDREN: &str = "All nodes should be expanded by the end of the hoisting process";

/// Collects the binaries exposed by the packages sitting in a node's
/// `node_modules` folder. Names may collide (two packages exporting the
/// same bin, often through aliases); the node's own dependencies win
/// over packages that merely got hoisted next to them, and otherwise
/// the first candidate wins - same tie-break as Berry's
/// `createBinSymlinkMap`.
fn collect_binaries_from_dependencies(install: &Install, node: &hoist::WorkNode, work_tree: &WorkTree) -> BTreeMap<String, (Ident, Path)> {
    let mut binaries
        = BTreeMap::new();

    let children
        = node.children.as_ref()
            .expect(EXPECT_CHILDREN);

    let is_direct_dependency = |ident: &Ident| {
        node.dependencies.contains_key(ident)
    };

    let children_by_priority
        = children.iter().filter(|(ident, _)| is_direct_dependency(ident))
            .chain(children.iter().filter(|(ident, _)| !is_direct_dependency(ident)));

    for (ident, child_idx) in children_by_priority {
        let child_node
            = &work_tree.nodes[*child_idx];

        let physical_locator
            = child_node.locator.physical_locator();

        if let Some(content_flags) = install.install_state.content_flags.get(&physical_locator) {
            for (bin_name, binary) in &content_flags.binaries {
                if let content_flags::Binary::Node(bin_path) = binary {
                    binaries.entry(bin_name.clone())
                        .or_insert_with(|| (ident.clone(), bin_path.clone()));
                }
            }
        }
    }

    binaries
}

fn collect_workspace_binaries(install: &Install, workspace_node: &hoist::WorkNode) -> BTreeMap<String, (Ident, Path)> {
    let mut binaries
        = BTreeMap::new();

    let physical_locator
        = workspace_node.locator.physical_locator();

    if let Some(content_flags) = install.install_state.content_flags.get(&physical_locator) {
        for (bin_name, binary) in &content_flags.binaries {
            if let content_flags::Binary::Node(bin_path) = binary {
                binaries.insert(bin_name.clone(), (workspace_node.locator.ident.clone(), bin_path.clone()));
            }
        }
    }

    binaries
}

/// Registers the `.bin` entry for a binary located at `target_path`
/// (relative to the `.bin` folder). It's a symlink on Unix; Windows ignores
/// shebangs (and restricts symlinks), so we instead generate a `.cmd` shim
/// for cmd and PowerShell, plus a shell shim for Git Bash, like npm does.
/// The shims depend on the target's shebang, so they're only queued in
/// `bin_shims` here, and written by `write_bin_shims` once the packages
/// are on disk.
fn register_bin_entry(workspace_nm_tree: &mut SyncTree, bin_shims: &mut Vec<(Path, Path)>, bin_rel_path: Path, target_path: Path) -> Result<(), Error> {
    if !cfg!(windows) {
        workspace_nm_tree.register_entry(bin_rel_path, SyncItem::Symlink {
            target_path,
        })?;

        return Ok(());
    }

    workspace_nm_tree.register_entry(get_cmd_shim_path(&bin_rel_path), SyncItem::Any)?;
    workspace_nm_tree.register_entry(bin_rel_path.clone(), SyncItem::Any)?;

    bin_shims.push((bin_rel_path, target_path));

    Ok(())
}

fn get_cmd_shim_path(bin_path: &Path) -> Path {
    bin_path.dirname().unwrap_or_default()
        .with_join_str(format!("{}.cmd", bin_path.basename().unwrap_or_default()))
}

/// Writes the `.bin` shims queued by `register_bin_entry`. Like cmd-shim, we
/// pick the interpreter from the target's shebang, falling back to its
/// extension.
fn write_bin_shims(bin_shims: &[(Path, Path)]) -> Result<(), Error> {
    use rayon::prelude::*;

    bin_shims.par_iter().try_for_each(|(bin_abs_path, target_path)| -> Result<(), Error> {
        let target_abs_path
            = bin_abs_path.dirname().unwrap_or_default()
                .with_join(target_path);

        let target
            = RelativeShimTarget::new(target_path, read_shebang(&target_abs_path));

        write_bin_shim(&get_cmd_shim_path(bin_abs_path), make_relative_cmd_shim(target_path, &target))?;
        write_bin_shim(bin_abs_path, make_relative_sh_shim(target_path, &target))?;

        Ok(())
    })
}

fn write_bin_shim(path: &Path, data: String) -> Result<(), Error> {
    // Writing through a symlink (say, from a previous install made from
    // WSL) would overwrite the target. The shim is usually missing (first
    // install), which mustn't cost a `PathError` (and its backtrace)
    let is_file
        = path.fs_symlink_metadata_if_exists()?
            .map(|metadata| metadata.is_file());

    if is_file == Some(false) {
        path.fs_rm()?;
    }

    path.fs_change(data, true)?;

    Ok(())
}

/// Registers bin symlinks in the sync tree for a given node_modules subfolder.
/// `node_rel_path` is the path within node_modules where dependencies are located
/// (e.g., "" for top-level, or "foo/node_modules" for nested).
fn register_bin_symlinks_at_path(workspace_nm_tree: &mut SyncTree, bin_shims: &mut Vec<(Path, Path)>, node_rel_path: &Path, binaries: &BTreeMap<String, (Ident, Path)>) -> Result<(), Error> {
    for (bin_name, (dep_ident, bin_path)) in binaries {
        // The symlink will be at <node_rel_path>/.bin/<bin_name>
        // It needs to point to ../<dep_name>/<bin_path>
        let bin_symlink_path = node_rel_path
            .with_join_str(".bin")
            .with_join_str(bin_name);

        let target_path = Path::new()
            .with_join_str("..")
            .with_join_str(&dep_ident.as_str())
            .with_join(bin_path);

        register_bin_entry(workspace_nm_tree, bin_shims, bin_symlink_path, target_path)?;
    }

    Ok(())
}

/// Registers `<host>/node_modules/<workspace-name>` symlinks for
/// workspaces with `selfReferences` enabled so they can be required
/// by name. Skipped on name collisions (dep wins), anonymous
/// workspaces, and resolutions dropped from the tree (e.g. via
/// `workspaces focus`).
fn register_workspace_symlinks_at(
    project: &Project,
    install: &Install,
    workspace_nm_tree: &mut SyncTree,
    mut package_map_builder: Option<&mut NodeModulesPackageMapBuilder>,
    host_node: &hoist::WorkNode,
    host_abs_path: &Path,
    candidate_workspaces: impl IntoIterator<Item = (Ident, Path)>,
) -> Result<(), Error> {
    let global_default = project.config.settings.nm_self_references.value;
    let host_children = host_node.children.as_ref();

    for (workspace_ident, workspace_dir) in candidate_workspaces {
        if host_children.map_or(false, |children| children.contains_key(&workspace_ident)) {
            continue;
        }

        let target_workspace = project.workspace_by_ident(&workspace_ident).ok();

        let Some(target_workspace) = target_workspace else {
            continue;
        };

        if target_workspace.package_json().is_none_or(|manifest| manifest.name.is_none()) {
            continue;
        }

        // Skip workspaces excluded by `workspaces focus` so their
        // incomplete state doesn't leak into the project root.
        // `project.install_state` isn't attached yet, so consult the
        // Install we were handed.
        let target_locator = target_workspace.locator();
        let target_tree = install.install_state.workspace_resolution_tree(&target_workspace.name);
        if !target_tree.locator_resolutions.contains_key(&target_locator) {
            continue;
        }

        let per_workspace = target_workspace.package_json().and_then(|manifest| manifest.install_config.as_ref())
            .and_then(|cfg| cfg.self_references);

        if !per_workspace.unwrap_or(global_default) {
            continue;
        }

        // Hoisting-limited workspaces shouldn't surface in the project
        // root either — their packages stay inside their own border.
        let install_limit = target_workspace.package_json().and_then(|manifest| manifest.install_config.as_ref())
            .and_then(|cfg| cfg.hoisting_limits)
            .map(zpm_config::NmHoistingLimits::from)
            .unwrap_or(project.config.settings.nm_hoisting_limits.value);

        if install_limit != zpm_config::NmHoistingLimits::None
            && target_workspace.rel_path != Path::new()
        {
            continue;
        }

        let symlink_path
            = Path::new()
                .with_join_str(workspace_ident.as_str());

        let target_path
            = workspace_dir
                .relative_to(&host_abs_path.with_join(&symlink_path).dirname().unwrap_or_default())
                .unwrap_or_else(CrossVolumeError::into_absolute);

        let symlink_location
            = host_abs_path.with_join(&symlink_path);

        workspace_nm_tree.register_entry(symlink_path, SyncItem::Symlink {
            target_path,
        })?;

        if let Some(package_map_builder) = package_map_builder.as_deref_mut() {
            package_map_builder.register_package(
                symlink_location,
                workspace_dir,
                &target_locator,
            );
        }
    }

    Ok(())
}

fn register_workspace_bin_symlinks(workspace_nm_tree: &mut SyncTree, bin_shims: &mut Vec<(Path, Path)>, workspace_path: &Path, binaries: &BTreeMap<String, (Ident, Path)>) -> Result<(), Error> {
    for (bin_name, (_ident, bin_path)) in binaries {
        let target_abs_path
            = workspace_path
                .with_join(bin_path);

        if !target_abs_path.fs_exists() {
            continue;
        }

        let bin_symlink_path = Path::new()
            .with_join_str(".bin")
            .with_join_str(bin_name);

        let target_path = Path::new()
            .with_join_str("..")
            .with_join_str("..")
            .with_join(bin_path);

        register_bin_entry(workspace_nm_tree, bin_shims, bin_symlink_path, target_path)?;
    }

    Ok(())
}

/// Context for the incremental link: the package map left by the last
/// completed install, and the base its package ids are relative to.
pub(crate) struct PreviousPackageMap {
    map: PackageMap,
    base_path: Path,

    /// Whether incremental linking is enabled for this pass (it isn't
    /// with `--force`); the map then only tells which archives the
    /// folders were materialized from, not that they are intact.
    trusted: bool,
}

impl PreviousPackageMap {
    /// Loads the previous package map, unless this pass rewrites the
    /// existing folders from scratch (`nmMode` transitions).
    fn load(project: &Project, install: &Install, package_map_path: &Path, base_path: Path) -> Option<Self> {
        if nm_mode_transitioned(project) {
            return None;
        }

        Some(Self {
            map: package_map::load_package_map(package_map_path)?,
            base_path,
            trusted: !install.force,
        })
    }

    fn matches_package(&self, abs_path: &Path, locator: &Locator, checksum: Option<&zpm_utils::Hash64>) -> bool {
        let id = package_map::get_package_id(&self.base_path, &abs_path.without_trailing_separators());

        self.map.matches_package(&id, locator, checksum)
    }

    fn matches_package_content(&self, abs_path: &Path, locator: &Locator, checksum: Option<&zpm_utils::Hash64>) -> bool {
        let id = package_map::get_package_id(&self.base_path, &abs_path.without_trailing_separators());

        self.map.matches_package_content(&id, locator, checksum)
    }

    fn hosts_nested_packages(&self, abs_path: &Path) -> bool {
        let id = package_map::get_package_id(&self.base_path, &abs_path.without_trailing_separators());

        self.map.hosts_nested_packages(&id)
    }
}

/// Resolves the unpacked store used for clonefile materialization:
/// `Some` only for the classic nmMode on systems where copy-on-write
/// clones between the store and the project actually work.
fn clone_store_for(project: &Project) -> Option<Path> {
    if project.config.settings.nm_mode.value != zpm_config::NmMode::Classic {
        return None;
    }

    let store_root = project.config.settings.global_folder.value
        .with_join_str("unpacked");

    linker::helpers::clonefile_supported(&store_root, &project.project_cwd)
        .then_some(store_root)
}

/// Builds the sync tree for one workspace's node_modules. The caller
/// runs the returned trees (possibly in parallel; they cover disjoint
/// folders) once every workspace was planned.
fn generate_workspace_node_modules(
    project: &Project,
    install: &Install,
    work_tree: &WorkTree,
    workspace_node_idx: usize,
    package_map_builder: Option<&mut NodeModulesPackageMapBuilder>,
    previous_map: Option<&PreviousPackageMap>,
    clone_store: Option<&Path>,
    packages_by_location: &mut BTreeMap<Path, zpm_primitives::Locator>,
    canonical_build_locations: &mut BTreeMap<Locator, Path>,
    force_rebuild_locators: &mut BTreeSet<Locator>,
    cas_extractions: &mut Vec<(Path, Locator, bool)>,
    clone_extractions: &mut Vec<(Path, Locator)>,
    bin_shims: &mut Vec<(Path, Path)>,
) -> Result<(SyncTree<'static>, Path), Error> {
    let mut package_map_builder
        = package_map_builder;

    // Only a trusted map lets folders be skipped; any map still tells
    // which archive each folder was materialized from.
    let content_map
        = previous_map;
    let previous_map
        = previous_map.filter(|previous_map| previous_map.trusted);

    let hardlinks_mode = matches!(
        project.config.settings.nm_mode.value,
        zpm_config::NmMode::HardlinksLocal | zpm_config::NmMode::HardlinksGlobal,
    );

    let nm_mode_changed = nm_mode_transitioned(project);
    let force_wipe_before_extract = nm_mode_changed
        && project.config.settings.nm_mode.value == zpm_config::NmMode::Classic;

    let workspace_node
        = &work_tree.nodes[workspace_node_idx];

    let workspace
        = project.workspace_by_locator(&workspace_node.locator)?;

    packages_by_location.insert(workspace.rel_path.clone(), workspace_node.locator.clone());

    let workspace_dir
        = project.project_cwd
            .with_join(&workspace.rel_path);

    if let Some(package_map_builder) = package_map_builder.as_deref_mut() {
        package_map_builder.register_package(
            workspace_dir.clone(),
            workspace_dir.clone(),
            &workspace_node.locator,
        );
    }

    let workspace_abs_path
        = workspace_dir
            .with_join_str("node_modules");

    let mut workspace_nm_tree: SyncTree<'static>
        = SyncTree::new();

    let mut workspace_bin_shims
        = Vec::new();

    workspace_nm_tree.dry_run = false;
    workspace_nm_tree.link_type = project.config.settings.win_link_type.value.into();

    let workspace_binaries
        = collect_workspace_binaries(install, &work_tree.nodes[workspace_node_idx]);

    register_workspace_bin_symlinks(&mut workspace_nm_tree, &mut workspace_bin_shims, &workspace_dir, &workspace_binaries)?;

    // Berry's `nmSelfReferences` puts every workspace into the
    // project root's node_modules. Nested workspaces don't get a
    // self-symlink in their own node_modules (no circular refs).
    let is_root_workspace
        = workspace.rel_path == Path::new();

    if is_root_workspace {
        // Nested workspaces with peer dependencies resolve them
        // through their parent's node_modules, so surfacing them at
        // the root would mislead consumers. Without peers, nothing
        // ties them to their parent and they self-reference as usual.
        let non_root_workspace_paths: std::collections::BTreeSet<&Path> = project.package_json_workspaces()
            .map(|ws| &ws.rel_path)
            .filter(|rel_path| !rel_path.is_empty())
            .collect();

        let candidate_workspaces: Vec<(Ident, Path)> = project.package_json_workspaces()
            .filter(|ws| {
                ws.package_json().is_none_or(|manifest| manifest.remote.peer_dependencies.is_empty()) || ws.rel_path.iter_path().rev()
                    .skip(1)
                    .all(|ancestor| !non_root_workspace_paths.contains(&ancestor))
            })
            .map(|ws| (ws.name.clone(), project.project_cwd.with_join(&ws.rel_path)))
            .collect();

        register_workspace_symlinks_at(
            project,
            install,
            &mut workspace_nm_tree,
            package_map_builder.as_deref_mut(),
            &work_tree.nodes[workspace_node_idx],
            &workspace_abs_path,
            candidate_workspaces,
        )?;
    }

    let mut workspace_queue
        = vec![(Path::new(), workspace_node_idx)];

    while let Some((node_rel_path, node_idx)) = workspace_queue.pop() {
        let node
            = &work_tree.nodes[node_idx];

        let children
            = node.children.as_ref()
                .expect(EXPECT_CHILDREN);

        for (ident, child_idx) in children {
            let child_node
                = &work_tree.nodes[*child_idx];

            let child_rel_path
                = node_rel_path.with_join_str(&ident.as_str());

            // `child_rel_path` already includes `node_rel_path` —
            // joining it again would double-prepend (`foo/node_modules/
            // foo/node_modules/bar`).
            let abs_path
                = workspace_abs_path.with_join(&child_rel_path);

            let rel_path
                = abs_path
                    .relative_to(&project.project_cwd)?;

            packages_by_location.insert(rel_path, child_node.locator.clone());

            let package_data
                = install.package_data.get(&child_node.locator.physical_locator());

            // Symlinked children (portals, links, file:) can't host a
            // nested `node_modules`; their deps either hoisted up
            // already or surface in the post-hoist portal check.
            let is_symlinked
                = matches!(package_data, Some(PackageData::Local { .. }))
                    || child_node.locator.reference.physical_reference().is_link()
                    || child_node.locator.reference.physical_reference().is_portal();

            if !is_symlinked {
                workspace_queue.push((child_rel_path.with_join_str("node_modules"), *child_idx));
            }

            match package_data {
                Some(PackageData::Abstract) => {
                    return Err(Error::Unsupported);
                },

                Some(PackageData::Local {package_directory, ..}) => {
                    let child_abs_path
                        = workspace_abs_path.with_join(&child_rel_path);

                    if let Some(package_map_builder) = package_map_builder.as_deref_mut() {
                        package_map_builder.register_package(
                            child_abs_path.clone(),
                            package_directory.clone(),
                            &child_node.locator,
                        );
                    }

                    // Packages may live on another volume (portals), in
                    // which case both the link and the build location
                    // have to be absolute
                    let target_path
                        = package_directory.relative_to(&child_abs_path.dirname().unwrap())
                            .unwrap_or_else(CrossVolumeError::into_absolute);

                    workspace_nm_tree.register_entry(child_rel_path, SyncItem::Symlink {
                        target_path: target_path.clone(),
                    })?;

                    canonical_build_locations
                        .entry(child_node.locator.clone())
                        .or_insert_with(|| package_directory.relative_to(&project.project_cwd).unwrap_or_else(CrossVolumeError::into_absolute));
                },

                Some(PackageData::Zip {archive_path, package_directory, ..}) => {
                    if let Some(package_map_builder) = package_map_builder.as_deref_mut() {
                        package_map_builder.register_package(
                            abs_path.clone(),
                            abs_path.clone(),
                            &child_node.locator,
                        );
                    }

                    // SyncTree re-extracts user-deleted destinations
                    // automatically; we just need to flag for rebuild
                    // so the build cache doesn't short-circuit.
                    let dest_abs_path = abs_path.clone();

                    // Transitioning back to classic nmMode: drop the
                    // folder so SyncTree rewrites regular (nlink=1)
                    // files instead of reusing existing hardlinks.
                    if force_wipe_before_extract && dest_abs_path.fs_exists() {
                        let _ = dest_abs_path.fs_rm().ok_missing();
                    }

                    let dest_exists
                        = dest_abs_path.fs_exists();

                    if !dest_exists {
                        force_rebuild_locators.insert(child_node.locator.clone());
                    }

                    // The folder can be left alone when the previous
                    // install already materialized this exact archive
                    // here and nothing nests packages inside it (in
                    // either the previous or the new layout).
                    let has_nested_children
                        = child_node.children.as_ref().is_some_and(|children| !children.is_empty());

                    // Same source as the map builder: lockfile checksum
                    // first, install-state shadow for conditional
                    // locators.
                    let physical_locator
                        = child_node.locator.physical_locator();

                    let checksum = install.lockfile.entries
                        .get(&physical_locator)
                        .and_then(|entry| entry.checksum.as_ref())
                        .or_else(|| install.install_state.cache_checksums.get(&physical_locator));

                    let assume_up_to_date = dest_exists
                        && !has_nested_children
                        && previous_map.is_some_and(|previous_map| {
                            previous_map.matches_package(&abs_path, &child_node.locator, checksum)
                        });

                    // A folder that isn't up-to-date still holds the
                    // files of the same archive when an earlier install
                    // materialized it here (it's only synced again because
                    // of `--force`, or of the packages nested inside it).
                    // Its extra files are then kept, since some may come
                    // from its build (say, the `build/Release/*.node`
                    // bindings of native modules); the packages it used to
                    // host are pruned only by a full template expansion,
                    // though, unless it still hosts some.
                    let keeps_extra_files = !assume_up_to_date
                        && dest_exists
                        && content_map.is_some_and(|content_map| {
                            content_map.matches_package_content(&abs_path, &child_node.locator, checksum)
                                && (has_nested_children || !content_map.hosts_nested_packages(&abs_path))
                        });

                    // Leaf packages with a known checksum can be
                    // materialized as a copy-on-write clone of the
                    // unpacked store instead of file-by-file writes.
                    // Only fresh folders qualify: reconciling an
                    // existing one in place preserves its inode, which
                    // file watchers rely on across updates.
                    let use_clone = clone_store.is_some()
                        && !dest_exists
                        && !has_nested_children
                        && checksum.is_some();

                    if hardlinks_mode {
                        // Packages an earlier install nested here have
                        // to be removed, which `Any` would leave alone.
                        // Without a map, any `node_modules` counts.
                        let hosted_nested_packages = !has_nested_children && dest_exists && match previous_map {
                            Some(previous_map) => previous_map.hosts_nested_packages(&abs_path),
                            None => dest_abs_path.with_join_str("node_modules").fs_read_dir()
                                .is_ok_and(|mut entries| entries.next().is_some()),
                        };

                        if has_nested_children || hosted_nested_packages {
                            // The extractor owns the package's files; its
                            // `node_modules` is synced like any other.
                            workspace_nm_tree.register_entry(child_rel_path.clone(), SyncItem::Folder {
                                template: None,
                                assume_up_to_date: false,
                                preserve_extra: PreserveExtra::All,
                            })?;

                            let nested_node_modules = if has_nested_children {
                                SyncItem::Folder {
                                    template: None,
                                    assume_up_to_date: false,
                                    preserve_extra: PreserveExtra::None,
                                }
                            } else {
                                SyncItem::Missing
                            };

                            workspace_nm_tree.register_entry(child_rel_path.with_join_str("node_modules"), nested_node_modules)?;
                        } else {
                            // Hand off to the CAS extractor; `Any` keeps
                            // the parent walk from treating the folder as
                            // extraneous while leaving its contents alone.
                            workspace_nm_tree.register_entry(child_rel_path, SyncItem::Any)?;
                        }

                        // Nested packages replace whatever the archive
                        // bundles in `node_modules`, as in classic mode.
                        if !assume_up_to_date {
                            cas_extractions.push((dest_abs_path.clone(), child_node.locator.clone(), has_nested_children));
                        }
                    } else if use_clone {
                        workspace_nm_tree.register_entry(child_rel_path, SyncItem::Any)?;
                        clone_extractions.push((dest_abs_path.clone(), child_node.locator.clone()));
                    } else {
                        // Expanding the template otherwise removes the
                        // files that aren't part of the archive, the ones
                        // the package build wrote included; it must then
                        // run again
                        if !assume_up_to_date && !keeps_extra_files {
                            force_rebuild_locators.insert(child_node.locator.clone());
                        }

                        let preserve_extra = match keeps_extra_files {
                            true => PreserveExtra::All,
                            false => PreserveExtra::None,
                        };

                        workspace_nm_tree.register_entry(child_rel_path.clone(), SyncItem::Folder {
                            template: Some(SyncTemplate::Zip {
                                archive_path: archive_path.clone(),
                                inner_path: package_directory.relative_to(&archive_path)?,
                            }),
                            assume_up_to_date,
                            preserve_extra,
                        })?;

                        // The packages nested inside the folder replace
                        // the ones it held before (and the ones its
                        // archive bundles), whatever it keeps otherwise
                        if keeps_extra_files && has_nested_children {
                            workspace_nm_tree.register_entry(child_rel_path.with_join_str("node_modules"), SyncItem::Folder {
                                template: None,
                                assume_up_to_date: false,
                                preserve_extra: PreserveExtra::None,
                            })?;
                        }
                    }

                    canonical_build_locations
                        .entry(child_node.locator.clone())
                        .or_insert_with(|| dest_abs_path.relative_to(&project.project_cwd).unwrap_or_else(CrossVolumeError::into_absolute));
                },

                // Lazy packages are extracted here once needed (cf the
                // `lazy` module); the folder is kept as it is, along with
                // the packages nested inside it
                Some(PackageData::MissingZip {..}) if install.install_state.lazy_locators.contains(&child_node.locator.physical_locator()) => {
                    let has_nested_children
                        = child_node.children.as_ref().is_some_and(|children| !children.is_empty());

                    if has_nested_children {
                        workspace_nm_tree.register_entry(child_rel_path.clone(), SyncItem::Folder {
                            template: None,
                            assume_up_to_date: false,
                            preserve_extra: PreserveExtra::All,
                        })?;

                        workspace_nm_tree.register_entry(child_rel_path.with_join_str("node_modules"), SyncItem::Folder {
                            template: None,
                            assume_up_to_date: false,
                            preserve_extra: PreserveExtra::None,
                        })?;
                    } else {
                        workspace_nm_tree.register_entry(child_rel_path, SyncItem::Any)?;
                    }
                },

                Some(PackageData::MissingZip {..}) => {
                    // Nothing to do here
                },

                None => match child_node.locator.reference.unqualified_reference() {
                    Reference::Link(params) if Path::from_file_string(&params.path).is_ok_and(|path| path.is_absolute()) => {
                        let target_path
                            = Path::from_file_string(&params.path)?;

                        if let Some(package_map_builder) = package_map_builder.as_deref_mut() {
                            package_map_builder.register_package(
                                abs_path.clone(),
                                target_path.clone(),
                                &child_node.locator,
                            );
                        }

                        workspace_nm_tree.register_entry(child_rel_path, SyncItem::Symlink {
                            target_path,
                        })?;
                    },

                    _ => {
                        unreachable!("Expected package data for {}", ToHumanString::to_print_string(&child_node.locator.physical_locator()));
                    },
                },
            }
        }

        // Register bin symlinks for all direct dependencies of this node
        // Skip any bins that conflict with workspace binaries (workspace takes precedence)
        let mut binaries
            = collect_binaries_from_dependencies(install, node, &work_tree);

        // For root level, filter out bins that conflict with workspace binaries
        if node_rel_path.is_empty() {
            for bin_name in workspace_binaries.keys() {
                binaries.remove(bin_name);
            }
        }

        register_bin_symlinks_at_path(&mut workspace_nm_tree, &mut workspace_bin_shims, &node_rel_path, &binaries)?;
    }

    bin_shims.extend(workspace_bin_shims.into_iter().map(|(bin_rel_path, target_path)| {
        (workspace_abs_path.with_join(&bin_rel_path), target_path)
    }));

    Ok((workspace_nm_tree, workspace_abs_path))
}

/// Runs every workspace tree, then the CAS and clone extractions, on
/// the rayon pool. `block_in_place` keeps the heavy filesystem work
/// from starving the tokio worker the linker runs on.
fn run_workspace_trees(
    project: &Project,
    install: &Install,
    workspace_trees: Vec<(SyncTree<'static>, Path)>,
    cas_extractions: &[(Path, Locator, bool)],
    clone_store: Option<&Path>,
    clone_extractions: &[(Path, Locator)],
    bin_shims: &[(Path, Path)],
) -> Result<(), Error> {
    tokio::task::block_in_place(|| {
        use rayon::prelude::*;

        workspace_trees
            .par_iter()
            .try_for_each(|(workspace_nm_tree, workspace_abs_path)| -> Result<(), Error> {
                workspace_nm_tree
                    .run(workspace_abs_path.clone())?;

                // Always materialize node_modules: tools (and tests)
                // expect the directory to exist even when the
                // workspace has no deps.
                workspace_abs_path.fs_create_dir_all()?;

                Ok(())
            })?;

        if let Some(store_root) = clone_store {
            clone_extractions.par_iter().try_for_each(|(dest_abs_path, locator)| -> Result<(), Error> {
                let physical_locator
                    = locator.physical_locator();

                let package_data = install.package_data
                    .get(&physical_locator)
                    .unwrap_or_else(|| panic!("Expected package_data for {}", locator.to_print_string()));

                let checksum = install.lockfile.entries
                    .get(&physical_locator)
                    .and_then(|entry| entry.checksum.clone())
                    .or_else(|| install.install_state.cache_checksums.get(&physical_locator).cloned())
                    .expect("Clone extractions are only planned for packages with a checksum");

                let store_entry = linker::helpers::ensure_unpacked_store_entry(
                    store_root,
                    &physical_locator,
                    &checksum,
                    package_data,
                )?;

                if linker::helpers::clone_package_from_store(dest_abs_path, &store_entry).is_err() {
                    // The volumes may not support clones after all
                    // (say, the store was probed against another
                    // mount); extract the archive like before.
                    let _ = dest_abs_path.fs_rm().ok_missing();
                    linker::helpers::extract_zip_entries_to(dest_abs_path, package_data)?;
                }

                Ok(())
            })?;
        }

        run_cas_extractions(project, install, cas_extractions)?;

        write_bin_shims(bin_shims)
    })
}

fn build_requests_from_locations(
    project: &Project,
    install: &Install,
    tree: &ResolutionTree,
    island_id: Option<&str>,
    canonical_build_locations: &BTreeMap<Locator, Path>,
    force_rebuild_locators: &BTreeSet<Locator>,
    dependencies_meta: &Vec<(VersionFilter, PackageMeta)>,
) -> Result<BuildRequests, Error> {
    let mut all_build_entries
        = Vec::<BuildRequest>::new();
    let mut package_build_entries
        = BTreeMap::<Locator, usize>::new();

    for (locator, build_cwd) in canonical_build_locations {
        // Virtual locators share their build with the physical one.
        if locator.reference.is_virtual_reference() {
            continue;
        }

        let physical = locator.physical_locator();

        let Some(physical_package_data) = install.package_data.get(&physical) else {
            continue;
        };

        let Some(resolution) = tree.locator_resolutions.get(locator) else {
            continue;
        };

        let info = linker::helpers::get_package_internal_info(
            project,
            install,
            tree,
            dependencies_meta,
            locator,
            resolution,
            physical_package_data,
        );

        if info.build_step.is_noop() {
            continue;
        }

        package_build_entries.insert(locator.clone(), all_build_entries.len());

        all_build_entries.push(build::BuildRequest {
            cwd: build_cwd.clone(),
            locator: locator.clone(),
            island_id: island_id.map(|island_id| island_id.to_string()),
            build_step: info.build_step,
            allowed_to_fail: tree.optional_builds.contains(locator),
            force_rebuild: force_rebuild_locators.contains(locator),
            inline_builds: install.inline_builds,
        });
    }

    let dependencies = linker::helpers::populate_build_entry_dependencies(
        &package_build_entries,
        &tree.locator_resolutions,
        &tree.descriptor_to_locator,
    )?;

    Ok(BuildRequests {
        entries: all_build_entries,
        dependencies,
    })
}

pub async fn link_island_nm(
    project: &Project,
    install: &Install,
    island: &crate::island::ResolvedIsland,
) -> Result<LinkResult, Error> {
    let mut packages_by_location
        = BTreeMap::new();

    let mut canonical_build_locations
        = BTreeMap::new();
    let mut force_rebuild_locators
        = BTreeSet::new();
    let mut cas_extractions
        = Vec::new();
    let mut clone_extractions
        = Vec::new();
    let mut bin_shims
        = Vec::new();
    let mut package_maps
        = Vec::new();
    let mut workspace_trees
        = Vec::new();

    let clone_store
        = clone_store_for(project);

    // The island only installs what it resolved: the same packages may
    // have other dependencies in the rest of the project
    let tree
        = install.install_state.island_resolution_tree(&island.id);

    for workspace_ident in &island.workspace_idents {
        let workspace = project.workspace_by_ident(workspace_ident)?;
        let workspace_locator = workspace.locator();
        let package_map_base_path
            = workspace.path.with_join_str("node_modules");
        let mut package_map_builder
            = NodeModulesPackageMapBuilder::new_at(project, install, tree, package_map_base_path.clone());

        let previous_map = PreviousPackageMap::load(
            project,
            install,
            &project.package_map_path(Some(workspace)),
            package_map_base_path.clone(),
        );

        let mut work_tree = WorkTree::new_for_island_workspace(
            project,
            tree,
            workspace_locator,
        );

        let mut hoister
            = Hoister::new(&mut work_tree);

        hoister.hoist();

        workspace_trees.push(generate_workspace_node_modules(
            project,
            install,
            &work_tree,
            0,
            Some(&mut package_map_builder),
            previous_map.as_ref(),
            clone_store.as_ref(),
            &mut packages_by_location,
            &mut canonical_build_locations,
            &mut force_rebuild_locators,
            &mut cas_extractions,
            &mut clone_extractions,
            &mut bin_shims,
        )?);

        package_maps.push((
            project.package_map_path(Some(workspace)),
            package_map_builder.build()?,
        ));
    }

    run_workspace_trees(project, install, workspace_trees, &cas_extractions, clone_store.as_ref(), &clone_extractions, &bin_shims)?;

    for (package_map_path, package_map) in package_maps {
        persist_package_map_at(&package_map_path, &package_map)?;
    }

    let dependencies_meta
        = linker::helpers::TopLevelConfiguration::from_project(project);

    let build_requests = build_requests_from_locations(
        project,
        install,
        tree,
        Some(&island.id),
        &canonical_build_locations,
        &force_rebuild_locators,
        &dependencies_meta,
    )?;

    Ok(LinkResult {
        packages_by_location,
        build_requests,
    })
}

fn nm_mode_token(mode: zpm_config::NmMode) -> &'static str {
    match mode {
        zpm_config::NmMode::Classic => "classic",
        zpm_config::NmMode::HardlinksLocal => "hardlinks-local",
        zpm_config::NmMode::HardlinksGlobal => "hardlinks-global",
    }
}

/// True when `nmMode` differs from the previous install — switching
/// `hardlinks-*` → `classic` has to break existing hardlinks.
fn nm_mode_transitioned(project: &Project) -> bool {
    let current = nm_mode_token(project.config.settings.nm_mode.value);
    let previous = project.install_state.as_ref()
        .and_then(|state| state.nm_mode.as_deref());
    match previous {
        None => false,
        Some(prev) => prev != current,
    }
}

/// Routes hardlink-mode extractions through a content-aware extractor.
/// `hardlinks-local` keeps the dedup table in memory (first
/// destination doubles as canonical copy); `hardlinks-global` shares
/// the dedup index across projects via the global CAS.
fn run_cas_extractions(
    project: &Project,
    install: &Install,
    cas_extractions: &[(Path, Locator, bool)],
) -> Result<(), Error> {
    if cas_extractions.is_empty() {
        return Ok(());
    }

    use rayon::prelude::*;

    let fallbacks
        = linker::helpers::CopyFallbacks::new();

    match project.config.settings.nm_mode.value {
        zpm_config::NmMode::HardlinksLocal => {
            let local_index = linker::helpers::LocalDedupIndex::new();

            cas_extractions.par_iter().try_for_each(|(dest_abs_path, locator, skip_node_modules)| {
                let package_data = install.package_data
                    .get(&locator.physical_locator())
                    .unwrap_or_else(|| panic!("Expected package_data for {}", locator.to_print_string()));

                linker::helpers::fs_extract_archive_with_local_dedup(
                    dest_abs_path,
                    package_data,
                    &local_index,
                    *skip_node_modules,
                    &fallbacks,
                ).map(|_| ())
            })?;

            fallbacks.warn_if_any(None, &project.project_cwd);
        },
        zpm_config::NmMode::HardlinksGlobal => {
            let index_root = project.config.settings.global_folder.value
                .with_join_str("index");

            cas_extractions.par_iter().try_for_each(|(dest_abs_path, locator, skip_node_modules)| {
                let package_data = install.package_data
                    .get(&locator.physical_locator())
                    .unwrap_or_else(|| panic!("Expected package_data for {}", locator.to_print_string()));

                linker::helpers::fs_extract_archive_with_cas(dest_abs_path, package_data, &index_root, *skip_node_modules, &fallbacks)
                    .map(|_| ())
            })?;

            fallbacks.warn_if_any(Some(&index_root), &project.project_cwd);
        },
        zpm_config::NmMode::Classic => {},
    }

    Ok(())
}

/// Warns when portals are present. Node resolves through the
/// symlink's target, so without `--preserve-symlinks` it can't see
/// dependencies hoisted into the parent's node_modules.
fn warn_about_portals_if_any(install: &Install) {
    let has_portal = install.install_state.resolution_trees()
        .flat_map(|tree| tree.locator_resolutions.keys())
        .any(|locator| locator.reference.physical_reference().is_portal());

    if !has_portal {
        return;
    }

    crate::report::if_active(|report| {
        report.warn(
            "Portals are in use. Make sure to set --preserve-symlinks (or NODE_PRESERVE_SYMLINKS_MAIN=1) so node can resolve hoisted dependencies through the portal symlink.".to_string(),
        );
    });
}

/// Fails the install when an external portal has direct deps that
/// couldn't hoist into the portal's parent (a conflicting locator is
/// already there). Portal targets are read-only by convention, so we
/// can't write the dep nested under them. Internal portals
/// (project-relative paths) are exempt.
fn check_external_portal_conflicts(
    project: &Project,
    install: &Install,
    work_tree: &hoist::WorkTree,
) -> Result<(), Error> {
    let mut has_conflict = false;

    for node in &work_tree.nodes {
        // Peer-bearing portals wear a Virtual reference; unwrap for
        // the type check and keep `node.locator` for display.
        if !node.locator.reference.physical_reference().is_portal() {
            continue;
        }

        let Some(children) = &node.children else {
            continue;
        };

        if children.is_empty() {
            continue;
        }

        let Some(parent_idx) = node.parent_idx else {
            continue;
        };

        let parent_node = &work_tree.nodes[parent_idx];

        let Some(parent_children) = parent_node.children.as_ref() else {
            continue;
        };

        let package_directory = install.package_data
            .get(&node.locator.physical_locator())
            .and_then(|pd| match pd {
                PackageData::Local { package_directory, .. } => Some(package_directory),
                _ => None,
            });

        let is_internal = package_directory
            .map(|pd| project.project_cwd.contains(pd))
            .unwrap_or(false);

        if is_internal {
            continue;
        }

        for (child_ident, &child_idx) in children {
            let child_locator
                = &work_tree.nodes[child_idx].locator;

            let parent_locator = parent_children.get(child_ident)
                .map(|&idx| &work_tree.nodes[idx].locator);

            // If a sibling portal under the same parent originally
            // declared the conflicting version, blame it explicitly —
            // the hoister picked its copy first.
            let sibling_portal = parent_locator
                .and_then(|parent_loc| {
                    parent_children.iter()
                        .filter_map(|(_, &sibling_idx)| {
                            let sibling = &work_tree.nodes[sibling_idx];
                            if sibling_idx == child_idx {
                                return None;
                            }
                            if !sibling.locator.reference.physical_reference().is_portal() {
                                return None;
                            }
                            let original = sibling.dependencies.get(child_ident)?;
                            if original == parent_loc {
                                Some(&sibling.locator)
                            } else {
                                None
                            }
                        })
                        .next()
                });

            crate::report::if_active(|report| {
                match (parent_locator, sibling_portal) {
                    (Some(parent_locator), Some(sibling_locator)) => {
                        report.warn(format!(
                            "{}: dependency {} conflicts with dependency {} from sibling portal {}",
                            node.locator.to_print_string(),
                            child_locator.to_print_string(),
                            parent_locator.to_print_string(),
                            sibling_locator.ident.to_print_string(),
                        ));
                    },
                    (Some(parent_locator), None) => {
                        report.warn(format!(
                            "{}: dependency {} conflicts with parent dependency {}",
                            node.locator.to_print_string(),
                            child_locator.to_print_string(),
                            parent_locator.to_print_string(),
                        ));
                    },
                    (None, _) => {
                        report.warn(format!(
                            "{}: dependency {} can't be hoisted into the parent and the portal target is external",
                            node.locator.to_print_string(),
                            child_locator.to_print_string(),
                        ));
                    },
                }
            });

            has_conflict = true;
        }
    }

    if has_conflict {
        return Err(Error::SilentError);
    }

    Ok(())
}

pub async fn link_project_nm(project: &Project, install: &Install) -> Result<LinkResult, Error> {
    warn_about_portals_if_any(install);

    let tree
        = &install.install_state.resolution_tree;

    let mut work_tree
        = WorkTree::new(project, tree);

    let mut hoister
        = Hoister::new(&mut work_tree);

    let mut packages_by_location
        = BTreeMap::new();

    let mut canonical_build_locations
        = BTreeMap::new();
    let mut force_rebuild_locators
        = BTreeSet::new();
    let mut cas_extractions
        = Vec::new();
    let mut clone_extractions
        = Vec::new();
    let mut bin_shims
        = Vec::new();

    hoister.hoist();

    check_external_portal_conflicts(project, install, &work_tree)?;

    let mut package_map_builder
        = NodeModulesPackageMapBuilder::new(project, install, tree);

    let previous_map = PreviousPackageMap::load(
        project,
        install,
        &project.package_map_path(None),
        project.nm_path(),
    );

    let clone_store
        = clone_store_for(project);

    let mut project_queue
        = vec![0usize];

    let mut workspace_trees
        = Vec::new();

    while let Some(workspace_node_idx) = project_queue.pop() {
        let workspace_node
            = &work_tree.nodes[workspace_node_idx];

        project_queue.extend_from_slice(&workspace_node.workspaces_idx);

        // The islands sync the `node_modules` folders of their workspaces
        // themselves (cf `link_island_nm`). Syncing them here as well would
        // remove what the islands installed, which they'd then have to
        // install and build again, on every install.
        if workspace_node.linked_by_island {
            continue;
        }

        workspace_trees.push(generate_workspace_node_modules(
            project,
            install,
            &work_tree,
            workspace_node_idx,
            Some(&mut package_map_builder),
            previous_map.as_ref(),
            clone_store.as_ref(),
            &mut packages_by_location,
            &mut canonical_build_locations,
            &mut force_rebuild_locators,
            &mut cas_extractions,
            &mut clone_extractions,
            &mut bin_shims,
        )?);
    }

    run_workspace_trees(project, install, workspace_trees, &cas_extractions, clone_store.as_ref(), &clone_extractions, &bin_shims)?;

    persist_package_map(project, &package_map_builder.build()?)?;

    let dependencies_meta
        = linker::helpers::TopLevelConfiguration::from_project(project);

    let build_requests = build_requests_from_locations(
        project,
        install,
        tree,
        None,
        &canonical_build_locations,
        &force_rebuild_locators,
        &dependencies_meta,
    )?;

    Ok(LinkResult {
        packages_by_location,
        build_requests,
    })
}
