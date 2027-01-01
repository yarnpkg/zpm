//! Builds the [`Sbom`] of a project from its install state.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use packageurl::PackageUrl;
use sha2::Digest;
use zpm_git::GitSource;
use zpm_primitives::{Ident, Locator, Reference};
use zpm_utils::ToFileString;

use crate::{
    error::Error,
    cargo::manifest::{CARGO_MANIFEST_NAME, CargoPackage},
    fetchers::{self, PackageData, SyncFetchAttempt},
    http_npm,
    install::{InstallContext, InstallState},
    island::{ResolvedIsland, resolve_cargo_islands},
    lazy,
    manifest::Manifest,
    project::{Project, Workspace},
    resolvers::Resolution,
    tree_resolver::ResolutionTree,
};

use super::{metadata::strip_credentials, Component, ComponentKind, DependencyKind, PackageMetadata, Sbom, Source};

pub struct CollectOptions {
    /// Whether to describe every workspace rather than the active one
    pub all: bool,

    pub tool_version: String,
    pub timestamp: DateTime<Utc>,
    pub reproducible: bool,
}

/// Whether the workspace declares the dependency for its production code
/// (the dependencies of a workspace are listed in a single map, along with
/// its devDependencies).
fn is_production_dependency(manifest: &Manifest, ident: &Ident) -> bool {
    manifest.remote.dependencies.contains_key(ident)
        || manifest.remote.optional_dependencies.contains_key(ident)
}

/// A package as it is in one of the trees of the project (the index is the
/// one of the tree in `InstallState::resolution_trees`); the same package
/// can depend on other things from a tree to the next.
type Instance = (usize, Locator);

struct Graph<'a> {
    project: &'a Project,
    install_state: &'a InstallState,
    trees: Vec<&'a ResolutionTree>,
    cargo_islands: Vec<ResolvedIsland>,
}

impl<'a> Graph<'a> {
    /// Packages that don't support the current system aren't installed, so
    /// they aren't part of what the document describes.
    fn is_disabled(&self, locator: &Locator) -> bool {
        self.install_state.disabled_locators.contains(&locator.physical_locator())
    }

    fn workspace(&self, locator: &Locator) -> Result<Option<&'a Workspace>, Error> {
        self.project.try_workspace_by_locator(&locator.physical_locator())
    }

    /// The instance of a workspace in the tree it gets its dependencies from
    fn workspace_instance(&self, workspace: &Workspace) -> Instance {
        (self.install_state.workspace_resolution_tree_index(&workspace.name), workspace.locator())
    }

    fn cargo_island(&self, tree_idx: usize) -> Option<&ResolvedIsland> {
        let island_id
            = self.install_state.resolution_tree_island_id(tree_idx)?;

        self.cargo_islands.iter()
            .find(|island| island.id == island_id)
    }

    /// What the Cargo.toml of a workspace says about it, if it's a crate.
    fn crate_package(&self, workspace: &Workspace) -> Option<&CargoPackage> {
        self.cargo_islands.iter()
            .find_map(|island| island.manifests.crates()?.packages.get(&workspace.name))
    }

    /// The dependencies of a package instance (which may be a virtual one),
    /// along with whether they're development dependencies.
    fn dependencies(&self, (tree_idx, locator): &Instance) -> Result<Vec<(Instance, DependencyKind)>, Error> {
        let tree
            = self.trees[*tree_idx];

        let Some(resolution) = tree.locator_resolutions.get(locator) else {
            return Ok(vec![]);
        };

        let workspace
            = self.workspace(locator)?;

        let crates
            = self.cargo_island(*tree_idx).and_then(|island| island.manifests.crates());

        let is_production_dependency = |workspace: &Workspace, ident: &Ident| match crates {
            Some(crates) => !crates.dev_dependencies.get(&workspace.name).is_some_and(|dependencies| dependencies.contains(ident)),
            None => workspace.package_json().is_some_and(|manifest| is_production_dependency(manifest, ident)),
        };

        let mut dependencies
            = vec![];

        for (ident, descriptor) in &resolution.dependencies {
            // Missing peer dependencies don't resolve to anything
            let Some(dependency) = tree.descriptor_to_locator.get(descriptor) else {
                continue;
            };

            if self.is_disabled(dependency) {
                continue;
            }

            let kind = match workspace {
                Some(workspace) if !is_production_dependency(workspace, ident) => DependencyKind::Development,
                _ => DependencyKind::Production,
            };

            // What a tree knows of the workspaces of another one is what
            // it resolved for them itself, which isn't what they got
            // installed with
            let instance
                = self.install_state.followed_instance(*tree_idx, dependency);

            dependencies.push((instance, kind));
        }

        Ok(dependencies)
    }

    /// Lists the package instances reachable from the given ones. With
    /// `production_only`, the development dependencies of the workspaces
    /// aren't followed.
    fn traverse(&self, roots: &[Instance], production_only: bool) -> Result<BTreeSet<Instance>, Error> {
        let mut seen
            = BTreeSet::new();
        let mut queue
            = roots.to_vec();

        while let Some(instance) = queue.pop() {
            if !seen.insert(instance.clone()) {
                continue;
            }

            for (dependency, kind) in self.dependencies(&instance)? {
                if production_only && kind == DependencyKind::Development {
                    continue;
                }

                if !seen.contains(&dependency) {
                    queue.push(dependency);
                }
            }
        }

        Ok(seen)
    }
}

pub async fn collect(project: &Project, options: CollectOptions) -> Result<Sbom, Error> {
    let install_state
        = project.install_state.as_ref()
            .ok_or(Error::InstallStateNotFound)?;

    let graph = Graph {
        project,
        install_state,
        trees: install_state.resolution_trees().collect(),
        cargo_islands: resolve_cargo_islands(project)?,
    };

    let (subject_workspace, root_workspaces) = if options.all {
        (project.root_workspace(), project.workspaces.iter().collect::<Vec<_>>())
    } else {
        let active_workspace
            = project.active_workspace()?;

        (active_workspace, vec![active_workspace])
    };

    let subject
        = subject_workspace.locator();

    let roots
        = root_workspaces.iter()
            .map(|workspace| graph.workspace_instance(workspace))
            .collect::<Vec<_>>();

    let instances
        = graph.traverse(&roots, false)?;

    // A package is only needed for development when the workspaces can't
    // reach it without going through their development dependencies
    let production_packages
        = graph.traverse(&roots, true)?
            .into_iter()
            .map(|(_, locator)| locator.physical_locator())
            .collect::<BTreeSet<_>>();

    let mut dependencies
        = BTreeMap::<Locator, BTreeMap<Locator, DependencyKind>>::new();

    // All the instances of a package share the same manifest, so any of
    // them tells us what we need to know about the package itself
    let mut resolutions
        = BTreeMap::new();

    for instance in &instances {
        let (tree_idx, locator)
            = instance;

        let physical_locator
            = locator.physical_locator();

        if let Some(resolution) = graph.trees[*tree_idx].locator_resolutions.get(locator) {
            resolutions.entry(physical_locator.clone()).or_insert(resolution);
        }

        let entry
            = dependencies.entry(physical_locator.clone()).or_default();

        // Virtual instances get collapsed into the package they come from,
        // which thus depends on what each of them depends on
        for ((_, dependency), kind) in graph.dependencies(instance)? {
            let physical_dependency
                = dependency.physical_locator();

            if physical_dependency == physical_locator {
                continue;
            }

            let existing_kind
                = entry.entry(physical_dependency).or_insert(kind);

            *existing_kind = (*existing_kind).max(kind);
        }
    }

    // The workspaces of the project are listed as dependencies of the root
    // workspace, so that every package of the document can be reached from
    // its subject
    if options.all {
        let entry
            = dependencies.entry(subject.clone()).or_default();

        for workspace in &root_workspaces {
            let locator
                = workspace.locator();

            if locator != subject {
                entry.entry(locator).or_insert(DependencyKind::Production);
            }
        }
    }

    let package_cache
        = project.package_cache()?;

    let context
        = InstallContext::default()
            .with_package_cache(Some(&package_cache))
            .with_project(Some(project));

    let mut components
        = BTreeMap::new();

    for locator in dependencies.keys() {
        let resolution
            = resolutions.get(locator)
                .ok_or_else(|| Error::InvalidResolution(format!("Expected {} to be in the resolution tree", locator.to_file_string())))?;

        let mut component = match graph.workspace(locator)? {
            Some(workspace) => describe_workspace(workspace, graph.crate_package(workspace)),
            None => describe_package(project, &context, install_state, locator, resolution).await?,
        };

        component.dev_only
            = *locator != subject && !production_packages.contains(locator);

        components.insert(locator.clone(), component);
    }

    // Packages without dependencies are listed as well, as an explicit
    // statement that they don't have any
    dependencies.retain(|_, dependencies| !dependencies.is_empty());

    Ok(Sbom {
        tool_version: options.tool_version,
        timestamp: options.timestamp,
        reproducible: options.reproducible,
        subject,
        components,
        dependencies,
    })
}

fn describe_workspace(workspace: &Workspace, crate_package: Option<&CargoPackage>) -> Component {
    let mut component
        = Component::new(ComponentKind::Workspace, workspace.name.clone());

    if let Some(package) = crate_package {
        component.version = Some(package.version.to_file_string());

        if let Ok(text) = workspace.path.with_join_str(CARGO_MANIFEST_NAME).fs_read_text() {
            component.metadata = PackageMetadata::from_cargo_manifest(&text);
        }

        return component;
    }

    component.version
        = workspace.version()
            .map(|version| version.to_file_string());

    // Workspaces that aren't private are meant to be published, under the
    // name and version their manifest lists
    if workspace.package_json().and_then(|manifest| manifest.private) != Some(true) {
        component.purl = component.version.as_ref()
            .and_then(|version| npm_purl(&workspace.name, version));
    }

    if let Ok(bytes) = workspace.manifest_path().fs_read() {
        component.metadata = PackageMetadata::from_manifest_bytes(&bytes);
    }

    component
}

/// The name of the package a locator points to, which isn't the name it's
/// installed under for aliases.
fn package_ident(locator: &Locator) -> Ident {
    match &locator.reference {
        Reference::Registry(params) => params.ident.clone(),
        Reference::PypiRegistry(params) => params.ident.clone(),
        Reference::CargoRegistry(params) => params.ident.clone(),
        Reference::Patch(params) => package_ident(&params.inner.0),
        _ => locator.ident.clone(),
    }
}

fn package_version(locator: &Locator, resolution: &Resolution) -> String {
    match &locator.reference {
        Reference::Shorthand(params) => params.version.to_file_string(),
        Reference::Registry(params) => params.version.to_file_string(),

        // The resolution only stores a semver approximation of the version
        Reference::PypiShorthand(params) => params.version.to_file_string(),
        Reference::PypiRegistry(params) => params.version.to_file_string(),
        Reference::CargoShorthand(params) => params.version.to_file_string(),
        Reference::CargoRegistry(params) => params.version.to_file_string(),
        Reference::CargoGit(params) => params.version.to_file_string(),

        Reference::Patch(params) => package_version(&params.inner.0, resolution),
        _ => resolution.version.to_file_string(),
    }
}

fn sanitize_url(url: &str) -> Option<String> {
    let mut url
        = url::Url::parse(url).ok()?;

    strip_credentials(&mut url);

    Some(url.to_string())
}

/// The URL of the archive of an npm package, on the registry Yarn gets it
/// from. It's written the way registries list it (`dist.tarball`), which
/// Yarn requests with an encoded slash for scoped packages.
fn npm_archive_url(project: &Project, ident: &Ident, version: &zpm_semver::Version) -> Option<String> {
    let registry
        = http_npm::get_registry_for_ident(&project.config, Some(ident), false).ok()?;

    sanitize_url(&format!("{}/{}/-/{}-{}.tgz", registry.trim_end_matches('/'), ident.as_str(), ident.name(), version.to_file_string()))
}

/// A package URL (https://github.com/package-url/purl-spec), the identifier
/// vulnerability databases and license scanners look packages up with. The
/// library applies the rules of each type (lowercased npm and PyPI names,
/// ...) and encodes each part.
fn purl(package_type: &str, namespace: Option<&str>, name: &str, version: &str) -> Option<String> {
    let mut purl
        = PackageUrl::new(package_type, name).ok()?;

    if let Some(namespace) = namespace {
        purl.with_namespace(namespace).ok()?;
    }

    purl.with_version(version).ok()?;

    Some(purl.to_string())
}

/// `pkg:cargo/name@1.2.3?vcs_url=git+<url>@<commit>`
fn git_crate_purl(ident: &Ident, version: &str, url: &str, commit: &str) -> Option<String> {
    let mut purl
        = PackageUrl::new("cargo", ident.as_str()).ok()?;

    purl.with_version(version).ok()?;
    purl.add_qualifier("vcs_url", format!("git+{url}@{commit}")).ok()?;

    Some(purl.to_string())
}

/// `pkg:npm/%40scope/name@1.2.3`
fn npm_purl(ident: &Ident, version: &str) -> Option<String> {
    purl("npm", ident.scope(), ident.name(), version)
}

/// The package URL of a package, and where it gets downloaded from.
fn identify_package(project: &Project, locator: &Locator) -> (Option<String>, Option<Source>) {
    match &locator.reference {
        Reference::Shorthand(params) => (
            npm_purl(&locator.ident, &params.version.to_file_string()),
            npm_archive_url(project, &locator.ident, &params.version).map(Source::Registry),
        ),

        Reference::Registry(params) => (
            npm_purl(&params.ident, &params.version.to_file_string()),
            match &params.url {
                Some(url) => sanitize_url(&url.0),
                None => npm_archive_url(project, &params.ident, &params.version),
            }.map(Source::Registry),
        ),

        Reference::PypiShorthand(params) => (
            purl("pypi", None, locator.ident.as_str(), &params.version.to_file_string()),
            params.url.as_ref().and_then(|url| sanitize_url(url.0.split('#').next()?)).map(Source::Registry),
        ),

        Reference::PypiRegistry(params) => (
            purl("pypi", None, params.ident.as_str(), &params.version.to_file_string()),
            params.url.as_ref().and_then(|url| sanitize_url(url.0.split('#').next()?)).map(Source::Registry),
        ),

        // Finding out where the registry has its archives takes a request
        Reference::CargoShorthand(params) => (
            purl("cargo", None, locator.ident.as_str(), &params.version.to_file_string()),
            None,
        ),

        Reference::CargoRegistry(params) => (
            purl("cargo", None, params.ident.as_str(), &params.version.to_file_string()),
            None,
        ),

        Reference::CargoGit(params) => {
            let url
                = sanitize_url(params.source.url());

            // Otherwise it would be the crate of the registry
            let purl = url.as_ref()
                .and_then(|url| git_crate_purl(&locator.ident, &params.version.to_file_string(), url, &params.commit));

            (purl, url.map(|url| Source::Git {url, commit: params.commit.clone()}))
        },

        Reference::Git(params) => match &params.git.repo {
            GitSource::GitHub {owner, repository} => (
                purl("github", Some(owner), repository.strip_suffix(".git").unwrap_or(repository), &params.git.commit),
                Some(Source::Git {url: format!("https://github.com/{}/{}.git", owner, repository), commit: params.git.commit.clone()}),
            ),

            GitSource::Url(url) => (
                None,
                sanitize_url(url).map(|url| Source::Git {url, commit: params.git.commit.clone()}),
            ),
        },

        Reference::Url(params) => (
            None,
            sanitize_url(&params.url).map(Source::Url),
        ),

        // A patched package is still the package it patches, as far as
        // vulnerabilities and licenses are concerned
        Reference::Patch(params) => identify_package(project, &params.inner.0),

        _ => (None, None),
    }
}

async fn describe_package(project: &Project, context: &InstallContext<'_>, install_state: &InstallState, locator: &Locator, resolution: &Resolution) -> Result<Component, Error> {
    if let Reference::Builtin(params) = &locator.reference {
        let mut component
            = Component::new(ComponentKind::Builtin, locator.ident.clone());

        component.version = Some(params.version.to_file_string());

        return Ok(component);
    }

    let mut component
        = Component::new(ComponentKind::Package, package_ident(locator));

    component.version = Some(package_version(locator, resolution));
    component.patched = matches!(locator.reference, Reference::Patch(_));

    (component.purl, component.source)
        = identify_package(project, locator);

    // Link dependencies point to arbitrary folders, which have no manifest
    if locator.reference.is_link() {
        return Ok(component);
    }

    let is_lazy
        = install_state.lazy_locators.contains(locator);

    let Some(package_data) = fetch_package_data(context, locator, is_lazy).await? else {
        return Ok(component);
    };

    if matches!(locator.reference, Reference::PypiShorthand(_) | Reference::PypiRegistry(_)) {
        if let PackageData::Zip {archive_path, ..} = &package_data {
            // PyPI archives are cached as downloaded (unlike npm packages,
            // which are repacked), so they hash to what the index lists
            if let Ok(bytes) = archive_path.fs_read() {
                component.sha256 = Some(hex::encode(sha2::Sha256::digest(&bytes)));
                component.metadata = super::metadata::from_pypi_archive(archive_path, &bytes);
            }
        }

        return Ok(component);
    }

    if matches!(locator.reference, Reference::CargoShorthand(_) | Reference::CargoRegistry(_) | Reference::CargoGit(_)) {
        // The archives of the crates come with the checksum of the original
        component.sha256
            = read_package_file(&package_data, fetchers::cargo::CHECKSUM_FILE_NAME)
                .and_then(|content| fetchers::cargo::parse_checksum_file(&content).ok().flatten());

        if let Some(bytes) = read_package_file(&package_data, CARGO_MANIFEST_NAME) {
            component.metadata = PackageMetadata::from_cargo_manifest(&String::from_utf8_lossy(&bytes));
        }

        return Ok(component);
    }

    if let Some(bytes) = read_package_file(&package_data, "package.json") {
        component.metadata = PackageMetadata::from_manifest_bytes(&bytes);
    }

    Ok(component)
}

/// Retrieves the package from the cache, the same way the install does.
/// Packages missing from the cache get fetched again, except for the lazy
/// ones: not downloading them until they're needed is their whole point.
async fn fetch_package_data(context: &InstallContext<'_>, locator: &Locator, is_lazy: bool) -> Result<Option<PackageData>, Error> {
    // The fetchers of registry packages may query the registry before
    // looking into the cache; this lookup never does
    if matches!(locator.reference, Reference::Shorthand(_) | Reference::Registry(_) | Reference::PypiShorthand(_) | Reference::PypiRegistry(_) | Reference::CargoShorthand(_) | Reference::CargoRegistry(_) | Reference::CargoGit(_)) {
        if let SyncFetchAttempt::Success(result) = fetchers::try_fetch_locator_sync(context.clone(), locator, false, vec![])? {
            return Ok(Some(result.package_data));
        }
    }

    if is_lazy {
        return Ok(None);
    }

    let result
        = lazy::fetch_with_dependencies(context, locator).await?;

    Ok(Some(result.package_data))
}

/// Reads a file of a fetched package. The archives of npm packages store
/// the manifest first, so that it can be read without going through the
/// rest of the archive.
fn read_package_file(package_data: &PackageData, name: &str) -> Option<Vec<u8>> {
    match package_data {
        PackageData::Zip {archive_path, ..} => {
            let expected_name
                = package_data.package_subpath()
                    .with_join_str(name);

            let index
                = zpm_formats::zip::read_zip_index(archive_path).ok()?;

            if let Some(first_entry) = index.first_entry {
                if first_entry.name == expected_name {
                    return Some(first_entry.data.into_owned());
                }
            }

            // Archives written by other tools may store it anywhere
            let bytes
                = archive_path.fs_read().ok()?;

            let entry
                = zpm_formats::zip::find_entry_from_zip(&bytes, |name| *name == expected_name).ok()??;

            Some(entry.data.into_owned())
        },

        PackageData::Local {package_directory, ..} => {
            package_directory
                .with_join_str(name)
                .fs_read()
                .ok()
        },

        PackageData::Abstract | PackageData::MissingZip {..} => {
            None
        },
    }
}

#[cfg(test)]
mod tests {
    use zpm_primitives::Ident;

    use super::{npm_purl, purl};

    #[test]
    fn test_purls() {
        assert_eq!(npm_purl(&Ident::new("lodash"), "4.17.21").as_deref(), Some("pkg:npm/lodash@4.17.21"));
        assert_eq!(npm_purl(&Ident::new("@babel/core"), "7.0.0").as_deref(), Some("pkg:npm/%40babel/core@7.0.0"));
        assert_eq!(npm_purl(&Ident::new("JSONStream"), "1.3.5").as_deref(), Some("pkg:npm/jsonstream@1.3.5"));
        assert_eq!(npm_purl(&Ident::new("pkg"), "1.0.0-rc.1+build.5").as_deref(), Some("pkg:npm/pkg@1.0.0-rc.1%2Bbuild.5"));

        assert_eq!(purl("pypi", None, "requests", "2.31.0").as_deref(), Some("pkg:pypi/requests@2.31.0"));
        assert_eq!(purl("pypi", None, "Typing_Extensions", "4.0.0").as_deref(), Some("pkg:pypi/typing-extensions@4.0.0"));
        assert_eq!(purl("pypi", None, "torch", "2.1.0+cpu").as_deref(), Some("pkg:pypi/torch@2.1.0%2Bcpu"));

        assert_eq!(purl("cargo", None, "Inflector", "0.11.4+build").as_deref(), Some("pkg:cargo/Inflector@0.11.4%2Bbuild"));

        assert_eq!(purl("github", Some("Owner"), "Repo", "0123abcd").as_deref(), Some("pkg:github/owner/repo@0123abcd"));
    }
}
