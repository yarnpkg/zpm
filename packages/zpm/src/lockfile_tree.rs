use std::collections::{BTreeMap, BTreeSet, HashMap};

use itertools::Itertools;
use zpm_parsers::JsonDocument;
use zpm_primitives::{Descriptor, Ident, Locator, WorkspaceIdentReference};
use zpm_utils::{Hash64, Hash64Writer, ToFileString, scc_tarjan_pearce_core};

use crate::{
    error::Error,
    install::{DependencyNormalizer, InstallState, normalize_resolutions_with},
    lockfile::{Lockfile, LockfileMetadata},
    manifest::Manifest,
    manifests::ManifestKind,
    project::{Project, Workspace, WorkspacePatterns, WorkspaceSet},
    resolvers::workspace::workspace_resolution,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TreeNode<'a> {
    Workspace(&'a Ident),
    Package(&'a Locator),
}

impl ToFileString for TreeNode<'_> {
    fn to_file_string(&self) -> String {
        match self {
            TreeNode::Workspace(ident) => Locator::new((*ident).clone(), WorkspaceIdentReference {ident: (*ident).clone()}.into()).to_file_string(),
            TreeNode::Package(locator) => locator.to_file_string(),
        }
    }
}

/**
 * The manifests of the project workspaces as of a given revision.
 *
 * The lockfile doesn't store the workspaces, so whoever wants to know what
 * the dependency tree looked like at some point needs both the lockfile and
 * the manifests from that point. Most manifests are the same as the ones
 * from the working tree, so we only keep track of those that differ (see
 * `git_utils::fetch_workspace_manifests_at_ref` for how they are obtained).
 *
 * The workspaces are the ones from the project we're in: a workspace that
 * was since removed isn't listed, and one that was since added, moved, or
 * renamed has no manifest. Either way whatever depended on them fails to
 * resolve them, which is what we want: their tree did change.
 */
pub struct WorkspaceManifests {
    is_working_tree: bool,
    overrides: BTreeMap<Ident, Option<Manifest>>,
}

impl WorkspaceManifests {
    /// The manifests as they currently are on disk.
    pub fn working_tree() -> Self {
        Self {
            is_working_tree: true,
            overrides: BTreeMap::new(),
        }
    }

    /// The manifests of a past revision: the ones from the working tree,
    /// except for the given workspaces (`None` meaning that the workspace
    /// didn't exist back then).
    pub fn with_overrides(overrides: BTreeMap<Ident, Option<Manifest>>) -> Self {
        Self {
            is_working_tree: false,
            overrides,
        }
    }

    pub fn get<'a>(&'a self, workspace: &'a Workspace) -> Option<&'a Manifest> {
        match self.overrides.get(&workspace.name) {
            Some(manifest) => manifest.as_ref(),
            None => workspace.package_json(),
        }
    }

    /// Forgets the workspaces that no manifest declared as such at this
    /// revision. A folder can become a workspace without anything in it
    /// changing: all it takes is a new pattern in the `workspaces` field of
    /// another manifest.
    ///
    /// The patterns are evaluated the same way the project loader does,
    /// starting from the root and following the workspaces that declare
    /// workspaces of their own; nothing has to be done unless one of the
    /// manifests we have for this revision declares different patterns.
    pub fn retain_declared_workspaces(&mut self, workspaces: WorkspaceSet<'_>) -> Result<(), Error> {
        let has_different_patterns = workspaces.iter().any(|workspace| {
            matches!(self.overrides.get(&workspace.name), Some(Some(manifest)) if Some(&manifest.workspaces.packages) != workspace.package_json().map(|current| &current.workspaces.packages))
        });

        if !has_different_patterns {
            return Ok(());
        }

        let root_workspace
            = workspaces.root();

        let mut declared_workspaces
            = BTreeSet::new();

        let mut pattern_queue
            = Vec::new();

        if let Some(manifest) = self.get(root_workspace) {
            declared_workspaces.insert(&root_workspace.name);
            pattern_queue.push((&root_workspace.rel_path, &manifest.workspaces.packages));
        }

        while let Some((base_path, patterns)) = pattern_queue.pop() {
            if patterns.is_empty() {
                continue;
            }

            let workspace_patterns
                = WorkspacePatterns::new(base_path, patterns)?;

            for workspace in workspaces.iter().skip(1) {
                let Some(manifest) = self.get(workspace) else {
                    continue;
                };

                if !workspace_patterns.is_match(&workspace.rel_path) {
                    continue;
                }

                if declared_workspaces.insert(&workspace.name) {
                    pattern_queue.push((&workspace.rel_path, &manifest.workspaces.packages));
                }
            }
        }

        let undeclared_workspaces = workspaces.iter()
            .filter(|workspace| !declared_workspaces.contains(&workspace.name))
            .map(|workspace| workspace.name.clone())
            .collect_vec();

        for ident in undeclared_workspaces {
            self.overrides.insert(ident, None);
        }

        Ok(())
    }

    /// Whether this describes the working tree itself, as opposed to a
    /// revision that merely happens to have the same manifests.
    pub fn is_working_tree(&self) -> bool {
        self.is_working_tree
    }

    fn is_from_working_tree(&self, workspace: &Workspace) -> bool {
        !self.overrides.contains_key(&workspace.name)
    }
}

/**
 * Everything needed to describe the dependency tree of the project at a
 * given revision: what the packages resolved to (the lockfile), and what the
 * workspaces depended on (their manifests).
 */
#[derive(Clone, Copy)]
pub struct TreeRevision<'a> {
    pub lockfile: &'a Lockfile,
    pub manifests: &'a WorkspaceManifests,
}

/**
 * Reconstructs the dependency tree of a revision of the project, without
 * having to run the resolution. The packages come from the lockfile, and the
 * workspaces from their manifests; the rules that turn what they declare
 * into what gets resolved (workspace profiles, catalogs, overrides, package
 * extensions) are the ones stored in the lockfile, since those are the ones
 * that applied when it was generated.
 *
 * The lockfile and the manifests are all it gets to see. It purposefully
 * isn't given the project: the configuration we have is the one from the
 * working tree, and a tree reconstructed with its help would silently be
 * wrong for any other revision. Something the resolution depends on that
 * can't be found here has to be stored in the lockfile first (installs
 * check that they don't leave anything out, see `check_reconstructible`).
 */
pub struct LockfileTree<'a> {
    workspaces: WorkspaceSet<'a>,
    lockfile: &'a Lockfile,
    manifests: &'a WorkspaceManifests,
    normalizer: DependencyNormalizer<'a>,
}

impl<'a> LockfileTree<'a> {
    /// The ecosystems of the workspaces are always those of the working tree,
    /// like the islands the workspaces are part of. The comparison between
    /// revisions doesn't need more: the islands store what they resolved, so a
    /// workspace whose ecosystem changed is caught by the content of its
    /// island.
    pub fn new(workspaces: WorkspaceSet<'a>, revision: TreeRevision<'a>) -> Self {
        let normalizer
            = DependencyNormalizer::from_lockfile(revision.lockfile, workspaces);

        Self {
            workspaces,
            lockfile: revision.lockfile,
            manifests: revision.manifests,
            normalizer,
        }
    }

    pub fn resolve(&self, descriptor: &Descriptor) -> Option<TreeNode<'a>> {
        if let Some(locator) = self.lockfile.recorded_resolution(descriptor) {
            return Some(TreeNode::Package(locator));
        }

        // Workspaces are never stored in the lockfile, regardless of the
        // type of range that led to them. The lockfile is what tells us
        // whether a registry range went to a workspace: it has an entry
        // for it when it didn't, so we never have to know whether the
        // `enableTransparentWorkspaces` setting was set back then.
        let manifests
            = self.manifests;

        let workspace = self.workspaces
            .try_by_descriptor(descriptor, true, |workspace| manifests.get(workspace))
            .ok()
            .flatten()
            .filter(|workspace| manifests.get(workspace).is_some())?;

        Some(TreeNode::Workspace(&workspace.name))
    }

    /**
     * Returns the descriptors a package depends on. The lockfile stores the
     * dependencies as they are declared by the packages, so we need to apply
     * the same transformations as the ones that got applied by the install.
     */
    pub fn package_dependencies(&self, locator: &Locator) -> Option<Vec<Descriptor>> {
        let entry
            = self.lockfile.recorded_entry(locator)?;

        let (dependencies, _, _)
            = normalize_resolutions_with(&self.normalizer, &entry.resolution).ok()?;

        let dependencies = dependencies.into_values()
            .chain(entry.resolution.variants.iter().cloned())
            .collect();

        Some(dependencies)
    }

    /**
     * Returns the descriptors a workspace depended on at this revision, by
     * running its manifest through the same steps as the install (only with
     * the rules from the lockfile rather than the ones from the project).
     */
    pub fn workspace_dependencies(&self, workspace: &Workspace) -> Option<Vec<Descriptor>> {
        let manifest
            = self.manifests.get(workspace)?;

        let resolution
            = workspace_resolution(&self.lockfile.project.workspace_profiles, workspace.locator(), manifest.clone(), workspace.rel_path.is_empty().then_some(&self.lockfile.project.engines), true).ok()?;

        let (dependencies, _, _)
            = normalize_resolutions_with(&self.normalizer, &resolution).ok()?;

        Some(dependencies.into_values().collect())
    }
}

/**
 * Large projects have many more edges than they have nodes (their workspaces
 * tend to all depend on the same packages), so we refer to the nodes through
 * sequential ids to keep the cost of each edge as small as possible.
 */
#[derive(Default)]
struct NodeTable<'a> {
    ids: HashMap<TreeNode<'a>, usize>,
    nodes: Vec<TreeNode<'a>>,
}

impl<'a> NodeTable<'a> {
    /// Returns the id of the node, along with whether it's the first time we see it.
    fn register(&mut self, node: TreeNode<'a>) -> (usize, bool) {
        if let Some(id) = self.ids.get(&node) {
            return (*id, false);
        }

        let id
            = self.nodes.len();

        self.ids.insert(node, id);
        self.nodes.push(node);

        (id, true)
    }
}

struct TreeComparison<'a> {
    base: TreeRevision<'a>,
    current: TreeRevision<'a>,

    base_tree: LockfileTree<'a>,
    current_tree: LockfileTree<'a>,

    // When both lockfiles were generated with the same rules, identical
    // entries are guaranteed to yield identical dependencies; it saves us
    // from having to normalize the same dependencies twice.
    same_rules: bool,

    // Same idea for the workspaces, whose dependencies also depend on the
    // profiles they extend.
    same_workspace_rules: bool,

    table: NodeTable<'a>,
    dependents: Vec<Vec<usize>>,

    // What the descriptors resolve to, provided both lockfiles agree on it
    resolutions: HashMap<Descriptor, Option<usize>>,

    dirty: Vec<usize>,
    queue: Vec<(usize, Vec<Descriptor>)>,
}

impl<'a> TreeComparison<'a> {
    fn new(project: &'a Project, base: TreeRevision<'a>, current: TreeRevision<'a>) -> Self {
        let same_rules
            = base.lockfile.project.catalogs == current.lockfile.project.catalogs
                && base.lockfile.project.dependency_overrides == current.lockfile.project.dependency_overrides
                && base.lockfile.project.package_extensions == current.lockfile.project.package_extensions;

        let same_workspace_rules
            = same_rules
                && base.lockfile.project.workspace_profiles == current.lockfile.project.workspace_profiles
                && base.lockfile.project.engines == current.lockfile.project.engines;

        Self {
            base,
            current,

            base_tree: LockfileTree::new(project.workspace_set(), base),
            current_tree: LockfileTree::new(project.workspace_set(), current),

            same_rules,
            same_workspace_rules,

            table: NodeTable::default(),
            dependents: Vec::new(),

            resolutions: HashMap::new(),

            dirty: Vec::new(),
            queue: Vec::new(),
        }
    }

    fn register(&mut self, node: TreeNode<'a>) -> usize {
        let (id, is_new)
            = self.table.register(node);

        if is_new {
            self.dependents.push(Vec::new());

            // The workspaces are walked by whoever drives the comparison,
            // since their dependencies don't come from the lockfiles.
            if let TreeNode::Package(locator) = node {
                self.schedule(id, locator);
            }
        }

        id
    }

    fn schedule(&mut self, id: usize, locator: &'a Locator) {
        match self.shared_dependencies(locator) {
            Some(dependencies) => self.queue.push((id, dependencies)),
            None => self.dirty.push(id),
        }
    }

    /// Returns the dependencies of the given package, provided both lockfiles agree on them.
    fn shared_dependencies(&self, locator: &Locator) -> Option<Vec<Descriptor>> {
        let has_same_entry = self.same_rules
            && self.base.lockfile.recorded_entry(locator).map(|entry| &entry.resolution) == self.current.lockfile.recorded_entry(locator).map(|entry| &entry.resolution);

        self.current_tree.package_dependencies(locator)
            .filter(|dependencies| has_same_entry || self.base_tree.package_dependencies(locator).as_ref() == Some(dependencies))
    }

    /// Returns the dependencies of the given workspace, provided it had the same ones in both revisions.
    fn shared_workspace_dependencies(&self, workspace: &Workspace) -> Option<Vec<Descriptor>> {
        // Most workspaces have the very same manifest on both sides
        let has_same_manifest = self.same_workspace_rules
            && self.base.manifests.is_from_working_tree(workspace)
            && self.current.manifests.is_from_working_tree(workspace);

        self.current_tree.workspace_dependencies(workspace)
            .filter(|dependencies| has_same_manifest || self.base_tree.workspace_dependencies(workspace).as_ref() == Some(dependencies))
    }

    fn resolve(&mut self, descriptor: &Descriptor) -> Option<usize> {
        if let Some(resolution) = self.resolutions.get(descriptor) {
            return *resolution;
        }

        let node = self.current_tree.resolve(descriptor)
            .filter(|node| self.base_tree.resolve(descriptor).as_ref() == Some(node));

        let resolution = match node {
            Some(node) => Some(self.register(node)),
            None => None,
        };

        self.resolutions.insert(descriptor.clone(), resolution);
        resolution
    }

    fn visit<'b>(&mut self, id: usize, dependencies: impl IntoIterator<Item = &'b Descriptor>) {
        for descriptor in dependencies {
            let Some(dependency) = self.resolve(descriptor) else {
                // No need to go further; we know this node changed
                self.dirty.push(id);
                break;
            };

            self.dependents[dependency].push(id);
        }
    }
}

/**
 * Returns the workspaces whose dependency tree isn't the same in the two
 * revisions (typically the working tree and a base commit).
 *
 * We walk the two trees side by side (starting from the workspaces) until we
 * find a workspace or a package whose dependencies differ, or a descriptor
 * that resolves differently.
 */
pub fn find_changed_workspaces(project: &Project, base: TreeRevision<'_>, current: TreeRevision<'_>) -> BTreeSet<Ident> {
    // We can't tell what changed; better be safe than sorry
    if !describes_tree(base.lockfile) || !describes_tree(current.lockfile) {
        return project.workspaces.iter()
            .map(|workspace| workspace.name.clone())
            .collect();
    }

    let islands
        = workspace_islands(project, ManifestKind::PackageJson);

    let crate_islands
        = workspace_islands(project, ManifestKind::CargoToml);

    // The lockfile from the working tree may be stale (someone changed a
    // catalog but didn't run an install yet, say), in which case the rules
    // it stores aren't the ones that apply to the manifests anymore. That
    // can't happen with a lockfile from a commit, or at least it isn't for
    // the configuration from the working tree to tell.
    let live_dependencies
        = current.manifests.is_working_tree().then(|| project.workspace_dependencies());

    let mut comparison
        = TreeComparison::new(project, base, current);

    // We need all workspaces to be registered before we start walking, so
    // that they aren't mistaken for packages when found as dependencies.
    for workspace in &project.workspaces {
        comparison.register(TreeNode::Workspace(&workspace.name));
    }

    for workspace in &project.workspaces {
        let ident
            = &workspace.name;

        let id
            = comparison.register(TreeNode::Workspace(ident));

        let dependencies = comparison.shared_workspace_dependencies(workspace).filter(|dependencies| {
            let Some(live_dependencies) = &live_dependencies else {
                return true;
            };

            live_dependencies.get(ident)
                .and_then(|live_dependencies| live_dependencies.as_ref().ok())
                .is_some_and(|live_dependencies| live_dependencies.values().eq(dependencies.iter()))
        });

        let Some(dependencies) = dependencies else {
            comparison.dirty.push(id);
            continue;
        };

        // Changes made to the Cargo.toml itself are changes to the files of
        // the workspace, so the crates it depends on are all there is left
        if let Some(island_id) = crate_islands.get(ident) {
            if base.lockfile.islands.get(island_id) != current.lockfile.islands.get(island_id) {
                comparison.dirty.push(id);
                continue;
            }
        }

        // Islands have their own resolution table, in which a package always
        // resolves to the same version regardless of who depends on it. We
        // compare those tables as a whole rather than walk them; the only
        // dependencies we need to track are those on other workspaces.
        if let Some(island_id) = islands.get(ident) {
            if base.lockfile.islands.get(island_id) != current.lockfile.islands.get(island_id) {
                comparison.dirty.push(id);
                continue;
            }

            for descriptor in &dependencies {
                if let Some(workspace) = project.try_workspace_by_descriptor(descriptor).ok().flatten() {
                    let dependency
                        = comparison.register(TreeNode::Workspace(&workspace.name));

                    comparison.dependents[dependency].push(id);
                }
            }

            continue;
        }

        comparison.visit(id, &dependencies);
    }

    while let Some((id, dependencies)) = comparison.queue.pop() {
        comparison.visit(id, &dependencies);
    }

    // A node is affected as soon as anything it depends on is, no matter how deep
    let mut changed_workspaces
        = BTreeSet::new();
    let mut affected
        = vec![false; comparison.table.nodes.len()];

    while let Some(id) = comparison.dirty.pop() {
        if std::mem::replace(&mut affected[id], true) {
            continue;
        }

        comparison.dirty.extend(&comparison.dependents[id]);

        if let TreeNode::Workspace(ident) = comparison.table.nodes[id] {
            changed_workspaces.insert(ident.clone());
        }
    }

    changed_workspaces
}

/**
 * Computes for each workspace a hash covering its whole dependency tree, as
 * described by the lockfile.
 */
pub fn compute_workspace_tree_hashes(project: &Project, lockfile: &Lockfile) -> BTreeMap<Ident, Hash64> {
    if !describes_tree(lockfile) {
        return BTreeMap::new();
    }

    let manifests
        = WorkspaceManifests::working_tree();

    let tree
        = LockfileTree::new(project.workspace_set(), TreeRevision {lockfile, manifests: &manifests});

    let islands
        = workspace_islands(project, ManifestKind::PackageJson);
    let crate_islands
        = workspace_islands(project, ManifestKind::CargoToml);
    let workspace_dependencies
        = project.workspace_dependencies();

    let mut table
        = NodeTable::default();
    let mut dependencies_by_node: Vec<Vec<usize>>
        = Vec::new();

    // Nodes whose subtree the lockfile can't describe; they get no hash at
    // all rather than one computed from partial data
    let mut incomplete: Vec<bool>
        = Vec::new();

    // Some nodes have more to them than what the graph can express
    let mut extra_hash_segments: HashMap<usize, BTreeSet<String>>
        = HashMap::new();

    let mut resolutions: HashMap<Descriptor, Option<usize>>
        = HashMap::new();

    let mut queue
        = Vec::new();

    for (ident, dependencies) in &workspace_dependencies {
        let (id, _)
            = table.register(TreeNode::Workspace(ident));

        dependencies_by_node.push(Vec::new());
        incomplete.push(false);

        // A workspace whose dependencies we can't even normalize (a missing
        // catalog entry, say) has no tree we could describe
        if dependencies.is_err() {
            incomplete[id] = true;
        }

        let mut dependencies = dependencies.as_ref()
            .map_or_else(|_| vec![], |dependencies| dependencies.values().cloned().collect_vec());

        // Islands have their own resolution table which we hash as a whole;
        // the only dependencies that we need to walk are the workspaces.
        if let Some(island_id) = islands.get(ident) {
            dependencies.retain(|descriptor| {
                project.try_workspace_by_descriptor(descriptor).ok().flatten().is_some()
            });

            extra_hash_segments.entry(id)
                .or_default()
                .extend(island_segments(lockfile, island_id));
        }

        if let Some(island_id) = crate_islands.get(ident) {
            extra_hash_segments.entry(id)
                .or_default()
                .extend(island_segments(lockfile, island_id));
        }

        queue.push((id, dependencies));
    }

    while let Some((id, dependencies)) = queue.pop() {
        for descriptor in dependencies {
            let dependency = match resolutions.get(&descriptor) {
                Some(dependency) => *dependency,

                None => {
                    let dependency = tree.resolve(&descriptor).map(|node| {
                        let (dependency, is_new)
                            = table.register(node);

                        if is_new {
                            dependencies_by_node.push(Vec::new());
                            incomplete.push(false);

                            // All the workspaces have been queued upfront
                            if let TreeNode::Package(locator) = node {
                                match tree.package_dependencies(locator) {
                                    Some(dependencies) => queue.push((dependency, dependencies)),
                                    None => incomplete[dependency] = true,
                                }
                            }
                        }

                        dependency
                    });

                    resolutions.insert(descriptor.clone(), dependency);
                    dependency
                },
            };

            match dependency {
                Some(dependency) => {
                    dependencies_by_node[id].push(dependency);

                    // The graph records which nodes are reachable, not the
                    // name they're reachable under; without this, replacing
                    // an alias by the package it points at (or having two
                    // dependencies trade targets) wouldn't change anything.
                    extra_hash_segments.entry(id)
                        .or_default()
                        .insert(format!("{} -> {}", descriptor.ident.to_file_string(), table.nodes[dependency].to_file_string()));
                },

                // A descriptor we can't resolve means we don't know what this
                // node's tree looks like
                None => {
                    incomplete[id] = true;
                },
            }
        }
    }

    let hashes
        = compute_node_hashes(&table.nodes, &dependencies_by_node, &extra_hash_segments, &incomplete);

    workspace_dependencies.keys()
        .filter_map(|ident| {
            let hash
                = hashes[*table.ids.get(&TreeNode::Workspace(ident))?].clone();

            Some((ident.clone(), hash?))
        })
        .collect()
}

/**
 * Checks that the dependency tree an install resolved is the very same as
 * the one we reconstruct from what the install leaves behind: its lockfile,
 * and the manifests of the workspaces.
 *
 * That's the property the workspace change detection relies on: whatever
 * affects the dependency tree must be found in one of those two places,
 * since they are all we have to describe the tree of a past commit. A
 * setting, a file, or an environment variable that changes what gets
 * resolved without leaving a trace in the lockfile would make this check
 * fail as soon as it's used by an install.
 *
 * The reconstruction goes through the serialized lockfile, so that it can
 * only see what would actually be written.
 */
pub fn check_reconstructible(project: &Project, lockfile: &Lockfile, install_state: &InstallState, production: bool) -> Result<(), Error> {
    // Production installs don't resolve the development dependencies
    if production {
        return Ok(());
    }

    let serialized_lockfile
        = JsonDocument::to_string_pretty(lockfile)?;

    let reread_lockfile: Lockfile
        = JsonDocument::hydrate_from_str(&serialized_lockfile)
            .map_err(Error::LockfileParseError)?;

    let manifests
        = WorkspaceManifests::working_tree();

    let tree = LockfileTree::new(project.workspace_set(), TreeRevision {
        lockfile: &reread_lockfile,
        manifests: &manifests,
    });

    let mismatch = |subject: String, expected: String, actual: String| {
        Error::UnreconstructibleDependencyTree(format!("{}: the install got {}, the lockfile says {}", subject, expected, actual))
    };

    let print_descriptors = |descriptors: Option<&Vec<Descriptor>>| match descriptors {
        Some(descriptors) => format!("[{}]", descriptors.iter().map(|descriptor| descriptor.to_file_string()).join(", ")),
        None => "nothing".to_string(),
    };

    // Islands have their own resolution tables, which aren't walked
    let islands
        = workspace_islands(project, ManifestKind::PackageJson);

    let mut queue: Vec<Descriptor>
        = Vec::new();

    for workspace in &project.workspaces {
        if islands.contains_key(&workspace.name) {
            continue;
        }

        let Some(resolution) = install_state.normalized_resolutions.get(&workspace.locator()) else {
            continue;
        };

        let expected
            = resolution.dependencies.values().cloned().collect_vec();
        let actual
            = tree.workspace_dependencies(workspace);

        if actual.as_ref() != Some(&expected) {
            return Err(mismatch(format!("dependencies of {}", workspace.locator().to_file_string()), print_descriptors(Some(&expected)), print_descriptors(actual.as_ref())));
        }

        queue.extend(expected);
    }

    let mut seen_descriptors
        = BTreeSet::new();
    let mut seen_locators
        = BTreeSet::new();

    while let Some(descriptor) = queue.pop() {
        if !seen_descriptors.insert(descriptor.clone()) {
            continue;
        }

        let Some(expected_locator) = install_state.descriptor_to_locator.get(&descriptor) else {
            continue;
        };

        let expected_workspace
            = project.try_workspace_by_locator(expected_locator).ok().flatten();

        // The install gives aliases a locator of their own; the lockfile
        // records them under the package they point to.
        let recorded_locator = lockfile.recorded_entry(expected_locator)
            .map_or(expected_locator, |entry| &entry.resolution.locator);

        let is_same = match (tree.resolve(&descriptor), expected_workspace) {
            (Some(TreeNode::Workspace(ident)), Some(workspace)) => ident == &workspace.name,
            (Some(TreeNode::Package(locator)), None) => locator == recorded_locator,
            _ => false,
        };

        if !is_same {
            let actual = tree.resolve(&descriptor)
                .map_or_else(|| "nothing".to_string(), |node| node.to_file_string());

            return Err(mismatch(format!("resolution of {}", descriptor.to_file_string()), recorded_locator.to_file_string(), actual));
        }

        if expected_workspace.is_some() || !seen_locators.insert(recorded_locator.clone()) {
            continue;
        }

        let Some(resolution) = install_state.normalized_resolutions.get(expected_locator) else {
            continue;
        };

        let expected = resolution.dependencies.values()
            .chain(resolution.variants.iter())
            .cloned()
            .collect_vec();

        let actual
            = tree.package_dependencies(recorded_locator);

        if actual.as_ref() != Some(&expected) {
            return Err(mismatch(format!("dependencies of {}", recorded_locator.to_file_string()), print_descriptors(Some(&expected)), print_descriptors(actual.as_ref())));
        }

        queue.extend(expected);
    }

    Ok(())
}

/**
 * Lockfiles generated by other versions may not describe the tree the same
 * way we do (they don't all store the same rules, for a start); the next
 * install will regenerate them, but until then they can't be trusted.
 */
fn describes_tree(lockfile: &Lockfile) -> bool {
    lockfile.metadata.version == LockfileMetadata::new().version
}

/// What an island resolved, for the hash of the workspaces it installs.
fn island_segments<'a>(lockfile: &'a Lockfile, island_id: &str) -> impl Iterator<Item = String> + 'a {
    lockfile.islands.get(island_id).into_iter()
        .flat_map(|island| island.resolutions.iter())
        .map(|(descriptor, locator)| format!("{} -> {}", descriptor.to_file_string(), locator.to_file_string()))
}

/// The islands installing the workspaces of this kind of manifest.
fn workspace_islands(project: &Project, kind: ManifestKind) -> BTreeMap<Ident, String> {
    project.workspaces.iter()
        .filter(|workspace| workspace.manifest_kind() == kind)
        .filter_map(|workspace| Some((workspace.name.clone(), workspace.island.clone()?)))
        .collect()
}

/**
 * Hashes each node, mixing in the hashes of everything it depends on.
 *
 * Nodes flagged as incomplete (and, transitively, everyone depending on
 * them) get `None` rather than a hash: a hash computed from a tree we can
 * only partially describe looks just as authoritative as a real one, and
 * whoever keys a cache on it would never know.
 */
fn compute_node_hashes(
    nodes: &[TreeNode<'_>],
    dependencies_by_node: &[Vec<usize>],
    extra_hash_segments: &HashMap<usize, BTreeSet<String>>,
    incomplete: &[bool],
) -> Vec<Option<Hash64>> {
    let sccs
        = scc_tarjan_pearce_core(dependencies_by_node);

    let mut scc_by_node
        = vec![0; nodes.len()];

    for (scc_id, scc) in sccs.iter().enumerate() {
        for id in scc {
            scc_by_node[*id] = scc_id;
        }
    }

    let mut scc_hashes: Vec<Option<Hash64>>
        = Vec::with_capacity(sccs.len());

    // The components are returned in reverse topological order, so by the
    // time we process one all the components it depends on have their hash.
    for (scc_id, scc) in sccs.iter().enumerate() {
        let mut member_strings
            = scc.iter()
                .map(|id| nodes[*id].to_file_string())
                .collect_vec();

        member_strings.sort();

        let mut extra_strings
            = scc.iter()
                .flat_map(|id| extra_hash_segments.get(id))
                .flatten()
                .collect_vec();

        extra_strings.sort();
        extra_strings.dedup();

        let mut external_sccs
            = scc.iter()
                .flat_map(|id| &dependencies_by_node[*id])
                .map(|dependency| scc_by_node[*dependency])
                .filter(|dependency_scc_id| *dependency_scc_id != scc_id)
                .collect_vec();

        external_sccs.sort();
        external_sccs.dedup();

        // The components are processed dependencies-first, so anything this
        // one depends on already knows whether it could be described
        let is_incomplete = scc.iter().any(|id| incomplete[*id])
            || external_sccs.iter().any(|dependency_scc_id| scc_hashes.get(*dependency_scc_id).is_none_or(Option::is_none));

        if is_incomplete {
            scc_hashes.push(None);
            continue;
        }

        let mut external_hashes
            = external_sccs.into_iter()
                .filter_map(|dependency_scc_id| scc_hashes.get(dependency_scc_id)?.as_ref())
                .collect_vec();

        external_hashes.sort();
        external_hashes.dedup();

        let mut hash_writer
            = Hash64Writer::new();

        for s in &member_strings {
            hash_writer.update(s);
        }

        for s in extra_strings {
            hash_writer.update(s);
        }

        for h in external_hashes {
            hash_writer.update(h.to_file_string());
        }

        scc_hashes.push(Some(hash_writer.finalize()));
    }

    scc_by_node.into_iter()
        .map(|scc_id| scc_hashes[scc_id].clone())
        .collect()
}
