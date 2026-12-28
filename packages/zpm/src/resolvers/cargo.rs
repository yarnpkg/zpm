//! Resolution of the `cargo:` ranges against the index of crates.io, or the
//! repository they name.
//!
//! What a crate depends on comes from its index entry: the dependencies
//! of all its targets and platforms, as `Cargo.lock` lists them, and its
//! build dependencies. Its development dependencies are left out; Cargo
//! only uses those of the crates of the workspace. The crates of a repository
//! only have their manifest to tell.
//!
//! On its own, a crate has none of its features. The Cargo islands are who
//! knows which ones are enabled, and what they add (cf
//! `CargoEcosystem::solved_resolution`).

use std::{cmp::Reverse, collections::{BTreeMap, BTreeSet}};

use zpm_primitives::{CargoGitReference, CargoGitSource, CargoRange, CargoRegistryReference, CargoRequirement, CargoShorthandReference, CargoVersion, Descriptor, Ident, Locator, Range, Reference};
use zpm_semver::RangeKind;
use zpm_utils::{FromFileString, Path, ToFileString};

use crate::{
    cargo::{
        index::{self, IndexClient, IndexEntry, IndexFile},
        manifest::CARGO_MANIFEST_NAME,
        repository,
        requirement::CrateVersion,
        summary::{CrateSummary, accepted_versions, declare_dependencies},
    },
    ecosystems::{DependencyScope, Ecosystem, cargo::{CargoEcosystem, CrateReference}},
    error::Error,
    install::{InstallContext, IntoResolutionResult, ResolutionResult},
    island::resolve_cargo_islands,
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

    if let Some(source) = &params.source {
        let accepted_versions
            = accepted_versions(&params.requirement, Some(source));

        let reference = repository_candidates(context, crate_name, source).await?.into_iter()
            .find(|reference| accepted_versions.contains(&CrateVersion::from(&reference.version)))
            .ok_or_else(|| Error::NoCandidatesFound(descriptor.range.clone()))?;

        // These references don't have the name of the crate
        let locator
            = Locator::new(crate_name.clone(), reference.clone().into());

        return build_resolution(context, locator, &CrateReference::Git(crate_name.clone(), reference), &BTreeSet::new()).await?
            .into_resolution_result(context);
    }

    let index_file
        = index::fetch_index_file(&index_client(context), crate_name.as_str(), None).await?;

    let matching_entries = candidate_entries(context, crate_name, &index_file).into_iter()
        .filter(|entry| params.requirement.matches(&entry.version))
        .collect::<Vec<_>>();

    // When Cargo can't use any of them, the error tells what's wrong with
    // the first one
    let entry
        = matching_entries.iter()
            .find(|entry| is_usable(entry))
            .or(matching_entries.first())
            .ok_or_else(|| Error::NoCandidatesFound(descriptor.range.clone()))?;

    let locator
        = descriptor.resolve_with(crate_reference(&descriptor.ident, crate_name, entry.version.clone()));

    describe_crate(locator, &entry.name, &entry.version, CrateSummary::from_index_entry(entry), &BTreeSet::new())?
        .into_resolution_result(context)
}

pub async fn resolve_locator(context: &InstallContext<'_>, locator: &Locator, reference: &CrateReference) -> Result<ResolutionResult, Error> {
    build_resolution(context, locator.clone(), reference, &BTreeSet::new()).await?
        .into_resolution_result(context)
}

/// What a crate of the registry or of a repository depends on, or the reason
/// why Cargo can't use it.
pub async fn find_summary(context: &InstallContext<'_>, reference: &CrateReference) -> Result<Result<CrateSummary, String>, Error> {
    match reference {
        CrateReference::Registry(params) => {
            let entry
                = find_entry(context, &params.ident, &params.version).await?;

            Ok(CrateSummary::from_index_entry(&entry))
        },

        CrateReference::Git(ident, params) => {
            let manifest
                = repository::read_manifest(context, ident, params).await?;

            let manifest_path
                = Path::new().with_join_str(CARGO_MANIFEST_NAME);

            let summary = CrateSummary::from_repository_manifest(&manifest_path, &manifest, &params.source).map(|mut summary| {
                summary.respell_git_sources(|source| context.ecosystems.cargo.git_sources.spell(source));
                summary
            });

            Ok(summary)
        },
    }
}

/// The versions a repository has of a crate, the highest first.
pub async fn repository_candidates(context: &InstallContext<'_>, crate_name: &Ident, source: &CargoGitSource) -> Result<Vec<CargoGitReference>, Error> {
    let git_sources
        = &context.ecosystems.cargo.git_sources;

    let commit
        = git_sources.commit(context, source).await?;
    let source
        = git_sources.spell(source);

    let checkout
        = repository::checkout(context, &source, &commit).await?;

    let mut references = checkout.find_crates(&source, crate_name)?.into_iter()
        .map(|krate| CargoGitReference {version: krate.version.clone(), source: source.clone(), commit: commit.clone()})
        .collect::<Vec<_>>();

    references.sort_by_cached_key(|reference| Reverse(reference.version.parse()));

    Ok(references)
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
///
/// The commands need it before running an install, so before the islands
/// know what they're resolved with.
pub async fn resolve_latest(context: &InstallContext<'_>, scope: &DependencyScope, crate_name: &Ident, range_kind: RangeKind) -> Result<CargoRequirement, Error> {
    let mut scope_context
        = context.clone();

    scope_context.ecosystems.cargo.rust_versions
        = scope_rust_versions(context, scope).await?;

    let index_file
        = index::fetch_index_file(&index_client(&scope_context), crate_name.as_str(), None).await?;

    let entries
        = candidate_entries(&scope_context, crate_name, &index_file);

    let entry = entries.iter()
        .find(|entry| !entry.version.is_prerelease() && is_usable(entry))
        .or_else(|| entries.iter().find(|entry| is_usable(entry)))
        .ok_or_else(|| Error::NoCandidatesFound(Range::Cargo(CargoRange {
            ident: Some(crate_name.clone()),
            requirement: CargoRequirement::any(),
            source: None,
            parameters: None,
        })))?;

    Ok(version_requirement(&entry.version, range_kind))
}

/// The versions of Rust of the crates of a scope: those of all its islands,
/// since the dependency has to suit each of them.
async fn scope_rust_versions(context: &InstallContext<'_>, scope: &DependencyScope) -> Result<Vec<(u64, u64, u64)>, Error> {
    let project
        = context.project
            .expect("The project is required for resolving crates");

    let island_inputs = context.cargo_island_inputs.get_or_try_init(|| async {
        let inputs = resolve_cargo_islands(project)?.iter()
            .map(|island| (island.id.clone(), CargoEcosystem::island_inputs(project, &context.ecosystems.cargo, island)))
            .collect::<BTreeMap<_, _>>();

        Ok::<_, Error>(inputs)
    }).await?;

    let rust_versions = scope.islands.iter()
        .filter_map(|island_id| island_inputs.get(island_id))
        .flat_map(|inputs| inputs.rust_versions.iter().copied())
        .collect::<BTreeSet<_>>();

    Ok(rust_versions.into_iter().collect())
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

/// The versions of a crate that can be picked, the preferred ones first:
/// those supporting the versions of Rust of the project, then the highest.
/// The yanked versions and those published too recently aren't part of them;
/// a lockfile that already has one can still keep it.
fn candidate_entries<'a>(context: &InstallContext<'_>, crate_name: &Ident, index_file: &'a IndexFile) -> Vec<&'a IndexEntry> {
    let cutoff = context.project
        .and_then(|project| index::get_publication_cutoff(&project.config, crate_name));

    let rust_versions
        = &context.ecosystems.cargo.rust_versions;

    let mut entries
        = index_file.entries.iter()
            .filter(|entry| !entry.yanked)
            .filter(|entry| match (cutoff, entry.published_at) {
                (Some(cutoff), Some(published_at)) => published_at <= cutoff,
                _ => true,
            })
            .map(|entry| (Reverse(entry.supported_rust_versions(rust_versions)), Reverse(entry.version.parse()), entry))
            .collect::<Vec<_>>();

    entries.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));

    entries.into_iter()
        .map(|(_, _, entry)| entry)
        .collect()
}

/// Whether Cargo accepts what the index tells of a version. The solver finds
/// it out by itself, as it only reads the versions it considers.
fn is_usable(entry: &IndexEntry) -> bool {
    CrateSummary::from_index_entry(entry).is_ok()
}

pub async fn candidate_versions(context: &InstallContext<'_>, crate_name: &Ident) -> Result<Vec<CargoVersion>, Error> {
    let index_file
        = index::fetch_index_file(&index_client(context), crate_name.as_str(), None).await?;

    let versions
        = candidate_entries(context, crate_name, &index_file).into_iter()
            .map(|entry| entry.version.clone())
            .collect();

    Ok(versions)
}

/// The package a version of a crate is with the given features.
pub async fn build_resolution(context: &InstallContext<'_>, locator: Locator, reference: &CrateReference, features: &BTreeSet<String>) -> Result<Resolution, Error> {
    let summary
        = find_summary(context, reference).await?;

    match reference {
        CrateReference::Registry(params) => describe_crate(locator, params.ident.as_str(), &params.version, summary, features),
        CrateReference::Git(ident, params) => describe_crate(locator, ident.as_str(), &params.version, summary, features),
    }
}

fn describe_crate(locator: Locator, name: &str, version: &CargoVersion, summary: Result<CrateSummary, String>, features: &BTreeSet<String>) -> Result<Resolution, Error> {
    let summary = summary
        .map_err(|reason| Error::InvalidResolution(format!("{}@{} can't be used: {}", name, version.to_file_string(), reason)))?;

    let mut resolution
        = Resolution::new_empty(locator, version.to_lossy_semver());

    resolution.dependencies
        = declare_dependencies(&summary.active_dependencies(features))?.into_iter()
            .map(|(descriptor, _)| (descriptor.ident.clone(), descriptor))
            .collect();

    Ok(resolution)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_version_requirement() {
        let requirement = |version: &str, range_kind: RangeKind|
            version_requirement(&CargoVersion::from_file_string(version).unwrap(), range_kind).to_file_string();

        assert_eq!(requirement("300.5.0+3.5.0", RangeKind::Caret), "^300.5.0");
        assert_eq!(requirement("1.2.3", RangeKind::Tilde), "~1.2.3");
        assert_eq!(requirement("2.0.0-beta.1", RangeKind::Exact), "=2.0.0-beta.1");
    }
}
