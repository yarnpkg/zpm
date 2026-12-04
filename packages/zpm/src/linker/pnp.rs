use std::{collections::{BTreeMap, BTreeSet}, str::FromStr};

use zpm_config::PnpFallbackMode;
use zpm_parsers::JsonDocument;
use zpm_primitives::{Ident, Locator, Reference};
use zpm_utils::{CrossVolumeError, IoResultExt, Path, SyncEntryKind, ToHumanString};
use sha2::{Sha512, Digest};
use hex;
use itertools::Itertools;
use rayon::prelude::*;
use serde::{Serialize, Serializer};
use serde_with::serde_as;
use zpm_utils::ToFileString;

use crate::{
    build,
    error::Error,
    fetchers::{PackageData, PackageLinking},
    install::Install,
    linker::{self, LinkResult},
    misc,
    project::Project,
};

const PNP_CJS_TEMPLATE: &[u8] = std::include_bytes!("pnp-cjs.brotli.dat");
const PNP_MJS_TEMPLATE: &[u8] = std::include_bytes!("pnp-mjs.brotli.dat");

fn make_virtual_path(base: &Path, component: &str, to: &Path) -> Path {
    if base.basename() != Some("__virtual__") {
        panic!("Assertion failed: Virtual folders must be named '__virtual__'");
    }

    // Virtual paths are resolved by the PnP runtime within the portable
    // namespace, where a relative path may lead to another volume
    let rel_to = to
       .relative_to(base)
       .unwrap_or_else(CrossVolumeError::into_portable_relative);

    let components = rel_to
        .components()
        .collect::<Vec<_>>();

    let mut components_iter
        = components.iter();

    let depth = components_iter
        .peeking_take_while(|&c| *c == "..")
        .count();

    // On Windows, the first component is a drive when the target lives on
    // another one than the virtual folder (`../../../D:/foo`); it must be
    // kept as a regular segment for the path to remain a virtual one.
    let final_components = &components[depth..];
    let full_virtual_path = base
        .with_join_str(format!("hash-{component}"))
        .with_join_str(&(depth - 1).to_string())
        .with_join_segments(final_components.iter().copied());

    full_virtual_path
}

// Helper function to compute SHA512 hash and return as hex string
fn compute_sha512_hex(input: &str) -> String {
    let mut hasher = Sha512::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

// Generates a Yarn Berry-compatible hash. Used for Sharp packages
fn yarn_berry_hash(locator: &Locator) -> Result<String, Error> {
    let package_version = locator.reference.to_file_string();

    // Extract scope without '@' prefix, or empty string if no scope
    let package_scope = locator.ident.scope()
        .and_then(|scope| scope.strip_prefix('@'))
        .unwrap_or("");

    // Step 1: Hash the package identifier (scope + name)
    let package_identifier = format!("{}{}", package_scope, locator.ident.name());
    let identifier_hash = compute_sha512_hex(&package_identifier);

    // Step 2: Hash the combination of identifier hash and version
    let combined_input = format!("{}{}", identifier_hash, package_version);
    let final_hash = compute_sha512_hex(&combined_input);

    // Return first 10 characters to match Yarn Berry's hash length
    Ok(final_hash[..10].to_string())
}

#[serde_as]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PnpReference(Locator);

impl ToFileString for PnpReference {
    fn to_file_string(&self) -> String {
        let serialized_locator = self.0.reference.to_file_string();

        let mut final_str = String::new();
        final_str.push_str(&serialized_locator);

        if let Some(parent) = &self.0.parent {
            final_str.push_str("::parent=");
            final_str.push_str(&parent.to_file_string());
        }

        final_str
    }
}

impl Serialize for PnpReference {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error> where S: Serializer {
        serializer.serialize_str(&self.to_file_string())
    }
}

#[serde_as]
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
enum PnpDependencyTarget {
    Simple(PnpReference),
    Alias((Ident, PnpReference)),
    Missing(Option<()>),
}

#[serde_as]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PnpPackageInformation {
    package_location: String,
    #[serde_as(as = "Vec<(_, _)>")]
    package_dependencies: BTreeMap<Ident, PnpDependencyTarget>,
    package_peers: Vec<Ident>,
    link_type: PackageLinking,
    discard_from_lookup: bool,
}

#[derive(Debug, Clone, Serialize)]
struct PnpDependencyTreeRoot {
    name: Ident,
    reference: Reference,
}

#[serde_as]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PnpState {
    enable_top_level_fallback: bool,
    #[serde_as(as = "Vec<(_, _)>")]
    fallback_pool: BTreeMap<Ident, PnpReference>,

    #[serde_as(as = "Vec<(_, _)>")]
    fallback_exclusion_list: BTreeMap<Ident, BTreeSet<PnpReference>>,

    ignore_pattern_data: Option<Vec<String>>,

    #[serde_as(as = "Vec<(_, Vec<(_, _)>)>")]
    package_registry_data: BTreeMap<Option<Ident>, BTreeMap<Option<PnpReference>, PnpPackageInformation>>,
    dependency_tree_roots: Vec<PnpDependencyTreeRoot>,
}

/**
 * We use this function rather than JsonDocument::to_string_pretty because we want a single quote string, to
 * avoid having to escape the very common double quote found in the JSON payload.
 */
fn single_quote_stringify(s: &str) -> String {
    let mut escaped
        = String::with_capacity(s.len() * 110 / 100);

    escaped.push('\'');

    for c in s.chars() {
        if matches!(c, '\'' | '\n' | '\\') {
            escaped.push('\\');
        }

        escaped.push(c);
    }

    escaped.push('\'');

    escaped
}

fn generate_inline_files(project: &Project, state: &PnpState) -> Result<(), Error> {
    let script = vec![
        project.config.settings.pnp_shebang.value.as_str(), "\n",
        "/* eslint-disable */\n",
        "// @ts-nocheck\n",
        "\"use strict\";\n",
        "\n",
        "const RAW_RUNTIME_STATE =\n",
        &single_quote_stringify(&JsonDocument::to_string_pretty(&state)?), ";\n",
        "\n",
        "function $$SETUP_STATE(hydrateRuntimeState, basePath) {\n",
        "  return hydrateRuntimeState(JSON.parse(RAW_RUNTIME_STATE), {basePath: basePath || __dirname});\n",
        "}\n",
        &misc::unpack_brotli_data(PNP_CJS_TEMPLATE)?,
    ].join("");

    project.pnp_path()
        .fs_create_parent()?
        .fs_change(script, false)?;

    Ok(())
}

fn generate_split_setup(project: &Project, state: &PnpState) -> Result<(), Error> {
    let script = vec![
        project.config.settings.pnp_shebang.value.as_str(), "\n",
        "/* eslint-disable */\n",
        "// @ts-nocheck\n",
        "\"use strict\";\n",
        "\n",
        "function $$SETUP_STATE(hydrateRuntimeState, basePath) {\n",
        "  const fs = require('fs');\n",
        "  const path = require('path');\n",
        "  const pnpDataFilepath = path.resolve(__dirname, '.pnp.data.json');\n",
        "  return hydrateRuntimeState(JSON.parse(fs.readFileSync(pnpDataFilepath, 'utf8')), {basePath: basePath || __dirname});\n",
        "}\n",
        &misc::unpack_brotli_data(PNP_CJS_TEMPLATE)?,
    ].join("");

    project.pnp_path()
        .fs_create_parent()?
        .fs_change(script, false)?;

    project.pnp_data_path()
        .fs_create_parent()?
        .fs_change(format!("{}\n", JsonDocument::to_string(&state)?), false)?;

    Ok(())
}

pub async fn link_project_pnp<'a>(project: &'a Project, install: &'a Install) -> Result<LinkResult, Error> {
    let tree
        = linker::helpers::main_linker_tree(install);
    let tree
        = tree.as_ref();

    let nm_path = project.project_cwd
        .with_join_str("node_modules");

    let virtual_folder = project.project_cwd
        .with_join(&project.config.settings.virtual_folder.value);

    linker::helpers::fs_remove_nm(nm_path)?;

    let dependencies_meta
        = linker::helpers::TopLevelConfiguration::from_project(project);

    let mut packages_by_location
        = BTreeMap::new();

    let mut package_registry_data: BTreeMap<_, BTreeMap<_, _>>
        = BTreeMap::new();
    let mut dependency_tree_roots
        = Vec::new();

    let mut all_build_entries
        = Vec::new();
    let mut package_build_entries
        = BTreeMap::new();

    let unplugged_path
        = project.unplugged_path();

    // Not going through `fs_read_dir`, as the folder is often missing and
    // that shouldn't build a `PathError`
    let mut extraneous_unplugged_packages
        = std::fs::read_dir(unplugged_path.to_path_buf())
            .ok_missing()
            .map_err(zpm_utils::PathError::from)?
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| Path::try_from(entry.path()).ok())
            .collect::<BTreeSet<_>>();

    let mut concrete_unplugged_packages
        = BTreeMap::new();

    // Extracted in parallel once we know all of them; it's by far the most
    // expensive part of the link step (some packages weigh 100MB+). Keyed
    // by destination so that no folder ever gets two concurrent writers.
    let mut pending_extractions
        = BTreeMap::new();

    for (locator, resolution) in &tree.locator_resolutions {
        let physical_package_data = install.package_data.get(&locator.physical_locator())
            .unwrap_or_else(|| panic!("Failed to find physical package data for {}", locator.physical_locator().to_print_string()));

        let mut package_dependencies: BTreeMap<Ident, PnpDependencyTarget> = resolution.dependencies.iter().map(|(ident, descriptor)| {
            let dependency_resolution = tree.descriptor_to_locator.get(descriptor)
                .unwrap_or_else(|| panic!("Failed to find dependency resolution for {}", descriptor.to_print_string()));

            let dependency_target = if &dependency_resolution.ident == ident {
                PnpDependencyTarget::Simple(PnpReference(dependency_resolution.clone()))
            } else {
                PnpDependencyTarget::Alias((dependency_resolution.ident.clone(), PnpReference(dependency_resolution.clone())))
            };

            (ident.clone(), dependency_target)
        }).collect();

        for peer in &resolution.missing_peer_dependencies {
            package_dependencies.entry(peer.clone())
                .or_insert(PnpDependencyTarget::Missing(None));
        }

        package_dependencies.entry(locator.ident.clone())
            .or_insert(PnpDependencyTarget::Simple(PnpReference(locator.clone())));

        let mut package_peers = resolution.peer_dependencies.keys()
            .cloned()
            .collect::<Vec<_>>();

        package_peers.sort();

        let rel_path
            = physical_package_data.package_subpath();

        let mut package_location_abs = physical_package_data.data_root()
            .with_join(&rel_path);

        if let Reference::Virtual(params) = &locator.reference {
            package_location_abs = make_virtual_path(
                &virtual_folder,
                &params.hash.to_file_string()[..16],
                &package_location_abs,
            );
        }

        let discard_from_lookup = match physical_package_data {
            PackageData::Local {is_synthetic_package, ..} => *is_synthetic_package,
            _ => false,
        };

        let package_build_info = linker::helpers::get_package_internal_info(
            project,
            install,
            &dependencies_meta,
            &locator,
            &resolution,
            &physical_package_data,
        );

        let is_lazy
            = install.install_state.lazy_locators.contains(&locator.physical_locator());

        let mut is_physically_on_disk = false;
        let mut is_freshly_unplugged = false;

        if locator.reference.is_disk_reference() {
            is_physically_on_disk = true;
        } else if package_build_info.must_extract || is_lazy {
            // Lazy packages get extracted to their unplugged folder once
            // they're needed (cf the `lazy` module)
            let package_unplugged_wrapper_path = unplugged_path
                .with_join_str(format!("{}-{}-{}", locator.ident.slug(), locator.reference.slug(), yarn_berry_hash(locator)?));

            package_location_abs = package_unplugged_wrapper_path
                .with_join(&physical_package_data.package_subpath());

            // What may have been extracted for a lazy package is kept
            if is_lazy {
                extraneous_unplugged_packages.remove(&package_unplugged_wrapper_path);
            }

            if !matches!(physical_package_data, PackageData::MissingZip {..}) {
                extraneous_unplugged_packages.remove(&package_unplugged_wrapper_path);

                concrete_unplugged_packages.insert(
                    locator.clone(),
                    package_location_abs.clone(),
                );

                is_freshly_unplugged
                    = !linker::helpers::is_extracted(&package_location_abs);

                pending_extractions.entry(package_location_abs.clone())
                    .or_insert((locator.physical_locator(), physical_package_data));
            }

            is_physically_on_disk = true;
        }

        let package_location_rel = package_location_abs
            .relative_to(&project.project_cwd);

        // The PnP runtime joins the locations onto the folder of its
        // manifest and can't be given absolute ones; since it does so
        // within the portable namespace, a relative path can lead to
        // another volume there (`../../D:/foo/`).
        let mut package_location = package_location_rel.clone()
            .unwrap_or_else(CrossVolumeError::into_portable_relative)
            .to_file_string();

        let package_location_rel = package_location_rel
            .unwrap_or_else(CrossVolumeError::into_absolute);

        // The location of the lazy packages we skipped is where they'll be
        // extracted once needed
        if !matches!(physical_package_data, PackageData::MissingZip {..}) || is_lazy {
            packages_by_location.insert(
                package_location_rel.clone(),
                locator.clone(),
            );
        }

        if package_location.is_empty() {
            package_location = "./".to_string();
        }

        if !package_location.ends_with('/') {
            package_location.push('/');
        }

        if !package_location.starts_with("./") && !package_location.starts_with("../") {
            package_location.insert_str(0, "./");
        }

        package_registry_data.entry(Some(locator.ident.clone()))
            .or_default()
            .insert(Some(PnpReference(locator.clone())), PnpPackageInformation {
                package_location,
                package_dependencies,
                package_peers,
                link_type: physical_package_data.link_type(),
                discard_from_lookup,
            });

        // Virtualized locators share their build with the physical
        // counterpart — only the physical entry should drive a build.
        if locator.reference.is_virtual_reference() {
            continue;
        }

        if !package_build_info.build_step.is_noop() {
            let build_cwd = match &package_build_info.build_step {
                build::BuildStep::Commands(_) if !is_physically_on_disk => {
                    let build_dir_base
                        = Path::temp_dir_pattern("zpm-<>")?;

                    let build_dir
                        = build_dir_base
                            .with_join_str(format!("build/{}", locator.slug()));

                    build_dir
                        .fs_create_dir_all()?;

                    build_dir.relative_to(&project.project_cwd)
                        .unwrap_or_else(CrossVolumeError::into_absolute)
                },

                _ => {
                    package_location_rel.clone()
                },
            };

            package_build_entries.insert(
                locator.clone(),
                all_build_entries.len(),
            );

            all_build_entries.push(build::BuildRequest {
                cwd: build_cwd,
                locator: locator.clone(),
                build_step: package_build_info.build_step,
                allowed_to_fail: install.install_state.resolution_tree.optional_builds.contains(locator),
                force_rebuild: is_freshly_unplugged,
                inline_builds: install.inline_builds,
            });
        }
    }

    // On Linux the files are copied from packs with `copy_file_range`
    // rather than read from the archives and written back; there's no
    // such call on the other platforms
    let pack_root = cfg!(target_os = "linux").then(|| {
        project.config.settings.global_folder.value
            .with_join_str("packs")
    });

    pending_extractions.into_par_iter()
        .try_for_each(|(destination, (physical_locator, package_data))| {
            let Some(pack_root) = &pack_root else {
                return linker::helpers::fs_extract_archive(&destination, package_data).map(|_| ());
            };

            let checksum = install.lockfile.entries
                .get(&physical_locator)
                .and_then(|entry| entry.checksum.clone())
                .or_else(|| install.install_state.cache_checksums.get(&physical_locator).cloned());

            linker::helpers::fs_extract_archive_from_pack(&destination, package_data, &physical_locator, checksum.as_ref(), pack_root)
                .map(|_| ())
        })?;

    for path in extraneous_unplugged_packages {
        path.fs_rm()?;
    }

    // Native dynamic libraries sometimes have runtime dependencies on other dynamic libraries. They
    // address that by using rpath to encode the place where those dependencies can be found. In
    // typical node_modules structures that's either node_modules/<dependency_name>, or one of the
    // parent folders. In PnP installs it's trickier because the unplugged folder is flat, so all
    // entries inside it have arbitrary hashes.
    //
    // To solve this, detect cases where an unplugged package depends on another unplugged package
    // and create a symlink between them in node_modules/<dependency_name>. See `sharp` for an example.

    for (locator, package_location_abs) in &concrete_unplugged_packages {
        let resolution
            = tree.locator_resolutions.get(locator)
                .expect("Failed to find resolution for unplugged package");

        let mut symlinks_to_create
            = BTreeMap::new();

        for descriptor in resolution.dependencies.values() {
            let dependency
                = tree.descriptor_to_locator.get(descriptor)
                    .expect("Failed to find dependency resolution");

            let dependency_locator
                = dependency.physical_locator();

            let Some(dependency_location_abs) = concrete_unplugged_packages.get(&dependency_locator) else {
                continue;
            };

            symlinks_to_create.insert(
                Path::from_str(&dependency.ident.as_str())?,
                SyncEntryKind::Symlink(dependency_location_abs.clone()),
            );
        }

        package_location_abs
            .with_join_str("node_modules")
            .fs_create_dir_all()?
            .fs_sync_dir(symlinks_to_create, project.config.settings.win_link_type.value.into())
            .map_err(Error::from)?;
    }

    for descriptor in &install.roots {
        let workspace = project
            .try_workspace_by_descriptor(&descriptor)?
            .expect("Install roots are expected to always be workspaces");

        let locator
            = workspace.locator();

        if workspace.path == project.project_cwd {
            let entry = package_registry_data
                .get(&Some(locator.ident.clone()))
                .expect("Failed to find workspace entry")
                .get(&Some(PnpReference(locator.clone())))
                .expect("Failed to find workspace entry")
                .clone();

            package_registry_data
                .entry(None)
                .or_default()
                .entry(None)
                .or_insert(entry);
        }

        dependency_tree_roots.push(PnpDependencyTreeRoot {
            name: locator.ident,
            reference: locator.reference,
        });
    }

    let enable_top_level_fallback
        = project.config.settings.pnp_fallback_mode.value != PnpFallbackMode::None;

    let mut fallback_exclusion_list: BTreeMap<Ident, BTreeSet<PnpReference>>
        = BTreeMap::new();

    let mut fallback_pool
        = BTreeMap::new();

    if project.config.settings.pnp_fallback_mode.value != PnpFallbackMode::None {
        for locator in tree.locator_resolutions.keys() {
            if let Reference::WorkspaceIdent(_) = locator.physical_locator().reference {
                continue;
            }

            fallback_pool.entry(locator.ident.clone())
                .or_insert_with(|| PnpReference(locator.clone()));
        }
    }

    if project.config.settings.pnp_fallback_mode.value == PnpFallbackMode::DependenciesOnly {
        for locator in tree.locator_resolutions.keys() {
            if let Reference::WorkspaceIdent(_) = locator.physical_locator().reference {
                fallback_exclusion_list.entry(locator.ident.clone())
                    .or_default()
                    .insert(PnpReference(locator.clone()));
            }
        }
    }

    let mut ignore_pattern_data: Vec<String> = project.config.settings.pnp_ignore_patterns
        .iter()
        .map(|pattern| pattern.value.to_regex_string())
        .collect();

    // Add ignore patterns for island workspaces using node-modules linker
    for island in &install.resolved_islands {
        if island.linker == zpm_config::IslandLinker::NodeModules {
            for ws_ident in &island.workspace_idents {
                let workspace = project.workspace_by_ident(ws_ident)?;
                let escaped = regex::escape(&workspace.rel_path.to_file_string());
                ignore_pattern_data.push(format!("^{}(/.*)?$", escaped));
            }
        }
    }

    let state = PnpState {
        enable_top_level_fallback,
        fallback_exclusion_list,
        fallback_pool,

        ignore_pattern_data: match ignore_pattern_data.is_empty() {
            true => None,
            false => Some(ignore_pattern_data),
        },

        package_registry_data,
        dependency_tree_roots,
    };

    if project.config.settings.pnp_enable_inlining.value {
        generate_inline_files(project, &state)?;
    } else {
        generate_split_setup(project, &state)?;
    }

    project.pnp_loader_path()
        .fs_change(&misc::unpack_brotli_data(PNP_MJS_TEMPLATE)?, false)?;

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
