use std::collections::{BTreeMap, BTreeSet, HashSet};

use pubgrub::{Reporter, VersionSet};
use zpm_primitives::{Descriptor, EcosystemName, Ident, Locator, WorkspaceIdentReference};
use zpm_utils::ToFileString;

use crate::cargo::workspace::{IslandCrates, describe_island_crates};
use crate::ecosystems::{DependencySlot, EcosystemExt, EcosystemRange, EcosystemReference, SolvedLocator, SolvedPackage};
use crate::error::Error;
use crate::install::{InstallContext, normalize_resolutions, verify_resolution_consistency};
use crate::island_provider::{IslandDependencyProvider, LockedVersions};
use crate::island_types::{IslandPackage, IslandPackageKey, IslandVersion, IslandVersionSet};
use crate::lockfile::{Lockfile, LockfileIsland};
use crate::linker;
use crate::overrides::{OverrideAction, OverrideSet};
use crate::project::{Project, Workspace, is_island_workspace};
use crate::report::{ReportContext, with_context_result};
use crate::resolvers::Resolution;

/// A resolved island: config globs have been evaluated against the
/// project's actual workspaces to produce the concrete set of workspace
/// idents and their root descriptors.
#[derive(Clone, Debug)]
pub struct ResolvedIsland {
    pub id: String,
    pub workspace_idents: BTreeSet<Ident>,
    pub root_descriptors: BTreeSet<Descriptor>,
    pub linker: zpm_config::IslandLinker,

    /// The ecosystem whose packages the linker of the island installs, which
    /// is the one of its workspaces
    pub ecosystem: EcosystemName,
    /// The crates of the island, for the ones reading Cargo.toml files
    pub crates: Option<IslandCrates>,

    /// The Python version of the island's own `.python-version`, once
    /// resolved (cf `Project::island_engines`)
    pub engine_python_version: Option<String>,
}

/// The result of resolving an island's dependency graph.
#[derive(Clone, Debug)]
pub struct IslandResolutionResult {
    pub island_id: String,
    pub input_hash: Option<zpm_utils::Hash64>,
    pub descriptor_to_locator: BTreeMap<Descriptor, Locator>,
    pub normalized_resolutions: BTreeMap<Locator, Resolution>,

    /// The dependencies of the workspaces of the island as they're
    /// declared, before any rule of the project got applied to them
    pub declared_dependencies: BTreeMap<Locator, BTreeMap<Ident, Descriptor>>,
}

/// Makes sure that each workspace is installed by a single island or by
/// the project, which only installs those of npm.
pub fn check_island_workspaces(project: &Project) -> Result<(), Error> {
    for workspace in &project.workspaces {
        let islands = project.config.settings.unstable_islands.iter()
            .filter(|(_, island)| is_island_workspace(island, workspace))
            .map(|(island_id, _)| island_id.clone())
            .collect::<Vec<_>>();

        if islands.len() > 1 {
            return Err(Error::WorkspaceInMultipleIslands {
                ident: workspace.name.clone(),
                islands,
            });
        }

        if islands.is_empty() && workspace.ecosystem != EcosystemName::DEFAULT {
            return Err(Error::WorkspaceOutsideIslands(workspace.name.clone(), workspace.ecosystem));
        }
    }

    Ok(())
}

/// Builds the islands of the project from its settings, making sure they can
/// install their workspaces. The ecosystem of an island is the one its linker
/// installs, and its workspaces are those of this ecosystem that its patterns
/// match: a pattern can match workspaces of other ecosystems as well (`*`),
/// but not only them.
pub fn resolve_islands(project: &Project, config_islands: &BTreeMap<String, zpm_config::IslandDefinition>) -> Result<Vec<ResolvedIsland>, Error> {
    let workspaces
        = &project.workspaces;

    check_island_workspaces(project)?;

    let mut resolved
        = Vec::new();

    for (island_id, island_def) in config_islands {
        let ecosystem
            = linker::island_linker_ecosystem(island_def.linker.value);

        for glob in &island_def.workspaces {
            let mut matches = workspaces.iter()
                .filter(|workspace| glob.value.check(&workspace.name))
                .peekable();

            if matches.peek().is_some() && matches.all(|workspace| workspace.ecosystem != ecosystem) {
                return Err(Error::IslandPatternWithoutWorkspaces {
                    island_id: island_id.clone(),
                    pattern: glob.value.to_file_string(),
                    ecosystem,
                    hint: match ecosystem {
                        EcosystemName::Pypi => " (the Python workspaces set `\"ecosystem\": \"pypi\"` in their package.json)",
                        _ => "",
                    },
                });
            }
        }

        let island_workspaces = workspaces.iter()
            .filter(|workspace| workspace.island.as_ref() == Some(island_id))
            .collect::<Vec<_>>();

        if island_workspaces.is_empty() {
            return Err(Error::EmptyIsland(island_id.clone()));
        }

        let crates = match ecosystem {
            EcosystemName::Cargo => Some(describe_island_crates(&project.project_cwd, project.cargo_workspace(island_id)?.clone(), &island_workspaces)?),
            _ => None,
        };

        resolved.push(ResolvedIsland {
            id: island_id.clone(),
            workspace_idents: island_workspaces.iter().map(|workspace| workspace.name.clone()).collect(),
            root_descriptors: island_workspaces.iter().map(|workspace| workspace.descriptor()).collect(),
            linker: island_def.linker.value,
            ecosystem,
            crates,
            engine_python_version: None,
        });
    }

    Ok(resolved)
}

/// The Cargo islands of a project, for the commands needing to know more
/// about its crates than their workspaces tell.
pub fn resolve_cargo_islands(project: &Project) -> Result<Vec<ResolvedIsland>, Error> {
    let definitions = project.config.settings.unstable_islands.iter()
        .filter(|(_, definition)| definition.linker.value == zpm_config::IslandLinker::Cargo)
        .map(|(island_id, definition)| (island_id.clone(), definition.clone()))
        .collect();

    resolve_islands(project, &definitions)
}

/// The islands with a `.python-version` of their own resolve their PyPI
/// packages for it, so its version must be known before anything else.
pub async fn resolve_island_engines(ctx: &InstallContext<'_>, lockfile: &Lockfile, islands: &mut [ResolvedIsland]) -> Result<(), Error> {
    let Some(project) = ctx.project else {
        return Ok(());
    };

    for island in islands {
        let Some(range) = project.island_engines.get(&island.id).and_then(|engines| engines.python.as_ref()) else {
            continue;
        };

        island.engine_python_version
            = crate::builtins::python::resolve_island_python_version(ctx, lockfile, &island.id, range).await?;
    }

    Ok(())
}

/// Resolve a single island's dependency graph.
///
/// Two-phase strategy:
/// 1. Try lockfile: if all transitive deps are present, reuse them.
/// 2. Run pubgrub with on-demand metadata fetching, using locked
///    versions as preferred.
pub async fn resolve_island(
    island: &ResolvedIsland,
    ctx: &InstallContext<'_>,
    lockfile: &Lockfile,
) -> Result<IslandResolutionResult, Error> {
    // Phase 2: Build locked_versions map (preferred locators from lockfile)
    let mut locked_versions = build_locked_versions(island, lockfile);

    // The versions of the lockfile a project is imported from fill the gaps
    // of ours rather than only replacing a missing one: importing a project
    // again (say, with its extras this time) keeps the versions that were
    // locked for the packages our lockfile doesn't have yet
    for locator in ctx.island_enforced_versions.get(&island.id).into_iter().flatten() {
        locked_versions.lock(locator);
    }

    // Phase 3: Build root_deps (workspace singletons) and workspace_deps
    let project = ctx.project
        .expect("Project is required for island resolution");

    let island_ctx
        = island_context(ctx, island);

    let mut declared_dependencies
        = BTreeMap::new();

    let mut root_deps: BTreeMap<IslandPackage, IslandVersionSet> = BTreeMap::new();
    let mut workspace_deps: BTreeMap<Ident, BTreeMap<Ident, Descriptor>> = BTreeMap::new();

    for workspace in &project.workspaces {
        if !island.workspace_idents.contains(&workspace.name) {
            continue;
        }

        // Create a workspace locator using WorkspaceIdentReference
        let ws_locator = Locator::new(
            workspace.name.clone(),
            WorkspaceIdentReference {
                ident: workspace.name.clone(),
            }.into(),
        );
        let ws_version = IslandVersion(ws_locator.clone());

        // Root depends on each workspace as an exact singleton
        root_deps.insert(
            IslandPackage::Named(IslandPackageKey::new(workspace.name.clone())),
            IslandVersionSet::exact_singleton(ws_version),
        );

        // Cargo locks everything its crates may depend on, whatever is
        // about to be built
        let Some(manifest) = workspace.package_json() else {
            let crates = island.crates.as_ref()
                .expect("Assertion failed: The crates should be in a Cargo island");

            workspace_deps.insert(workspace.name.clone(), crates.dependencies[&workspace.name].clone());
            continue;
        };

        // Collect this workspace's dependencies for the provider
        let mut deps: BTreeMap<Ident, Descriptor> = BTreeMap::new();

        for (ident, descriptor) in &manifest.remote.dependencies {
            deps.insert(ident.clone(), descriptor.clone());
        }

        if !ctx.prune_dev_dependencies {
            for (ident, descriptor) in &manifest.dev_dependencies {
                deps.insert(ident.clone(), descriptor.clone());
            }

            // The engines of the island's own version files are development
            // dependencies of its workspaces, whose binaries then take
            // precedence over those of the engines of the project
            if let Some(engines) = project.island_engines.get(&island.id) {
                for descriptor in engines.descriptors() {
                    let is_declared
                        = manifest.iter_hard_dependencies().any(|dependency| dependency.ident == &descriptor.ident);

                    if !is_declared {
                        deps.insert(descriptor.ident.clone(), descriptor);
                    }
                }
            }
        }

        workspace_deps.insert(workspace.name.clone(), normalize_workspace_dependencies(&island_ctx, workspace, &deps)?);
        declared_dependencies.insert(ws_locator, deps);
    }

    // Phase 1: lockfile fast path. The island is reused as-is when none of
    // its inputs changed since it was locked.
    let foreign_deps
        = foreign_workspace_deps(project, &island_ctx, &workspace_deps)?;

    let input_hash
        = island_input_hash(&island_ctx, island, &workspace_deps, &foreign_deps);

    // The commands refreshing some packages (`yarn up -R`) want them to be
    // resolved again even though nothing else changed
    let refreshed_idents = lockfile.islands.get(&island.id).into_iter()
        .flat_map(|locked_island| locked_island.resolutions.iter())
        .filter(|(descriptor, _)| matches!(ctx.enforced_resolutions.get(descriptor), Some(None)))
        .map(|(_, locator)| locator.ident.clone())
        .collect::<BTreeSet<_>>();

    locked_versions.packages.retain(|key, _| !refreshed_idents.contains(&key.ident));
    locked_versions.slots.retain(|choice, _| !refreshed_idents.contains(&choice.ident));

    let is_locked = refreshed_idents.is_empty() && lockfile.island_hashes.get(&island.id)
        .is_some_and(|locked_hash| is_locked_island_hash(locked_hash, &input_hash));

    if !ctx.refresh_lockfile && is_locked {
        if let Some(locked_island) = lockfile.islands.get(&island.id) {
            let has_all_packages
                = locked_island.resolutions.values().all(|locator| locked_island.packages.contains_key(locator));

            if has_all_packages {
                if ctx.check_resolutions {
                    for (descriptor, locator) in &locked_island.resolutions {
                        with_context_result(ReportContext::Descriptor(descriptor.clone()), async {
                            verify_resolution_consistency(descriptor, locator)
                        }).await?;
                    }
                }

                let mut result
                    = island_result_from_lockfile(&island.id, locked_island)?;

                // Workspaces aren't stored in the lockfile; the island's own
                // workspaces and the ones they depend on are added back
                let mut workspace_queue
                    = workspace_deps.keys().cloned().collect::<Vec<_>>();

                let mut seen_workspaces
                    = BTreeSet::new();

                while let Some(ident) = workspace_queue.pop() {
                    if !seen_workspaces.insert(ident.clone()) {
                        continue;
                    }

                    let Some(deps) = workspace_deps.get(&ident).or_else(|| foreign_deps.get(&ident)).cloned() else {
                        continue;
                    };

                    let locator = Locator::new(ident.clone(), WorkspaceIdentReference {ident: ident.clone()}.into());
                    let descriptor = Descriptor::new(ident.clone(), zpm_primitives::WorkspaceMagicRange {magic: zpm_semver::RangeKind::Caret}.into());

                    for dependency in deps.values() {
                        if dependency.range.is_workspace() || workspace_dependency(project, dependency).is_some() {
                            result.descriptor_to_locator.insert(dependency.clone(), Locator::new(dependency.ident.clone(), WorkspaceIdentReference {ident: dependency.ident.clone()}.into()));
                            workspace_queue.push(dependency.ident.clone());
                        }
                    }

                    let mut resolution = Resolution::new_empty(locator.clone(), zpm_semver::Version::default());
                    resolution.dependencies = deps;

                    result.descriptor_to_locator.insert(descriptor, locator.clone());
                    result.normalized_resolutions.insert(locator, resolution);
                }

                // The lockfile doesn't store everything: the dependencies
                // that must be resolved by every install (`link:`,
                // `portal:`, ...) aren't in it. An island that has some is
                // solved again, from the versions it locked.
                if has_all_dependencies(&result) {
                    result.input_hash = Some(input_hash);
                    result.declared_dependencies = declared_dependencies;
                    return Ok(result);
                }
            }
        }
    }

    // Phase 4: Run pubgrub on a blocking thread.
    //
    // We use spawn_blocking because pubgrub::resolve is synchronous and may
    // call handle.block_on() internally (via the provider) to fetch registry
    // data.  The provider holds references to `ctx` which has a non-'static
    // lifetime, so we transmute it to 'static for the spawn_blocking closure.
    //
    // SAFETY: the JoinHandle is `.await`ed immediately below, so the closure
    // always completes before this function returns — the references in `ctx`
    // remain valid for the entire duration of the blocking task.
    let handle = tokio::runtime::Handle::current();
    let island_id = island.id.clone();
    let enforced_resolutions = ctx.enforced_resolutions.clone();

    let ctx = &island_ctx;

    // SAFETY: see comment above — the references are valid for the lifetime
    // of the spawn_blocking task because we .await the result immediately.
    let ctx_static: &'static InstallContext<'static> = unsafe {
        std::mem::transmute::<&InstallContext<'_>, &'static InstallContext<'static>>(ctx)
    };

    let workspace_deps_for_provider = workspace_deps.clone();

    let workspace_requirements = island.crates.iter()
        .flat_map(|crates| crates.summaries.iter())
        .map(|(ident, summary)| (ident.clone(), (EcosystemName::Cargo, summary.requirements(&summary.all_features()))))
        .collect();

    let (solution, resolution_cache, extra_resolution_cache) = tokio::task::spawn_blocking(move || {
        let provider = IslandDependencyProvider::new(
            island_id.clone(),
            locked_versions,
            enforced_resolutions,
            handle,
            root_deps,
            ctx_static,
            workspace_deps_for_provider,
            workspace_requirements,
        );

        let root_locator = Locator::new(
            Ident::default(),
            zpm_primitives::ShorthandReference {
                version: zpm_semver::Version::default(),
            }.into(),
        );
        let root_version = IslandVersion(root_locator);

        // TODO: Drive pubgrub step-by-step (unit_propagation / pick_highest_priority_pkg /
        // add_decision) instead of using the one-shot resolve() API. This would allow:
        //   1. Concurrent metadata prefetching (fetch next packages while solving the current one)
        //   2. ConflictEarly/ConflictLate split (track affected vs culprit separately)
        //   3. Remove the unsafe transmute to 'static (the async fetch loop would own the data)
        // See uv's resolver for reference:
        //   https://github.com/astral-sh/uv/blob/main/crates/uv-resolver/src/resolver/mod.rs
        let result = pubgrub::resolve(&provider, IslandPackage::Root, root_version)
            .map_err(|e| handle_pubgrub_error(&island_id, e, &provider.missing_packages.borrow()));

        // Extract cached resolutions before provider is dropped
        let cache = provider.resolution_cache.into_inner();
        let extra_cache = provider.extra_resolution_cache.into_inner();

        result.map(|solution| (solution, cache, extra_cache))
    }).await.map_err(|e| Error::IslandResolutionFailed {
        island_id: island.id.clone(),
        message: format!("Join error: {}", e),
    })??;

    // Phase 5: Convert pubgrub solution to descriptor_to_locator + resolutions
    // Workspaces from other trees appear in the solution with their regular
    // dependencies only, or none at all when the island leaves them to
    // their own tree
    let mut all_workspace_deps
        = workspace_deps.clone();

    for workspace in &project.workspaces {
        if all_workspace_deps.contains_key(&workspace.name) {
            continue;
        }

        // Those that fail aren't part of the solution, or the solver would
        // have failed on them
        if let Ok(deps) = foreign_dependencies(ctx, workspace) {
            all_workspace_deps.insert(workspace.name.clone(), deps);
        }
    }

    let mut result
        = convert_solution(ctx, &island.id, solution, &resolution_cache, &extra_resolution_cache, &all_workspace_deps).await?;

    resolve_variants(ctx, &mut result).await?;

    result.input_hash = Some(input_hash);
    result.declared_dependencies = declared_dependencies;

    Ok(result)
}

/// Whether every dependency of the island's packages resolves to something.
/// That includes the dependencies a package also lists as peer dependencies:
/// they're what it gets when nobody provides it the peer.
fn has_all_dependencies(result: &IslandResolutionResult) -> bool {
    result.normalized_resolutions.values().all(|resolution| {
        resolution.dependencies.values()
            .all(|descriptor| result.descriptor_to_locator.contains_key(descriptor))
    })
}

/// The hash the lockfile stores for an island, from the hash of its inputs.
///
/// Islands used to share the lockfile entries of their packages, so the
/// builds from back then rebuild an island from whatever dependencies the
/// last island of the lockfile has for them. That's only right when the
/// islands agree; the hash of an island that has packages other islands
/// see differently is thus stored in a form those builds don't recognize,
/// which has them solve the island again rather than trust the lockfile.
pub fn locked_island_hash(input_hash: &zpm_utils::Hash64, shares_diverging_packages: bool) -> zpm_utils::Hash64 {
    use zpm_utils::ToFileString;

    if !shares_diverging_packages {
        return input_hash.clone();
    }

    zpm_utils::Hash64::from_data(format!("island-edges-v1\n{}", input_hash.to_file_string()).as_bytes())
}

fn is_locked_island_hash(locked_hash: &zpm_utils::Hash64, input_hash: &zpm_utils::Hash64) -> bool {
    locked_hash == input_hash || locked_hash == &locked_island_hash(input_hash, true)
}

/// The dependencies an island resolves for a workspace of another tree:
/// none when the island leaves it to its own tree (cf
/// `InstallContext::leaf_workspaces`), its regular dependencies otherwise
/// (never its development ones, as for uv's editable path dependencies).
pub fn foreign_dependencies(ctx: &InstallContext<'_>, workspace: &Workspace) -> Result<BTreeMap<Ident, Descriptor>, Error> {
    // What the crates depend on is up to their island
    let Some(manifest) = workspace.package_json().filter(|_| !ctx.leaf_workspaces.contains(&workspace.name)) else {
        return Ok(BTreeMap::new());
    };

    normalize_workspace_dependencies(ctx, workspace, &manifest.remote.dependencies)
}

/// Registry packages have the rules of the project applied to their
/// dependencies when they're resolved; workspaces are read straight from
/// their manifests, so it's done here. Like uv's override-dependencies, the
/// overrides of the island replace the requirements of local projects too
/// (for example the range a path dependency declares).
fn normalize_workspace_dependencies(ctx: &InstallContext<'_>, workspace: &Workspace, dependencies: &BTreeMap<Ident, Descriptor>) -> Result<BTreeMap<Ident, Descriptor>, Error> {
    let locator
        = Locator::new(workspace.name.clone(), WorkspaceIdentReference {ident: workspace.name.clone()}.into());

    let mut resolution
        = Resolution::new_empty(locator, zpm_semver::Version::new());

    resolution.dependencies = dependencies.clone();

    let (dependencies, _, _)
        = normalize_resolutions(ctx, &resolution)?;

    Ok(dependencies)
}

/// The workspace a dependency leads to. The solver takes the packages of
/// the ranges it picks a version for from their registry, even when the
/// project has a workspace that could do.
fn workspace_dependency<'a>(project: &'a Project, dependency: &Descriptor) -> Option<&'a Workspace> {
    let is_solved = EcosystemRange::of(&dependency.range)
        .is_some_and(|range| range.version_set().is_some());

    if is_solved {
        return None;
    }

    project.try_workspace_by_descriptor(dependency).ok().flatten()
}

/// The workspaces of other trees an island reaches through the dependencies
/// on workspaces, starting from its own workspaces (whose dependencies are
/// the given ones), with what the island resolves for each of them (cf
/// `foreign_dependencies`).
fn foreign_workspace_deps(project: &Project, ctx: &InstallContext<'_>, workspace_deps: &BTreeMap<Ident, BTreeMap<Ident, Descriptor>>) -> Result<BTreeMap<Ident, BTreeMap<Ident, Descriptor>>, Error> {
    let mut foreign_deps
        = BTreeMap::new();

    let mut queue = workspace_deps.values()
        .flat_map(|deps| deps.values().cloned())
        .collect::<Vec<_>>();

    while let Some(dependency) = queue.pop() {
        let Some(workspace) = workspace_dependency(project, &dependency) else {
            continue;
        };

        if workspace_deps.contains_key(&workspace.name) || foreign_deps.contains_key(&workspace.name) {
            continue;
        }

        let deps
            = foreign_dependencies(ctx, workspace)?;

        queue.extend(deps.values().cloned());
        foreign_deps.insert(workspace.name.clone(), deps);
    }

    Ok(foreign_deps)
}

/// Hash of everything an island's resolution depends on, besides the
/// registry content itself.
fn island_input_hash(ctx: &InstallContext<'_>, island: &ResolvedIsland, workspace_deps: &BTreeMap<Ident, BTreeMap<Ident, Descriptor>>, foreign_deps: &BTreeMap<Ident, BTreeMap<Ident, Descriptor>>) -> zpm_utils::Hash64 {
    use zpm_utils::ToFileString;

    let mut parts
        = vec!["island-v1".to_string(), island.id.clone()];

    for (ident, deps) in workspace_deps {
        parts.push(format!("ws:{}", ident.to_file_string()));

        for descriptor in deps.values() {
            parts.push(descriptor.to_file_string());
        }
    }

    // What the island resolves for the workspaces of other trees it reaches
    // (cf `foreign_workspace_deps`); nothing for an island without any, so
    // that its hash stays the same
    for (ident, deps) in foreign_deps {
        let kind = match ctx.leaf_workspaces.contains(ident) {
            true => "leaf",
            false => "foreign",
        };

        parts.push(format!("{}:{}", kind, ident.to_file_string()));

        for descriptor in deps.values() {
            parts.push(descriptor.to_file_string());
        }
    }

    for rule in ctx.dependency_overrides.iter() {
        let replacement = match &rule.action {
            OverrideAction::Replace(range) => range.to_file_string(),
            OverrideAction::Remove => String::new(),
        };

        parts.push(format!("override:{}={}", rule.matcher.fingerprint(), replacement));
    }

    // The extensions and the catalogs change what the packages of the
    // island depend on, like the overrides do
    for (descriptor, extension) in ctx.package_extensions.iter() {
        let extension = zpm_parsers::JsonDocument::to_string(extension)
            .expect("Assertion failed: Package extensions should always be serializable");

        parts.push(format!("extension:{}={}", descriptor.to_file_string(), extension));
    }

    for (name, catalog) in ctx.catalogs.iter() {
        for (ident, range) in catalog {
            parts.push(format!("catalog:{}:{}={}", name, ident.to_file_string(), range.to_file_string()));
        }
    }

    parts.extend(ctx.ecosystems.fingerprint(ctx.project));

    zpm_utils::Hash64::from_data(parts.join("\n").as_bytes())
}

/// The install context used to resolve an island:
///
/// - each ecosystem resolves the packages of the island with the inputs
///   the island has for it (`pythonVersion` and `pypiConstraints`, for
///   PyPI);
/// - the `resolutions` of the island's workspaces apply to the island (on
///   top of the root workspace's), which lets each Python project keep its
///   own overrides (uv's `override-dependencies`). The crates have no use
///   for them: they name packages of other registries, and Cargo refuses
///   the versions its manifests don't ask for;
/// - the islands linked with Node.js leave the dependencies of the
///   workspaces of other trees to those trees.
fn island_context<'a>(ctx: &InstallContext<'a>, island: &ResolvedIsland) -> InstallContext<'a> {
    let mut island_ctx
        = ctx.clone();

    let Some(project) = ctx.project else {
        return island_ctx;
    };

    island_ctx.ecosystems
        = ctx.ecosystems.for_island(project, island);

    // A Python environment holds everything its workspaces reach, whichever
    // tree the workspaces they depend on belong to; the Node.js linkers
    // install the dependencies of the workspaces of other trees from those
    // trees (cf `InstallContext::leaf_workspaces`)
    island_ctx.leaf_workspaces = match island.linker {
        zpm_config::IslandLinker::Venv => BTreeSet::new(),
        _ => project.workspaces.iter()
            .filter(|workspace| !island.workspace_idents.contains(&workspace.name))
            .map(|workspace| workspace.name.clone())
            .collect(),
    };

    if island.ecosystem == EcosystemName::Cargo {
        island_ctx.dependency_overrides = Default::default();
        island_ctx.package_extensions = Default::default();

        return island_ctx;
    }

    let root_ident
        = project.root_workspace().name.clone();

    let island_overrides
        = project.workspaces.iter()
            .filter(|workspace| workspace.name != root_ident && island.workspace_idents.contains(&workspace.name))
            .filter_map(|workspace| workspace.package_json())
            .flat_map(|manifest| manifest.resolutions.to_rules())
            .collect::<Vec<_>>();

    if !island_overrides.is_empty() {
        // Island rules come first so they take precedence over the root ones
        let rules
            = island_overrides.into_iter()
                .chain(ctx.dependency_overrides.iter().cloned());

        island_ctx.dependency_overrides
            = std::sync::Arc::new(OverrideSet::new(rules));
    }

    island_ctx
}

/// Platform variants (packages with per-platform artifacts) aren't part
/// of the solver's graph; they're resolved once the solution is known.
async fn resolve_variants(ctx: &InstallContext<'_>, result: &mut IslandResolutionResult) -> Result<(), Error> {
    let variants
        = result.normalized_resolutions.values()
            .flat_map(|resolution| resolution.variants.iter().map(move |variant| (variant.clone(), resolution.dependencies.clone())))
            .collect::<BTreeMap<_, _>>();

    let futures = variants.keys().map(|descriptor| {
        crate::resolvers::resolve_descriptor(ctx.clone(), descriptor.clone(), vec![])
    });

    let resolved
        = futures::future::try_join_all(futures).await?;

    // The tree resolver substitutes the variant to its parent, so the
    // variant must carry the dependencies the solver picked for the parent
    for ((descriptor, dependencies), resolution) in variants.into_iter().zip(resolved) {
        let mut resolution
            = resolution.resolution;

        resolution.dependencies = dependencies;

        let locator
            = resolution.locator.clone();

        result.descriptor_to_locator.insert(descriptor, locator.clone());

        // Variants for several platforms can resolve to the same artifact
        // (a macOS universal2 wheel serves both arm64 and x64); they share a
        // locator, which must then accept every one of these platforms
        if let Some(existing) = result.normalized_resolutions.get_mut(&locator) {
            if !existing.variants.is_empty() || existing.requirements == resolution.requirements {
                continue;
            }

            existing.requirements.extend(&resolution.requirements);
            continue;
        }

        result.normalized_resolutions.insert(locator, resolution);
    }

    Ok(())
}

/// Build an IslandResolutionResult from cached lockfile data.
fn island_result_from_lockfile(
    island_id: &str,
    locked_island: &LockfileIsland,
) -> Result<IslandResolutionResult, Error> {
    let mut normalized_resolutions = BTreeMap::new();

    for locator in locked_island.resolutions.values() {
        if let Some(resolution) = locked_island.packages.get(locator) {
            let mut resolution
                = resolution.clone();

            // Only keep the variants this island resolved
            resolution.variants.retain(|variant| locked_island.resolutions.contains_key(variant));

            normalized_resolutions.insert(locator.clone(), resolution);
        }
    }

    Ok(IslandResolutionResult {
        island_id: island_id.to_string(),
        input_hash: None,
        descriptor_to_locator: locked_island.resolutions.clone(),
        normalized_resolutions,
        declared_dependencies: BTreeMap::new(),
    })
}

/// Extract locked locators from the previous lockfile's island data.
fn build_locked_versions(
    island: &ResolvedIsland,
    lockfile: &Lockfile,
) -> LockedVersions {
    let mut locked = LockedVersions::default();

    if let Some(locked_island) = lockfile.islands.get(&island.id) {
        for (descriptor, locator) in &locked_island.resolutions {
            let key
                = locked.lock(locator);

            // The ranges spanning several slots stick to the one they used
            if let Some(DependencySlot::Choice(choice)) = EcosystemRange::of(&descriptor.range).map(|range| range.dependency_slot(&descriptor.ident)) {
                locked.slots.insert(choice, key.slot);
            }
        }
    }

    locked
}

/// Convert pubgrub solution into the ZPM resolution data structures.
///
/// The solution has a package for each slot of the packages (cf
/// `Ecosystem::slot`), and their features apart. Each ecosystem tells what
/// its packages depend on given the features that got enabled, and which
/// package each of their dependencies leads to.
async fn convert_solution(
    ctx: &InstallContext<'_>,
    island_id: &str,
    solution: pubgrub::SelectedDependencies<IslandDependencyProvider<'_>>,
    resolution_cache: &BTreeMap<Locator, Resolution>,
    extra_resolution_cache: &BTreeMap<(Locator, String), Resolution>,
    workspace_deps: &BTreeMap<Ident, BTreeMap<Ident, Descriptor>>,
) -> Result<IslandResolutionResult, Error> {
    let mut descriptor_to_locator = BTreeMap::new();
    let mut normalized_resolutions = BTreeMap::new();

    let mut versions = BTreeMap::new();
    let mut features: BTreeMap<IslandPackageKey, BTreeSet<String>> = BTreeMap::new();
    let mut slots = BTreeMap::new();

    for (package, island_version) in solution {
        match package {
            IslandPackage::Named(key) => {
                versions.insert(key, island_version.0);
            },

            IslandPackage::ExtraFeature {key, extra} => {
                features.entry(key).or_default().insert(extra);
            },

            IslandPackage::SlotChoice(choice) => {
                let slot
                    = EcosystemName::of_dependent(&island_version.0).slot(&island_version);

                slots.insert(choice, slot);
            },

            IslandPackage::Root
            | IslandPackage::ExtraProxy { .. }
            | IslandPackage::SlotChoiceFeature { .. }
            | IslandPackage::Exclusive(_) => {},
        }
    }

    let mut key_to_locator
        = BTreeMap::new();

    for (key, raw_locator) in versions {
        // Workspace packages: include them with their dependencies so the
        // tree resolver (and later the WorkTree) can look them up.
        if raw_locator.reference.is_workspace_reference() {
            let descriptor = Descriptor::new(key.ident.clone(), zpm_primitives::WorkspaceMagicRange {
                magic: zpm_semver::RangeKind::Caret,
            }.into());

            let mut resolution = Resolution::new_empty(raw_locator.clone(), zpm_semver::Version::default());

            // Populate the workspace resolution's dependencies from the
            // workspace manifest deps that were passed to the provider.
            if let Some(deps) = workspace_deps.get(&key.ident) {
                resolution.dependencies = deps.clone();
            }

            descriptor_to_locator.insert(descriptor, raw_locator.clone());
            normalized_resolutions.insert(raw_locator.clone(), resolution);
            key_to_locator.insert(key, raw_locator);
            continue;
        }

        let package_features
            = features.remove(&key).unwrap_or_default();

        let solved = SolvedPackage {
            resolution: resolution_cache.get(&raw_locator).cloned(),
            feature_resolutions: package_features.iter()
                .filter_map(|feature| extra_resolution_cache.get(&(raw_locator.clone(), feature.clone())).cloned())
                .collect(),
            features: package_features,
        };

        let (solved_locator, resolution) = match EcosystemReference::of(&raw_locator) {
            Some(reference) => {
                let solved_locator
                    = reference.solved_locator(&raw_locator);
                let resolution
                    = reference.solved_resolution(ctx, &solved_locator, solved).await?;

                (solved_locator, resolution)
            },

            // Non-registry packages (link, portal, folder, tarball, url,
            // etc.) are recorded as they are
            None => {
                let solved_locator
                    = SolvedLocator::as_is(&raw_locator);
                let resolution
                    = solved.into_resolution(&solved_locator)?;

                (solved_locator, resolution)
            },
        };

        if let Some(descriptor) = solved_locator.descriptor {
            descriptor_to_locator.insert(descriptor, solved_locator.locator.clone());
        }

        normalized_resolutions.insert(solved_locator.locator.clone(), resolution);
        key_to_locator.insert(key, solved_locator.locator);
    }

    // Second pass: add descriptor-to-locator mappings for transitive
    // dependencies declared in each resolution. The tree resolver needs
    // these to look up dependency descriptors (e.g. no-deps@npm:^1.0.0)
    // that appear in a package's resolution.dependencies.
    for resolution in normalized_resolutions.values() {
        for (dep_ident, dep_descriptor) in &resolution.dependencies {
            let dependency_slot = EcosystemRange::of(&dep_descriptor.range)
                .map(|range| range.dependency_slot(dep_ident))
                .unwrap_or_else(|| DependencySlot::Package(IslandPackageKey::new(dep_ident.clone())));

            let key = match dependency_slot {
                DependencySlot::Package(key) => Some(key),

                DependencySlot::Choice(choice) => slots.get(&choice).map(|slot| IslandPackageKey {
                    ident: choice.ident.clone(),
                    slot: slot.clone(),
                }),
            };

            if let Some(dep_locator) = key.and_then(|key| key_to_locator.get(&key)) {
                descriptor_to_locator
                    .entry(dep_descriptor.clone())
                    .or_insert_with(|| dep_locator.clone());
            }
        }
    }

    Ok(IslandResolutionResult {
        island_id: island_id.to_string(),
        input_hash: None,
        descriptor_to_locator,
        normalized_resolutions,
        declared_dependencies: BTreeMap::new(),
    })
}

/// The dependencies, among those a failure is about, that no version of the
/// package matches; whatever else the island has doesn't matter for them.
fn find_unmatched_dependencies(tree: &pubgrub::DerivationTree<IslandPackage, IslandVersionSet, String>) -> BTreeSet<(Option<Ident>, String)> {
    let mut queue
        = vec![tree];
    let mut seen
        = HashSet::new();

    let mut dependencies
        = Vec::new();
    let mut missing_versions
        = Vec::new();

    while let Some(tree) = queue.pop() {
        match tree {
            pubgrub::DerivationTree::External(pubgrub::External::FromDependencyOf(_, _, package, versions)) => {
                dependencies.push((package, versions));
            },

            pubgrub::DerivationTree::External(pubgrub::External::NoVersions(package, versions)) => {
                missing_versions.push((package, versions));
            },

            pubgrub::DerivationTree::External(_) => {},

            // The causes are shared between the branches of the tree
            pubgrub::DerivationTree::Derived(derived) => {
                for cause in [&derived.cause1, &derived.cause2] {
                    if seen.insert(std::sync::Arc::as_ptr(cause)) {
                        queue.push(cause);
                    }
                }
            },
        }
    }

    dependencies.into_iter()
        .filter(|(package, versions)| missing_versions.iter().any(|(missing_package, missing_versions)| package == missing_package && versions.subset_of(missing_versions)))
        .map(|(package, versions)| (package.ident().cloned(), format!("{} {}", package, versions)))
        .collect()
}

fn handle_pubgrub_error(
    island_id: &str,
    error: pubgrub::PubGrubError<IslandDependencyProvider<'_>>,
    missing_packages: &BTreeMap<Ident, String>,
) -> Error {
    let message = match error {
        pubgrub::PubGrubError::NoSolution(mut derivation_tree) => {
            let unmatched_dependencies
                = find_unmatched_dependencies(&derivation_tree);

            derivation_tree.collapse_no_versions();
            let report = pubgrub::DefaultStringReporter::report(&derivation_tree);

            let preview: String = report
                .lines()
                .take(30)
                .collect::<Vec<_>>()
                .join("\n");

            // That's what the reports are the least clear about
            let hints = unmatched_dependencies.into_iter()
                .map(|(ident, dependency)| match ident.and_then(|ident| missing_packages.get(&ident)) {
                    Some(reason) => format!("\n\nNo version of {} can be used: {}.", dependency, reason),
                    None => format!("\n\nNo version of {} can be used; it may not exist, be yanked, or be too recent.", dependency),
                })
                .collect::<String>();

            format!("No solution found.\n\n{}{}", preview, hints)
        }

        pubgrub::PubGrubError::ErrorChoosingVersion {
            source: e, ..
        }
        | pubgrub::PubGrubError::ErrorRetrievingDependencies {
            source: e, ..
        } => {
            format!("{}", e)
        }

        pubgrub::PubGrubError::ErrorInShouldCancel(e) => {
            format!("Cancelled: {}", e)
        }
    };

    Error::IslandResolutionFailed {
        island_id: island_id.to_string(),
        message,
    }
}
