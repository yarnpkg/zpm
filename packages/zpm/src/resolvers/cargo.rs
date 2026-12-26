//! Resolution of the `cargo:` ranges against the index of crates.io.
//!
//! What a crate depends on comes from its index entry: the dependencies
//! of all its targets and platforms, as `Cargo.lock` lists them, and its
//! build dependencies. Its development dependencies are left out; Cargo
//! only uses those of the crates of the workspace.
//!
//! The features aren't solved yet: the optional dependencies, which only
//! the features enable, are left out as well, and each dependency keeps
//! the features it asks for in its range for when they are.

use std::collections::BTreeMap;

use zpm_primitives::{CargoRange, CargoRangeParameters, CargoRegistryReference, CargoRequirement, CargoShorthandReference, CargoVersion, Descriptor, Ident, Locator, Range, Reference};
use zpm_semver::RangeKind;
use zpm_utils::{FromFileString, ToFileString};

use crate::{
    cargo::index::{self, DependencyKind, IndexClient, IndexEntry},
    error::Error,
    install::{InstallContext, IntoResolutionResult, ResolutionResult},
    resolvers::Resolution,
};

pub fn index_client<'a>(context: &'a InstallContext<'_>) -> IndexClient<'a> {
    let project
        = context.project
            .expect("The project is required for resolving crates");

    IndexClient {
        http_client: &project.http_client,
        registry_url: index::normalize_registry_url(&project.config.settings.cargo_registry_server.value),
        global_folder: &project.config.settings.global_folder.value,
        refresh: context.refresh_lockfile,
        background_writes: context.background_writes.as_deref(),
    }
}

/// The reference of a version of a crate, for a dependency of the given
/// name.
fn crate_reference(dependency_ident: &Ident, crate_name: &Ident, version: CargoVersion) -> Reference {
    match dependency_ident == crate_name {
        true => CargoShorthandReference {version}.into(),
        false => CargoRegistryReference {ident: crate_name.clone(), version}.into(),
    }
}

pub async fn resolve_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor, params: &CargoRange) -> Result<ResolutionResult, Error> {
    let crate_name
        = params.ident.as_ref().unwrap_or(&descriptor.ident);

    let index_file
        = index::fetch_index_file(&index_client(context), crate_name.as_str(), None).await?;

    // Like Cargo, picks the highest version that isn't yanked
    let entry
        = index_file.entries.iter()
            .filter(|entry| !entry.yanked && params.requirement.matches(&entry.version))
            .max_by_key(|entry| entry.version.parse())
            .ok_or_else(|| Error::NoCandidatesFound(descriptor.range.clone()))?;

    let locator
        = descriptor.resolve_with(crate_reference(&descriptor.ident, crate_name, entry.version.clone()));

    build_resolution(locator, entry)?
        .into_resolution_result(context)
}

pub async fn resolve_locator(context: &InstallContext<'_>, locator: &Locator, params: &CargoRegistryReference) -> Result<ResolutionResult, Error> {
    let entry
        = find_entry(context, &params.ident, &params.version).await?;

    build_resolution(locator.clone(), &entry)?
        .into_resolution_result(context)
}

/// The index entry of a version of a crate. Yanked versions are still
/// found: a lockfile can keep using one.
pub async fn find_entry(context: &InstallContext<'_>, crate_name: &Ident, version: &CargoVersion) -> Result<IndexEntry, Error> {
    let index_file
        = index::fetch_index_file(&index_client(context), crate_name.as_str(), Some(version)).await?;

    index_file.version(version)
        .cloned()
        .ok_or_else(|| Error::CrateVersionNotFound(crate_name.to_file_string(), version.to_file_string()))
}

/// The requirement to declare for the latest version of a crate: the highest
/// one, leaving the prereleases out unless it doesn't have anything else.
pub async fn resolve_latest(context: &InstallContext<'_>, crate_name: &Ident, range_kind: RangeKind) -> Result<CargoRequirement, Error> {
    let versions
        = candidate_versions(context, crate_name).await?;

    let version = versions.iter()
        .find(|version| version.parse().pre.is_empty())
        .or(versions.first())
        .ok_or_else(|| Error::NoCandidatesFound(Range::Cargo(CargoRange {
            ident: Some(crate_name.clone()),
            requirement: CargoRequirement::any(),
            parameters: None,
        })))?;

    Ok(version_requirement(version, range_kind))
}

fn version_requirement(version: &CargoVersion, range_kind: RangeKind) -> CargoRequirement {
    let mut version
        = version.parse();

    // It can't be part of a requirement
    version.build = Default::default();

    let modifier = match range_kind {
        RangeKind::Caret => "^",
        RangeKind::Tilde => "~",
        RangeKind::Exact => "=",
    };

    CargoRequirement::from_file_string(&format!("{modifier}{version}"))
        .expect("Assertion failed: A version should make a valid requirement")
}

/// The versions of a crate the solver may pick, the highest first.
pub async fn candidate_versions(context: &InstallContext<'_>, crate_name: &Ident) -> Result<Vec<CargoVersion>, Error> {
    let index_file
        = index::fetch_index_file(&index_client(context), crate_name.as_str(), None).await?;

    let mut versions
        = index_file.entries.iter()
            .filter(|entry| !entry.yanked)
            .map(|entry| entry.version.clone())
            .collect::<Vec<_>>();

    versions.sort_by_cached_key(|version| std::cmp::Reverse(version.parse()));

    Ok(versions)
}

pub fn build_resolution(locator: Locator, entry: &IndexEntry) -> Result<Resolution, Error> {
    let version
        = entry.version.to_lossy_semver();

    let mut resolution
        = Resolution::new_empty(locator, version);

    resolution.dependencies
        = build_dependencies(entry)?;

    Ok(resolution)
}

/// The dependencies of a crate, keyed by the name the crate uses for them.
///
/// The index lists a dependency once per kind and platform it applies to.
/// Those asking for the same crate and versions are merged, along with
/// the features they enable. When they ask for different versions, the
/// first one wins (the normal dependencies first, then those applying to
/// all platforms): one dependency per name is all a resolution holds, and
/// Cargo may lock a version for each of them, which only the solver of
/// the Cargo islands will be able to tell.
pub fn build_dependencies(entry: &IndexEntry) -> Result<BTreeMap<Ident, Descriptor>, Error> {
    let mut dependencies
        = entry.dependencies.iter()
            .filter(|dependency| dependency.kind != DependencyKind::Dev && !dependency.optional)
            .collect::<Vec<_>>();

    dependencies.sort_by_key(|dependency| (dependency.kind, dependency.target.is_some()));

    let declared = dependencies.into_iter()
        .map(|dependency| {
            // crates.io refuses the crates depending on other registries
            if dependency.registry.as_deref().is_some_and(|registry| registry != index::CRATES_IO_GIT_INDEX) {
                return Err(Error::InvalidResolution(format!("{}@{} depends on a crate from another registry ({})", entry.name, entry.version.to_file_string(), dependency.registry.as_deref().unwrap())));
            }

            let requirement
                = CargoRequirement::from_file_string(&dependency.req)
                    .map_err(|err| Error::InvalidResolution(format!("{}@{}: {}", entry.name, entry.version.to_file_string(), err)))?;

            Ok(DeclaredDependency {
                name: &dependency.name,
                crate_name: dependency.crate_name(),
                requirement,
                features: &dependency.features,
                default_features: dependency.default_features,
            })
        });

    merge_dependencies(&format!("{}@{}", entry.name, entry.version.to_file_string()), declared)
}

/// A dependency on a crate of the registry, as declared by the crate
/// `merge_dependencies` is called for.
pub struct DeclaredDependency<'a> {
    pub name: &'a str,
    pub crate_name: &'a str,
    pub requirement: CargoRequirement,
    pub features: &'a [String],
    pub default_features: bool,
}

/// Makes a single dependency of those declared under the same name (cf
/// `build_dependencies`). They must come in order of precedence.
pub fn merge_dependencies<'a>(owner: &str, dependencies: impl Iterator<Item = Result<DeclaredDependency<'a>, Error>>) -> Result<BTreeMap<Ident, Descriptor>, Error> {
    let mut merged: BTreeMap<Ident, (&str, CargoRequirement, CargoRangeParameters)>
        = BTreeMap::new();

    for dependency in dependencies {
        let dependency
            = dependency?;

        let parameters
            = CargoRangeParameters::new(dependency.features, dependency.default_features)
                .map_err(|err| Error::InvalidResolution(format!("{}: {}", owner, err)))?
                .unwrap_or_default();

        match merged.get_mut(&Ident::new(dependency.name)) {
            Some((existing_crate_name, existing_requirement, existing_parameters)) => {
                if *existing_crate_name == dependency.crate_name && *existing_requirement == dependency.requirement {
                    *existing_parameters = existing_parameters.merge(&parameters);
                }
            },

            None => {
                merged.insert(Ident::new(dependency.name), (dependency.crate_name, dependency.requirement, parameters));
            },
        }
    }

    let dependencies = merged.into_iter()
        .map(|(ident, (crate_name, requirement, parameters))| {
            let range = Range::Cargo(CargoRange {
                ident: (crate_name != ident.as_str()).then(|| Ident::new(crate_name)),
                requirement,
                parameters: (!parameters.is_default()).then_some(parameters),
            });

            (ident.clone(), Descriptor::new(ident, range))
        })
        .collect();

    Ok(dependencies)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cargo::index::IndexFile;

    #[test]
    fn test_version_requirement() {
        let requirement = |version: &str, range_kind: RangeKind|
            version_requirement(&CargoVersion::from_file_string(version).unwrap(), range_kind).to_file_string();

        assert_eq!(requirement("300.5.0+3.5.0", RangeKind::Caret), "^300.5.0");
        assert_eq!(requirement("1.2.3", RangeKind::Tilde), "~1.2.3");
        assert_eq!(requirement("2.0.0-beta.1", RangeKind::Exact), "=2.0.0-beta.1");
    }

    #[test]
    fn test_build_dependencies() {
        let document = br#"{"name":"foo","vers":"1.0.0","cksum":"ab","features":{},"yanked":false,"deps":[
            {"name":"libc","req":"^0.2","features":["std"],"optional":false,"default_features":true,"target":"cfg(unix)","kind":"normal"},
            {"name":"libc","req":"^0.2","features":["extra_traits"],"optional":false,"default_features":false,"target":"cfg(windows)","kind":"normal"},
            {"name":"cc","req":"1.0","features":[],"optional":false,"default_features":true,"target":null,"kind":"build"},
            {"name":"serde","req":"^1","features":[],"optional":true,"default_features":true,"target":null,"kind":"normal"},
            {"name":"tokio-test","req":"^0.4","features":[],"optional":false,"default_features":true,"target":null,"kind":"dev"},
            {"name":"ssl","req":"^0.10","features":["vendored"],"optional":false,"default_features":true,"target":null,"kind":"normal","package":"openssl"},
            {"name":"rand","req":"^0.8","features":[],"optional":false,"default_features":true,"target":null,"kind":"build"},
            {"name":"rand","req":"^0.9","features":[],"optional":false,"default_features":true,"target":null,"kind":"normal"}
        ]}"#;

        // Index entries take a line each
        let index_file
            = IndexFile::parse(String::from_utf8_lossy(document).replace('\n', "").as_bytes());

        let dependencies
            = build_dependencies(&index_file.entries[0]).unwrap()
                .into_values()
                .map(|descriptor| descriptor.to_file_string())
                .collect::<Vec<_>>();

        assert_eq!(dependencies, vec![
            "cc@cargo:^1.0",
            "libc@cargo:^0.2#features=extra_traits,std",
            "rand@cargo:^0.9",
            "ssl@cargo:openssl@^0.10#features=vendored",
        ]);
    }
}
