use std::collections::{BTreeMap, BTreeSet};

use itertools::Itertools;
use zpm_primitives::{Descriptor, Ident, Locator, Reference, WorkspaceIdentRange, WorkspaceIdentReference, WorkspacePathRange, WorkspacePathReference};

use crate::{
    error::Error, install::{InstallContext, IntoResolutionResult, ResolutionResult}, lockfile::LockfileWorkspaceProfiles, manifest::Manifest, project::Workspace, resolvers::Resolution
};

/// The profile that applies to every workspace, whether they extend it or not.
const DEFAULT_PROFILE: &str = "default";

/// Lists the profiles that apply to a workspace, from the one whose
/// definition of a dependency wins to the one that only gets to define what
/// the others didn't:
///
/// - first the profiles the workspace extends, then the profiles those
///   extend, and so on: the closer a profile is to the workspace, the more
///   specific to it;
/// - at the same distance, a profile wins over those listed before it;
/// - the default profile comes after all of them, followed by what it
///   extends, even when one of the profiles above extends it: it's the
///   fallback of the whole project.
fn resolve_extends<'a>(profiles: &'a LockfileWorkspaceProfiles, extends: Vec<&'a str>) -> Result<Vec<&'a str>, Error> {
    order_profiles(extends, |name| {
        let profile
            = profiles.get(name)?;

        Some(profile.extends.iter().map(|s| s.as_str()).collect_vec())
    })
}

/// Lists the profiles that apply to the workspace described by the given
/// manifest, in the order `resolve_extends` documents.
pub fn applicable_profiles<'a>(profiles: &'a LockfileWorkspaceProfiles, manifest: &'a Manifest) -> Result<Vec<&'a str>, Error> {
    let base_extends
        = manifest.extends.iter()
            .map(|s| s.as_str())
            .collect_vec();

    resolve_extends(profiles, base_extends)
}

/// Turns the manifest of a workspace into the resolution the install works
/// with, ie. with the dependencies brought by the workspace profiles but
/// before any normalization (catalogs, overrides, ...) took place.
///
/// The profiles are taken as data rather than from the configuration, so
/// that the dependencies of a workspace can be computed the exact same way
/// for the project we're in and for the one a past lockfile describes.
///
/// The engines of the project (`.node-version`, `.python-version`) are
/// given for the root workspace only, since they're dependencies of that
/// workspace only; the other packages get them through their PATH instead
/// (cf `Project::engine_binaries`), which avoids growing the dependency
/// graph. A dependency explicitly declared by the root workspace takes
/// precedence.
pub fn workspace_resolution(profiles: &LockfileWorkspaceProfiles, locator: Locator, mut manifest: Manifest, engines: Option<&crate::engines::Engines>, include_dev_dependencies: bool) -> Result<Resolution, Error> {
    let extended_profiles = applicable_profiles(profiles, &manifest)?
        .into_iter()
        .map(|name| name.to_string())
        .collect_vec();

    // The workspace's own devDependencies win over every profile, and a
    // profile over the ones that come after it.
    for profile_name in &extended_profiles {
        if let Some(profile) = profiles.get(profile_name) {
            for (ident, range) in &profile.dev_dependencies {
                if !manifest.dev_dependencies.contains_key(ident) {
                    manifest.dev_dependencies.insert(ident.clone(), Descriptor::new_bound(ident.clone(), range.clone(), None));
                }
            }
        }
    }

    if let Some(engines) = engines {
        for descriptor in engines.descriptors() {
            let is_declared
                = manifest.remote.dependencies.contains_key(&descriptor.ident)
                    || manifest.remote.optional_dependencies.contains_key(&descriptor.ident)
                    || manifest.dev_dependencies.contains_key(&descriptor.ident);

            if !is_declared {
                manifest.dev_dependencies.insert(descriptor.ident.clone(), descriptor);
            }
        }
    }

    let mut resolution
        = Resolution::from_remote_manifest(locator, manifest.remote);

    if include_dev_dependencies {
        resolution.dependencies.extend(manifest.dev_dependencies);
    }

    Ok(resolution)
}

/// `resolve_extends`, given what each profile extends (`None` for a profile
/// that doesn't exist).
fn order_profiles<'a>(extends: Vec<&'a str>, get_profile_extends: impl Fn(&'a str) -> Option<Vec<&'a str>>) -> Result<Vec<&'a str>, Error> {
    let mut precedence
        = vec![];

    let mut seen
        = BTreeSet::new();

    let mut walks
        = vec![(extends, false)];

    if get_profile_extends(DEFAULT_PROFILE).is_some() {
        walks.push((vec![DEFAULT_PROFILE], true));
    }

    for (mut level, is_default_walk) in walks {
        while !level.is_empty() {
            let mut next_level
                = vec![];

            // The profiles of a level are in the order they are listed in;
            // going through them backwards puts the later ones first, both
            // in the result and among the profiles of the next level.
            for name in level.into_iter().rev() {
                let profile_extends
                    = get_profile_extends(name)
                        .ok_or_else(|| Error::WorkspaceProfileNotFound(name.to_string()))?;

                if name == DEFAULT_PROFILE && !is_default_walk {
                    continue;
                }

                if !seen.insert(name) {
                    continue;
                }

                precedence.push(name);

                next_level.splice(0..0, profile_extends);
            }

            level = next_level;
        }
    }

    Ok(precedence)
}

fn resolve_workspace(context: &InstallContext<'_>, locator: Locator, workspace: &Workspace) -> Result<ResolutionResult, Error> {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    // What a crate depends on is solved by its island, from its Cargo.toml
    // (cf `island::resolve_island`)
    let Some(manifest) = workspace.package_json() else {
        return Resolution::new_empty(locator, zpm_semver::Version::new())
            .into_resolution_result(context);
    };

    let root_workspace
        = project.root_workspace();

    let is_root_workspace = match &locator.reference {
        Reference::WorkspaceIdent(params) => params.ident == root_workspace.name,
        Reference::WorkspacePath(params) => params.path == root_workspace.rel_path,
        _ => false,
    };

    let engines
        = is_root_workspace.then_some(&project.engines);

    let mut resolution
        = workspace_resolution(&context.workspace_profiles, locator, manifest.clone(), engines, !context.prune_dev_dependencies)?;

    // The workspaces of another tree get their dependencies from that tree
    // (cf `InstallContext::leaf_workspaces`); what this one would resolve
    // for them wouldn't be installed
    let is_leaf = project.try_workspace_by_locator(&resolution.locator).ok().flatten()
        .is_some_and(|workspace| context.leaf_workspaces.contains(&workspace.name));

    if is_leaf {
        resolution = Resolution {
            dependencies: BTreeMap::new(),
            peer_dependencies: BTreeMap::new(),
            optional_dependencies: BTreeSet::new(),
            optional_peer_dependencies: BTreeSet::new(),
            missing_peer_dependencies: BTreeSet::new(),
            variants: Vec::new(),
            ..resolution
        };
    }

    resolution.into_resolution_result(context)
}

pub fn resolve_name_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor, params: &WorkspaceIdentRange) -> Result<ResolutionResult, Error> {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    let workspace
        = project.workspace_by_ident(&params.ident)?;

    let reference = WorkspaceIdentReference {
        ident: params.ident.clone(),
    };

    let locator
        = descriptor.resolve_with(reference.into());

    resolve_workspace(context, locator, workspace)
}

/// The workspace that a range of the npm registry leads to, when they can
/// (cf `enableTransparentWorkspaces`). The crates sharing the name of the
/// package aren't it.
pub fn resolve_transparent_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor) -> Option<ResolutionResult> {
    let workspace = context.project
        .expect("The project is required for resolving a workspace package")
        .workspace_set()
        .try_package_by_ident(&descriptor.ident)?;

    resolve_name_descriptor(context, descriptor, &WorkspaceIdentRange {ident: workspace.name.clone()}).ok()
}

pub fn resolve_path_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor, params: &WorkspacePathRange) -> Result<ResolutionResult, Error> {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    let workspace
        = project.workspace_by_rel_path(&params.path)?;

    resolve_name_descriptor(context, descriptor, &WorkspaceIdentRange {ident: workspace.name.clone()})
}

/// Same as `resolve_transparent_descriptor`, but the result only depends on
/// the workspace.
pub fn resolve_package_ident(context: &InstallContext<'_>, ident: &Ident) -> Option<ResolutionResult> {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    let workspace = project.workspace_set()
        .try_package_by_ident(ident)?;

    let locator = Locator::new(ident.clone(), WorkspaceIdentReference {
        ident: workspace.name.clone(),
    }.into());

    let Reference::WorkspaceIdent(reference) = &locator.reference else {
        panic!("Expected the locator to be a workspace ident");
    };

    let resolved
        = resolve_locator_ident(context, &locator, reference)
            .expect("Expected the locator to be resolved");

    Some(resolved)
}

pub fn resolve_locator_ident(context: &InstallContext<'_>, locator: &Locator, params: &WorkspaceIdentReference) -> Result<ResolutionResult, Error> {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    resolve_workspace(context, locator.clone(), project.workspace_by_ident(&params.ident)?)
}

pub fn resolve_locator_path(context: &InstallContext<'_>, locator: &Locator, params: &WorkspacePathReference) -> Result<ResolutionResult, Error> {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    resolve_workspace(context, locator.clone(), project.workspace_by_rel_path(&params.path)?)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn order<'a>(extends: &[&'a str], profiles: &[(&'a str, &[&'a str])]) -> Result<Vec<&'a str>, Error> {
        let profiles: BTreeMap<&str, Vec<&str>>
            = profiles.iter().map(|(name, extends)| (*name, extends.to_vec())).collect();

        order_profiles(extends.to_vec(), |name| profiles.get(name).cloned())
    }

    #[test]
    fn orders_listed_profiles_from_last_to_first() {
        let profiles: &[(&str, &[&str])]
            = &[("first", &[]), ("second", &[]), ("third", &[])];

        assert_eq!(order(&["first", "second", "third"], profiles).unwrap(), vec!["third", "second", "first"]);
    }

    #[test]
    fn orders_listed_profiles_before_inherited_ones() {
        let profiles: &[(&str, &[&str])]
            = &[("child", &["parent"]), ("parent", &["grandparent"]), ("grandparent", &[]), ("other", &[])];

        assert_eq!(order(&["other", "child"], profiles).unwrap(), vec!["child", "other", "parent", "grandparent"]);
        assert_eq!(order(&["child", "other"], profiles).unwrap(), vec!["other", "child", "parent", "grandparent"]);
    }

    #[test]
    fn orders_inherited_profiles_like_the_profiles_that_extend_them() {
        let profiles: &[(&str, &[&str])]
            = &[("a", &["a1", "a2"]), ("b", &["b1", "b2"]), ("a1", &[]), ("a2", &[]), ("b1", &[]), ("b2", &[])];

        assert_eq!(order(&["a", "b"], profiles).unwrap(), vec!["b", "a", "b2", "b1", "a2", "a1"]);
    }

    #[test]
    fn keeps_a_profile_at_its_highest_position() {
        let profiles: &[(&str, &[&str])]
            = &[("a", &["shared"]), ("b", &["shared", "a"]), ("shared", &["a"])];

        assert_eq!(order(&["a", "shared"], profiles).unwrap(), vec!["shared", "a"]);
        assert_eq!(order(&["b"], profiles).unwrap(), vec!["b", "a", "shared"]);
    }

    #[test]
    fn orders_the_default_profile_last() {
        let profiles: &[(&str, &[&str])]
            = &[("default", &["base"]), ("base", &[]), ("named", &["default", "parent"]), ("parent", &[])];

        assert_eq!(order(&[], profiles).unwrap(), vec!["default", "base"]);
        assert_eq!(order(&["named"], profiles).unwrap(), vec!["named", "parent", "default", "base"]);
        assert_eq!(order(&["named", "default"], profiles).unwrap(), vec!["named", "parent", "default", "base"]);
        assert_eq!(order(&["default", "base"], profiles).unwrap(), vec!["base", "default"]);
    }

    #[test]
    fn works_without_default_profile() {
        let profiles: &[(&str, &[&str])]
            = &[("named", &[])];

        assert_eq!(order(&[], profiles).unwrap(), Vec::<&str>::new());
        assert_eq!(order(&["named"], profiles).unwrap(), vec!["named"]);
    }

    #[test]
    fn rejects_unknown_profiles() {
        let profiles: &[(&str, &[&str])]
            = &[("named", &["missing"])];

        assert!(matches!(order(&["named"], profiles), Err(Error::WorkspaceProfileNotFound(name)) if name == "missing"));
        assert!(matches!(order(&["default"], profiles), Err(Error::WorkspaceProfileNotFound(name)) if name == "default"));
    }
}
