use std::collections::{BTreeMap, BTreeSet};

use zpm_macro_enum::zpm_enum;
use zpm_primitives::{Ident, WorkspaceIdentReference};
use zpm_utils::Glob;

use crate::{
    ecosystems::EcosystemOption,
    error::Error,
    git_utils,
    install::InstallContext,
    manifests::DependencyKind,
    project::{Project, Workspace},
    resolvers::workspace::resolve_locator_ident,
    workspace_glob::WorkspaceGlob,
};

#[zpm_enum]
#[derive(Debug)]
pub enum FollowedDependencies {
    #[literal("all")]
    All,

    #[literal("dev")]
    Dev,

    #[literal("prod")]
    Prod,
}

impl FollowedDependencies {
    /// The workspaces a workspace depends on for this kind of dependencies.
    pub fn of(&self, project: &Project, context: &InstallContext<'_>, workspace: &Workspace) -> Result<BTreeSet<Ident>, Error> {
        if workspace.package_json().is_none() || workspace.island.is_some() {
            return Ok(project.dependencies_on_workspaces(workspace).into_iter()
                .filter(|dependency| dependency.declared.as_ref().is_some_and(|declared| {
                    self.follows(declared.kind) && declared.descriptor.range.is_workspace()
                }))
                .map(|dependency| dependency.workspace.name.clone())
                .collect());
        }

        let dependencies = workspace.manifest.dependencies();
        let normalized = resolve_locator_ident(context, &workspace.locator(), &WorkspaceIdentReference {ident: workspace.name.clone()})?.resolution.dependencies;

        Ok(dependencies.into_iter()
            .filter_map(|declared| {
                if !self.follows(declared.kind) {
                    return None;
                }

                let descriptor = normalized.get(&declared.descriptor.ident)?;
                project.try_workspace_by_descriptor(descriptor).ok().flatten()
            })
            .map(|dependency| dependency.name.clone())
            .collect())
    }

    fn follows(&self, kind: DependencyKind) -> bool {
        match kind {
            DependencyKind::Regular => matches!(self, FollowedDependencies::All | FollowedDependencies::Prod),
            DependencyKind::Dev => matches!(self, FollowedDependencies::All | FollowedDependencies::Dev),
            DependencyKind::Optional => false,
        }
    }
}

/// Workspace selection options shared by `yarn workspaces foreach` and
/// `yarn tasks run`.
pub struct WorkspaceSelection<'a> {
    /// Select every workspace (`-A,--all`)
    pub all: bool,
    /// Select the workspaces matching these patterns (`--from`)
    pub from: &'a [WorkspaceGlob],
    /// Select the workspaces changed since a ref, or since the base refs when `Some(None)` (`--since`)
    pub since: &'a Option<Option<String>>,
    /// Compare `--since` against this ref rather than the working tree (`--head`)
    pub head: &'a Option<String>,
    /// Follow dependencies, or dependents when combined with `--since` (`--recursive`)
    pub recursive: bool,
    /// Add the workspaces nested in the selected ones through their `workspaces` field (`--worktree`)
    pub worktree: bool,
    /// Add the transitive dependencies of the selected workspaces (`--follow-dependencies`)
    pub follow_dependencies: bool,
    /// Add the transitive dependents of the selected workspaces (`--follow-dependents`)
    pub follow_dependents: bool,
    /// Dependency kinds followed when traversing the graph (`--followed-dependencies`)
    pub followed_dependencies: &'a FollowedDependencies,
    /// Only keep workspaces matching these patterns (`--include`)
    pub include: &'a [WorkspaceGlob],
    /// Drop workspaces matching these patterns (`--exclude`)
    pub exclude: &'a [WorkspaceGlob],
    /// Keep private workspaces (`--private`, on by default)
    pub private: bool,
    /// Only keep the workspaces of the ecosystems named by these options, or
    /// of the one of the current workspace if there are none (`-e,--ecosystem`)
    pub ecosystems: Option<&'a [EcosystemOption]>,
}

impl<'a> WorkspaceSelection<'a> {
    /// Whether the options select workspaces (as opposed to `--no-private`
    /// alone, which only filters).
    pub fn is_active(&self) -> bool {
        self.has_explicit_seeds()
            || self.worktree
            || self.follows_dependencies()
            || self.follows_dependents()
            || self.has_filters()
    }

    pub fn follows_dependencies(&self) -> bool {
        self.follow_dependencies || (self.recursive && self.since.is_none())
    }

    pub fn follows_dependents(&self) -> bool {
        self.follow_dependents || (self.recursive && self.since.is_some())
    }

    fn has_explicit_seeds(&self) -> bool {
        self.all || !self.from.is_empty() || self.since.is_some()
    }

    fn has_filters(&self) -> bool {
        !self.include.is_empty() || !self.exclude.is_empty()
    }

    pub async fn select(&self, project: &Project) -> Result<BTreeSet<Ident>, Error> {
        let mut seeds: BTreeSet<Ident>
            = BTreeSet::new();

        if self.all {
            seeds.extend(project.workspaces.iter().map(|w| w.name.clone()));
        }

        if !self.from.is_empty() {
            seeds.extend(project.workspaces.iter()
                .filter(|w| self.from.iter().any(|glob| glob.check(w)))
                .map(|w| w.name.clone()));
        }

        if let Some(since) = self.since {
            let range
                = git_utils::ChangesetRange {
                    base: since.clone(),
                    head: self.head.clone(),
                }.with_env_defaults();

            seeds.extend(git_utils::fetch_changed_workspaces_in_range(project, &range).await?);
        }

        if !self.has_explicit_seeds() {
            // The graph options alone apply to the active workspace; the
            // filters alone apply to the whole project.
            if self.worktree || self.follows_dependencies() || self.follows_dependents() {
                seeds.insert(project.active_workspace()?.name.clone());
            } else if self.has_filters() {
                seeds.extend(project.workspaces.iter().map(|w| w.name.clone()));
            } else {
                return Err(Error::MissingWorkspaceSelection);
            }
        }

        if self.worktree {
            let children: BTreeMap<Ident, BTreeSet<Ident>>
                = project.workspaces.iter()
                    .filter(|w| !w.package_json().is_none_or(|manifest| manifest.workspaces.packages.is_empty()))
                    .map(|w| (w.name.clone(), child_workspaces(project, w)))
                    .collect();

            seeds = traverse(&seeds, &children);
        }

        let mut selection
            = seeds.clone();

        if self.follows_dependencies() || self.follows_dependents() {
            let context = InstallContext::default().with_project(Some(project));
            let dependency_map: BTreeMap<Ident, BTreeSet<Ident>>
                = project.workspaces.iter()
                    .map(|w| Ok((w.name.clone(), self.followed_dependencies.of(project, &context, w)?)))
                    .collect::<Result<_, Error>>()?;

            // Dependents first, so that dependencies are then followed from
            // the dependents too (`--follow-dependents --follow-dependencies`
            // gives the full closure needed to build every consumer, like
            // pnpm's `...{pkg}...`).
            if self.follows_dependents() {
                selection.extend(traverse(&seeds, &invert(&dependency_map)));
            }

            if self.follows_dependencies() {
                selection = traverse(&selection, &dependency_map);
            }
        }

        let ecosystems = self.ecosystems
            .map(|requested| project.select_ecosystems(requested));

        selection.retain(|ident| {
            let Ok(workspace) = project.workspace_by_ident(ident) else {
                return false;
            };

            self.matches_filters(workspace)
                && ecosystems.as_ref().is_none_or(|ecosystems| ecosystems.contains(&workspace.ecosystem))
        });

        Ok(selection)
    }

    fn matches_filters(&self, workspace: &Workspace) -> bool {
        if !self.private && workspace.package_json().and_then(|manifest| manifest.private) == Some(true) {
            return false;
        }

        if !self.include.is_empty() && !self.include.iter().any(|glob| glob.check(workspace)) {
            return false;
        }

        !self.exclude.iter().any(|glob| glob.check(workspace))
    }
}

/// The workspaces matched by the `workspaces` field of a workspace (the same
/// way they are discovered when loading the project).
fn child_workspaces(project: &Project, workspace: &Workspace) -> BTreeSet<Ident> {
    let globs: Vec<(Glob, bool)>
        = workspace.package_json().into_iter().flat_map(|manifest| manifest.workspaces.packages.iter())
            .filter_map(|pattern| {
                let (pattern, is_positive) = match pattern.strip_prefix('!') {
                    Some(pattern) => (pattern, false),
                    None => (pattern.as_str(), true),
                };

                let glob
                    = Glob::parse(workspace.rel_path.with_join_str(pattern).as_str()).ok()?;

                Some((glob, is_positive))
            })
            .collect();

    project.workspaces.iter()
        .filter(|candidate| candidate.rel_path != workspace.rel_path)
        .filter(|candidate| {
            let rel_path
                = candidate.rel_path.as_str();

            globs.iter().any(|(glob, is_positive)| *is_positive && glob.is_match(rel_path))
                && !globs.iter().any(|(glob, is_positive)| !*is_positive && glob.is_match(rel_path))
        })
        .map(|candidate| candidate.name.clone())
        .collect()
}

fn invert(map: &BTreeMap<Ident, BTreeSet<Ident>>) -> BTreeMap<Ident, BTreeSet<Ident>> {
    let mut inverted: BTreeMap<Ident, BTreeSet<Ident>>
        = BTreeMap::new();

    for (from, targets) in map {
        for to in targets {
            inverted.entry(to.clone())
                .or_default()
                .insert(from.clone());
        }
    }

    inverted
}

/// Every node reachable from the seeds (including the seeds themselves).
fn traverse(seeds: &BTreeSet<Ident>, edges: &BTreeMap<Ident, BTreeSet<Ident>>) -> BTreeSet<Ident> {
    let mut seen
        = seeds.clone();

    let mut queue: Vec<&Ident>
        = seeds.iter().collect();

    while let Some(next) = queue.pop() {
        let Some(targets) = edges.get(next) else {
            continue;
        };

        for target in targets {
            if seen.insert(target.clone()) {
                queue.push(target);
            }
        }
    }

    seen
}
