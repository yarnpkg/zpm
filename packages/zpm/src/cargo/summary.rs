//! What a crate depends on, depending on the features it's used with.
//!
//! This follows what Cargo does when it makes a `Cargo.lock`, which isn't
//! what it builds: the features are those needed by any of the dependents,
//! platforms and kinds of dependencies, and `dep?/feature` brings `dep`
//! even when nothing else enables it.

use std::collections::{BTreeMap, BTreeSet};

use pubgrub::Ranges;
use zpm_primitives::{CargoGitSource, CargoRange, CargoRangeParameters, CargoRequirement, CargoVersion, Descriptor, Ident, Range, WorkspaceIdentRange};
use zpm_utils::{FromFileString, Path, ToFileString};

use crate::{
    cargo::{
        index::{CRATES_IO_GIT_INDEX, DependencyKind, IndexEntry},
        manifest::{CargoDependency, CargoDependencyKind, CargoDependencySource, CargoMember, read_standalone_crate},
        requirement::{CrateVersion, RequirementSet},
    },
    ecosystems::Requirement,
    error::Error,
    island_types::{IslandSlot, IslandVersionSet},
};

/// The feature the dependencies enable unless they say otherwise. Unlike
/// the other ones, asking for it when a crate doesn't have it is fine.
const DEFAULT_FEATURE: &str = "default";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CrateSource {
    /// A version of a crate of crates.io.
    Registry {
        crate_name: String,
        requirement: CargoRequirement,
    },

    /// The version of a crate that a git repository has.
    Git {
        crate_name: String,
        source: CargoGitSource,
        requirement: CargoRequirement,
    },

    /// A crate of the island, by the name of its workspace.
    Workspace(Ident),
}

impl CrateSource {
    /// The name of the crate, for those that aren't of the project.
    fn crate_name(&self) -> Option<&str> {
        match self {
            CrateSource::Registry {crate_name, ..} | CrateSource::Git {crate_name, ..} => Some(crate_name),
            CrateSource::Workspace(_) => None,
        }
    }
}

/// The versions a requirement accepts. The dependencies on the crates of a
/// repository usually don't have any, which even accepts the prereleases.
pub fn accepted_versions(requirement: &CargoRequirement, source: Option<&CargoGitSource>) -> Ranges<CrateVersion> {
    if source.is_some() && requirement == &CargoRequirement::any() {
        return Ranges::full();
    }

    RequirementSet::new(requirement).versions
}

/// The slot of the crates of a repository, which has a single commit within
/// an island. The other slots are lines of versions.
pub fn source_slot(source: &CargoGitSource) -> IslandSlot {
    IslandSlot(source.to_file_string())
}

/// The repository a slot is for, if any.
pub fn slot_source(slot: &IslandSlot) -> Option<CargoGitSource> {
    slot.0.starts_with("git=")
        .then(|| CargoGitSource::from_file_string(&slot.0).expect("Assertion failed: The slot should have been made from a valid source"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrateDependency {
    /// The name the crate refers to the dependency by.
    pub name: String,

    pub source: CrateSource,
    pub kind: DependencyKind,

    /// Whether it's restricted to some platforms.
    pub has_target: bool,

    pub optional: bool,
    pub default_features: bool,
    pub features: Vec<String>,
}

/// What enabling a feature does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum FeatureEffect {
    /// Enables another feature of the crate.
    Feature(String),

    /// Enables an optional dependency (`dep:name`).
    Dependency(String),

    /// Enables a feature of a dependency (`name/feature`), along with the
    /// dependency itself. Weak ones (`name?/feature`) don't enable the
    /// feature of the crate named after the dependency.
    DependencyFeature {
        name: String,
        feature: String,
        is_weak: bool,
    },
}

impl FeatureEffect {
    fn parse(source: &str) -> Self {
        if let Some(name) = source.strip_prefix("dep:") {
            return FeatureEffect::Dependency(name.to_string());
        }

        let Some((name, feature)) = source.split_once('/') else {
            return FeatureEffect::Feature(source.to_string());
        };

        FeatureEffect::DependencyFeature {
            name: name.strip_suffix('?').unwrap_or(name).to_string(),
            feature: feature.to_string(),
            is_weak: name.ends_with('?'),
        }
    }
}

/// A dependency that the enabled features of a crate make it have, with the
/// features they enable in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveDependency {
    pub name: String,
    pub source: CrateSource,
    pub features: BTreeSet<String>,
    pub default_features: bool,
}

impl ActiveDependency {
    /// What the crate asks the solver for.
    fn requirement(&self) -> Requirement {
        let (crate_name, requirement, versions, slot) = match &self.source {
            CrateSource::Registry {crate_name, requirement} => {
                let set
                    = RequirementSet::new(requirement);

                (crate_name, requirement, set.versions, set.line.map(IslandSlot))
            },

            CrateSource::Git {crate_name, source, requirement} => {
                (crate_name, requirement, accepted_versions(requirement, Some(source)), Some(source_slot(source)))
            },

            // The crates of the project already have all their features
            CrateSource::Workspace(ident) => return Requirement::Workspace(ident.clone()),
        };

        let mut features
            = self.features.clone();

        if self.default_features {
            features.insert(DEFAULT_FEATURE.to_string());
        }

        Requirement::Package {
            ident: Ident::new(crate_name),
            range: requirement.to_file_string(),
            versions: IslandVersionSet::Cargo(versions),
            slot,
            features,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CrateSummary {
    dependencies: Vec<CrateDependency>,
    features: BTreeMap<String, Vec<FeatureEffect>>,

    /// The native library the crate links to, which no other crate of the
    /// same graph can link to as well.
    links: Option<String>,
}

impl CrateSummary {
    /// Fails for the features Cargo rejects, which it doesn't consider the
    /// versions having any of.
    pub fn new(dependencies: Vec<CrateDependency>, features: &BTreeMap<String, Vec<String>>, links: Option<String>) -> Result<Self, String> {
        let mut effects = features.iter()
            .map(|(feature, effects)| (feature.clone(), effects.iter().map(|effect| FeatureEffect::parse(effect)).collect::<Vec<_>>()))
            .collect::<BTreeMap<_, _>>();

        // The optional dependencies have a feature of their own, unless
        // the crate says when to enable them
        let explicit_dependencies = effects.values().flatten()
            .filter_map(|effect| match effect {
                FeatureEffect::Dependency(name) => Some(name.clone()),
                _ => None,
            })
            .collect::<BTreeSet<_>>();

        for dependency in dependencies.iter().filter(|dependency| dependency.optional) {
            if !explicit_dependencies.contains(&dependency.name) {
                effects.entry(dependency.name.clone())
                    .or_insert_with(|| vec![FeatureEffect::Dependency(dependency.name.clone())]);
            }
        }

        for (feature, feature_effects) in &effects {
            for effect in feature_effects {
                let is_valid = match effect {
                    FeatureEffect::Feature(name) => effects.contains_key(name),
                    FeatureEffect::Dependency(name) => dependencies.iter().any(|dependency| dependency.optional && &dependency.name == name),
                    FeatureEffect::DependencyFeature {name, ..} => dependencies.iter().any(|dependency| &dependency.name == name),
                };

                if !is_valid {
                    return Err(format!("its feature `{}` includes something that is neither one of its features nor one of its dependencies", feature));
                }
            }
        }

        Ok(CrateSummary {
            dependencies,
            features: effects,
            links,
        })
    }

    pub fn from_index_entry(entry: &IndexEntry) -> Result<Self, String> {
        let mut dependencies
            = Vec::new();

        for dependency in &entry.dependencies {
            // crates.io refuses the crates depending on other registries
            if dependency.registry.as_deref().is_some_and(|registry| registry != CRATES_IO_GIT_INDEX) {
                return Err(format!("it depends on a crate from another registry ({})", dependency.registry.as_deref().unwrap()));
            }

            let requirement
                = CargoRequirement::from_file_string(&dependency.req)
                    .map_err(|err| err.to_string())?;

            dependencies.push(CrateDependency {
                name: dependency.name.clone(),
                source: CrateSource::Registry {crate_name: dependency.crate_name().to_string(), requirement},
                kind: dependency.kind,
                has_target: dependency.target.is_some(),
                optional: dependency.optional,
                default_features: dependency.default_features,
                features: dependency.features.clone(),
            });
        }

        Ok(CrateSummary::new(dependencies, &entry.features, entry.links.clone())?
            .without_dev_dependencies())
    }

    /// What a crate of a git repository depends on, from its manifest. The
    /// crates it names by their path come from the same repository.
    pub fn from_repository_manifest(manifest_path: &Path, manifest: &str, source: &CargoGitSource) -> Result<Self, String> {
        let member
            = read_standalone_crate(manifest_path, manifest)
                .map_err(|err| err.to_string())?;

        let dependencies = convert_dependencies(&member, |dependency, _, requirement| Ok(CrateSource::Git {
            crate_name: dependency.crate_name().to_string(),
            source: source.clone(),
            requirement: requirement.cloned().unwrap_or_default(),
        }))?;

        Ok(CrateSummary::new(dependencies, &member.features, member.package.links.clone())?
            .without_dev_dependencies())
    }

    /// Cargo only looks at the development dependencies of the crates of the
    /// workspace, but the features of the others may still name them.
    fn without_dev_dependencies(mut self) -> Self {
        self.dependencies.retain(|dependency| dependency.kind != DependencyKind::Dev);
        self
    }

    /// The repositories the crate directly depends on.
    pub fn git_sources(&self) -> impl Iterator<Item = &CargoGitSource> {
        self.dependencies.iter().filter_map(|dependency| match &dependency.source {
            CrateSource::Git {source, ..} => Some(source),
            _ => None,
        })
    }

    /// Writes the repositories the way the given function does (cf
    /// `IslandGitSources`).
    pub fn respell_git_sources(&mut self, spell: impl Fn(&CargoGitSource) -> CargoGitSource) {
        for dependency in &mut self.dependencies {
            if let CrateSource::Git {source, ..} = &mut dependency.source {
                *source = spell(source);
            }
        }
    }

    /// Whether only development dependencies come from there.
    pub fn is_dev_source(&self, source: &CrateSource) -> bool {
        self.dependencies.iter()
            .filter(|dependency| &dependency.source == source)
            .all(|dependency| dependency.kind == DependencyKind::Dev)
    }

    pub fn all_features(&self) -> BTreeSet<String> {
        self.features.keys().cloned().collect()
    }

    pub fn links(&self) -> Option<&str> {
        self.links.as_deref()
    }

    /// The features enabled by the given ones, themselves included.
    fn close_features(&self, features: &BTreeSet<String>) -> BTreeSet<String> {
        let mut enabled
            = BTreeSet::new();

        let mut queue
            = features.iter().map(|feature| feature.as_str()).collect::<Vec<_>>();

        while let Some(feature) = queue.pop() {
            let Some(effects) = self.features.get(feature) else {
                continue;
            };

            if enabled.insert(feature.to_string()) {
                queue.extend(effects.iter().filter_map(|effect| self.enabled_feature(effect)));
            }
        }

        enabled
    }

    /// The feature of the crate itself that an effect enables.
    fn enabled_feature<'a>(&self, effect: &'a FeatureEffect) -> Option<&'a str> {
        match effect {
            FeatureEffect::Feature(feature) => Some(feature),

            FeatureEffect::DependencyFeature {name, is_weak: false, ..} => {
                let is_optional
                    = self.dependencies.iter().any(|dependency| dependency.optional && &dependency.name == name);

                (is_optional && self.features.contains_key(name)).then_some(name)
            },

            _ => None,
        }
    }

    /// The dependencies some effects bring or add features to.
    fn affected_dependencies<'a>(effects: impl Iterator<Item = &'a FeatureEffect>) -> BTreeMap<&'a str, BTreeSet<String>> {
        let mut affected: BTreeMap<&str, BTreeSet<String>>
            = BTreeMap::new();

        for effect in effects {
            match effect {
                FeatureEffect::Feature(_) => {},

                FeatureEffect::Dependency(name) => {
                    affected.entry(name).or_default();
                },

                FeatureEffect::DependencyFeature {name, feature, ..} => {
                    affected.entry(name).or_default().insert(feature.clone());
                },
            }
        }

        affected
    }

    fn activate(dependency: &CrateDependency, features: Option<&BTreeSet<String>>) -> ActiveDependency {
        ActiveDependency {
            name: dependency.name.clone(),
            source: dependency.source.clone(),
            features: dependency.features.iter().chain(features.into_iter().flatten()).cloned().collect(),
            default_features: dependency.default_features,
        }
    }

    /// Everything the crate depends on once the given features are enabled.
    /// The dependencies come once per name and source: `Cargo.lock` doesn't
    /// tell the platforms and the kinds of dependencies apart.
    pub fn active_dependencies(&self, features: &BTreeSet<String>) -> Vec<ActiveDependency> {
        let features
            = self.close_features(features);

        let affected
            = Self::affected_dependencies(features.iter().flat_map(|feature| &self.features[feature]));

        let mut dependencies = self.dependencies.iter()
            .filter(|dependency| !dependency.optional || affected.contains_key(dependency.name.as_str()))
            .collect::<Vec<_>>();

        dependencies.sort_by_key(|dependency| (dependency.kind, dependency.has_target));

        let mut active: Vec<ActiveDependency>
            = Vec::new();

        for dependency in dependencies {
            let dependency
                = Self::activate(dependency, affected.get(dependency.name.as_str()));

            match active.iter_mut().find(|existing| existing.name == dependency.name && existing.source == dependency.source) {
                Some(existing) => {
                    existing.features.extend(dependency.features);
                    existing.default_features |= dependency.default_features;
                },

                None => {
                    active.push(dependency);
                },
            }
        }

        active
    }

    /// What the crate asks the solver for when all the given features are
    /// enabled at once.
    pub fn requirements(&self, features: &BTreeSet<String>) -> Vec<Requirement> {
        self.active_dependencies(features).iter()
            .map(|dependency| dependency.requirement())
            .chain(self.links.as_ref().map(|links| Requirement::Exclusive(format!("links = \"{}\"", links))))
            .collect()
    }

    /// What one of the features of the crate asks for on top of what the
    /// crate does without any. None if the crate doesn't have it.
    pub fn feature_requirements(&self, feature: &str) -> Option<Vec<Requirement>> {
        let Some(effects) = self.features.get(feature) else {
            return (feature == DEFAULT_FEATURE).then(Vec::new);
        };

        let mut requirements = effects.iter()
            .filter_map(|effect| self.enabled_feature(effect))
            .filter(|enabled_feature| *enabled_feature != feature)
            .map(|enabled_feature| Requirement::OwnFeature(enabled_feature.to_string()))
            .collect::<Vec<_>>();

        let affected
            = Self::affected_dependencies(effects.iter());

        for dependency in &self.dependencies {
            if let Some(features) = affected.get(dependency.name.as_str()) {
                requirements.push(Self::activate(dependency, Some(features)).requirement());
            }
        }

        Some(requirements)
    }
}

/// The dependencies a manifest declares, or why Yarn can't install them. The
/// crates given by their path are for the caller to find.
pub fn convert_dependencies(member: &CargoMember, find_path_source: impl Fn(&CargoDependency, &Path, Option<&CargoRequirement>) -> Result<CrateSource, String>) -> Result<Vec<CrateDependency>, String> {
    let mut dependencies
        = Vec::new();

    for dependency in &member.dependencies {
        let source = match &dependency.source {
            CargoDependencySource::Path {path, requirement} => {
                find_path_source(dependency, path, requirement.as_ref())?
            },

            CargoDependencySource::Git {source, requirement} => CrateSource::Git {
                crate_name: dependency.crate_name().to_string(),
                source: source.clone(),
                requirement: requirement.clone().unwrap_or_default(),
            },

            CargoDependencySource::Registry {registry: Some(registry), ..} => {
                return Err(format!("{} comes from the {} registry; only crates.io is supported yet", dependency.name, registry));
            },

            CargoDependencySource::Registry {requirement, ..} => CrateSource::Registry {
                crate_name: dependency.crate_name().to_string(),
                requirement: requirement.clone(),
            },
        };

        dependencies.push(CrateDependency {
            name: dependency.name.clone(),
            source,
            kind: match dependency.kind {
                CargoDependencyKind::Normal => DependencyKind::Normal,
                CargoDependencyKind::Build => DependencyKind::Build,
                CargoDependencyKind::Dev => DependencyKind::Dev,
            },
            has_target: dependency.target.is_some(),
            optional: dependency.optional,
            default_features: dependency.default_features,
            features: dependency.features.clone(),
        });
    }

    Ok(dependencies)
}

/// The dependencies of a crate the way the lockfile stores them, along with
/// the declarations each of them comes from.
///
/// A crate can depend on a crate several times under the same name (for
/// different platforms, or for its build script). Cargo has a single version
/// of a compatibility line of each crate, so the declarations on the same
/// line make a single dependency, which accepts what they all accept. The
/// others get a name of their own (cf `name_dependencies`).
pub fn declare_dependencies(dependencies: &[ActiveDependency]) -> Result<Vec<(Descriptor, Vec<CrateSource>)>, Error> {
    let dependencies
        = merge_lines(dependencies);

    let names
        = name_dependencies(&dependencies);

    let mut declared
        = Vec::new();

    for ((dependency, sources), name) in dependencies.into_iter().zip(names) {
        let (crate_name, requirement, source) = match &dependency.source {
            CrateSource::Registry {crate_name, requirement} => (crate_name, requirement, None),
            CrateSource::Git {crate_name, source, requirement} => (crate_name, requirement, Some(source.clone())),

            CrateSource::Workspace(ident) => {
                declared.push((Descriptor::new(ident.clone(), WorkspaceIdentRange {ident: ident.clone()}.into()), sources));
                continue;
            },
        };

        let parameters
            = CargoRangeParameters::new(&dependency.features, dependency.default_features)
                .map_err(|err| Error::InvalidResolution(format!("{}: {}", crate_name, err)))?;

        let range = Range::Cargo(CargoRange {
            ident: (crate_name != &name).then(|| Ident::new(crate_name)),
            requirement: requirement.clone(),
            source,
            parameters,
        });

        declared.push((Descriptor::new(Ident::new(&name), range), sources));
    }

    Ok(declared)
}

/// The names the lockfile gives to the dependencies of a crate. It has a
/// single dependency per name, whereas Cargo lets several crates, or several
/// lines of one, share theirs: `serde` can be `serde_core` for the builds,
/// and `serde` itself for a platform that doesn't exist.
///
/// A shared name goes to the crate that really has it, if any. The other ones
/// get the name of their crate, along with the line they're on if needed
/// (`rand-0.8`, or `rand-git` for a repository). Nothing but the lockfile and the commands see those names.
fn name_dependencies(dependencies: &[(ActiveDependency, Vec<CrateSource>)]) -> Vec<String> {
    let mut names
        = vec![None; dependencies.len()];
    let mut taken_names
        = BTreeSet::new();

    // The crates of the project are known by their workspace
    for (name, (dependency, _)) in names.iter_mut().zip(dependencies) {
        if let CrateSource::Workspace(ident) = &dependency.source {
            taken_names.insert(ident.as_str().to_string());
            *name = Some(ident.as_str().to_string());
        }
    }

    for only_own_names in [true, false] {
        for (name, (dependency, _)) in names.iter_mut().zip(dependencies) {
            let has_own_name
                = dependency.source.crate_name() == Some(&dependency.name);

            if name.is_none() && (has_own_name || !only_own_names) && taken_names.insert(dependency.name.clone()) {
                *name = Some(dependency.name.clone());
            }
        }
    }

    names.into_iter().zip(dependencies)
        .map(|(name, (dependency, _))| name.unwrap_or_else(|| {
            let crate_name = dependency.source.crate_name()
                .expect("Assertion failed: The crates of the project already have their name");

            let line = match &dependency.source {
                CrateSource::Registry {requirement, ..} => RequirementSet::new(requirement).line,
                _ => Some("git".to_string()),
            };

            let line_name
                = format!("{}-{}", crate_name, line.as_deref().unwrap_or("any"));

            let name = [crate_name.to_string(), line_name.clone()].into_iter()
                .chain((2..).map(|index| format!("{}-{}", line_name, index)))
                .find(|name| !taken_names.contains(name))
                .expect("Assertion failed: There should always be a free name");

            taken_names.insert(name.clone());
            name
        }))
        .collect()
}

/// Merges the dependencies on the same compatibility line of a crate under
/// the same name, or on the one of a repository, along with the declarations they come from.
fn merge_lines(dependencies: &[ActiveDependency]) -> Vec<(ActiveDependency, Vec<CrateSource>)> {
    let mut merged: Vec<(ActiveDependency, Vec<CrateSource>)>
        = Vec::new();

    for dependency in dependencies {
        let existing = merged.iter_mut().find(|(existing, _)| {
            match (&existing.source, &dependency.source) {
                (CrateSource::Registry {crate_name: existing_crate, requirement: existing_requirement}, CrateSource::Registry {crate_name, requirement}) => {
                    existing.name == dependency.name
                        && existing_crate == crate_name
                        && RequirementSet::new(existing_requirement).line.is_some_and(|line| RequirementSet::new(requirement).line.as_ref() == Some(&line))
                },

                (CrateSource::Git {crate_name: existing_crate, source: existing_source, ..}, CrateSource::Git {crate_name, source, ..}) => {
                    existing.name == dependency.name && existing_crate == crate_name && existing_source == source
                },

                _ => false,
            }
        });

        let Some((existing, sources)) = existing else {
            merged.push((dependency.clone(), vec![dependency.source.clone()]));
            continue;
        };

        match (&mut existing.source, &dependency.source) {
            (CrateSource::Registry {requirement: existing_requirement, ..}, CrateSource::Registry {requirement, ..}) |
            (CrateSource::Git {requirement: existing_requirement, ..}, CrateSource::Git {requirement, ..}) => {
                *existing_requirement = existing_requirement.intersect(requirement);
            },

            _ => {},
        }

        existing.features.extend(dependency.features.iter().cloned());
        existing.default_features |= dependency.default_features;

        sources.push(dependency.source.clone());
    }

    merged
}

/// The version standing for all those of a compatibility line.
pub fn line_version(line: &str) -> CargoVersion {
    let mut numbers = line.split('.')
        .map(|number| number.parse::<u64>().expect("Assertion failed: A compatibility line should be made of numbers"));

    let mut next_number
        = || numbers.next().unwrap_or(0);

    semver::Version::new(next_number(), next_number(), next_number()).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cargo::index::IndexFile;

    fn summary(document: &str) -> CrateSummary {
        try_summary(document).unwrap()
    }

    fn try_summary(document: &str) -> Result<CrateSummary, String> {
        // Index entries take a line each
        let index_file
            = IndexFile::parse(document.replace('\n', "").as_bytes());

        CrateSummary::from_index_entry(&index_file.entries[0])
    }

    fn declare(summary: &CrateSummary, features: &[&str]) -> Vec<String> {
        let features
            = features.iter().map(|feature| feature.to_string()).collect();

        declare_dependencies(&summary.active_dependencies(&features)).unwrap().into_iter()
            .map(|(descriptor, _)| descriptor.to_file_string())
            .collect()
    }

    fn requirements(summary: &CrateSummary, feature: &str) -> Option<Vec<String>> {
        let requirements = summary.feature_requirements(feature)?.into_iter()
            .map(|requirement| match requirement {
                Requirement::Package {ident, range, features, ..} => format!("{}@{}[{}]", ident.as_str(), range, features.into_iter().collect::<Vec<_>>().join(",")),
                Requirement::Workspace(ident) => format!("workspace {}", ident.as_str()),
                Requirement::OwnFeature(feature) => format!("feature {}", feature),
                Requirement::Exclusive(name) => format!("exclusive {}", name),
            })
            .collect();

        Some(requirements)
    }

    #[test]
    fn it_should_merge_what_the_lockfile_does_not_tell_apart() {
        let summary = summary(r#"{"name":"foo","vers":"1.0.0","cksum":"ab","features":{},"yanked":false,"deps":[
            {"name":"libc","req":"^0.2","features":["std"],"optional":false,"default_features":true,"target":"cfg(unix)","kind":"normal"},
            {"name":"libc","req":"^0.2","features":["extra_traits"],"optional":false,"default_features":false,"target":"cfg(windows)","kind":"normal"},
            {"name":"cc","req":"1.0","features":[],"optional":false,"default_features":true,"target":null,"kind":"build"},
            {"name":"serde","req":"^1","features":[],"optional":true,"default_features":true,"target":null,"kind":"normal"},
            {"name":"tokio-test","req":"^0.4","features":[],"optional":false,"default_features":true,"target":null,"kind":"dev"},
            {"name":"ssl","req":"^0.10","features":["vendored"],"optional":false,"default_features":true,"target":null,"kind":"normal","package":"openssl"},
            {"name":"rand","req":"^0.8","features":[],"optional":false,"default_features":true,"target":null,"kind":"normal"},
            {"name":"rand","req":"=0.8.5","features":["small_rng"],"optional":false,"default_features":true,"target":null,"kind":"build"}
        ]}"#);

        // Cargo has a single version of a line, which accepts both
        assert_eq!(declare(&summary, &[]), vec![
            "ssl@cargo:openssl@^0.10#features=vendored",
            "rand@cargo:^0.8, =0.8.5#features=small_rng",
            "libc@cargo:^0.2#features=extra_traits,std",
            "cc@cargo:^1.0",
        ]);
    }

    #[test]
    fn it_should_name_the_dependencies_sharing_a_name() {
        // Several lines of a crate
        let ahash = summary(r#"{"name":"foo","vers":"1.0.0","cksum":"ab","features":{},"yanked":false,"deps":[
            {"name":"rand","req":">=0.8, <0.10","features":[],"optional":false,"default_features":true,"target":null,"kind":"normal"},
            {"name":"rand","req":"^0.9","features":["small_rng"],"optional":false,"default_features":true,"target":"cfg(windows)","kind":"normal"},
            {"name":"rand","req":"^0.7","features":[],"optional":false,"default_features":true,"target":null,"kind":"build"},
            {"name":"rand","req":">=0.6","features":[],"optional":false,"default_features":true,"target":null,"kind":"build"},
            {"name":"rand-0.7","req":"^1","features":[],"optional":false,"default_features":true,"target":null,"kind":"build"}
        ]}"#);

        assert_eq!(declare(&ahash, &[]), vec![
            "rand@cargo:>=0.8, <0.10",
            "rand-0.9@cargo:rand@^0.9#features=small_rng",
            "rand-0.7-2@cargo:rand@^0.7",
            "rand-any@cargo:rand@>=0.6",
            "rand-0.7@cargo:^1",
        ]);

        // Several crates, as `semver` has
        let semver = summary(r#"{"name":"foo","vers":"1.0.0","cksum":"ab","features":{},"yanked":false,"deps":[
            {"name":"serde","req":"^1","features":[],"optional":false,"default_features":true,"target":null,"kind":"normal","package":"serde_core"},
            {"name":"serde","req":"^1","features":[],"optional":false,"default_features":true,"target":"cfg(any())","kind":"normal"}
        ]}"#);

        assert_eq!(declare(&semver, &[]), vec!["serde_core@cargo:^1", "serde@cargo:^1"]);
    }

    const FEATURES: &str = r#"{"name":"foo","vers":"1.0.0","cksum":"ab","yanked":false,"features":{
            "default":["std"],
            "std":["alloc","serde?/std"],
            "alloc":[],
            "json":["dep:serde_json","serde"],
            "strong":["log/std"],
            "net":["hyper/client"]
        },"deps":[
            {"name":"serde","req":"^1","features":["derive"],"optional":true,"default_features":false,"target":null,"kind":"normal"},
            {"name":"serde_json","req":"^1","features":[],"optional":true,"default_features":true,"target":null,"kind":"normal"},
            {"name":"log","req":"^0.4","features":[],"optional":true,"default_features":true,"target":null,"kind":"normal"},
            {"name":"hyper","req":"^1","features":[],"optional":false,"default_features":true,"target":null,"kind":"normal"}
        ]}"#;

    #[test]
    fn it_should_only_have_the_optional_dependencies_that_the_features_enable() {
        let summary
            = summary(FEATURES);

        assert_eq!(declare(&summary, &[]), vec!["hyper@cargo:^1"]);
        assert_eq!(declare(&summary, &["net"]), vec!["hyper@cargo:^1#features=client"]);
        assert_eq!(declare(&summary, &["json"]), vec!["serde@cargo:^1#features=derive&default-features=false", "serde_json@cargo:^1", "hyper@cargo:^1"]);
        assert_eq!(declare(&summary, &["strong"]), vec!["log@cargo:^0.4#features=std", "hyper@cargo:^1"]);

        // The weak features don't enable the dependency for the builds, but
        // it's in the lockfile
        assert_eq!(declare(&summary, &["default"]), vec!["serde@cargo:^1#features=derive,std&default-features=false", "hyper@cargo:^1"]);
    }

    #[test]
    fn it_should_ask_for_what_the_features_enable() {
        let summary
            = summary(FEATURES);

        assert_eq!(requirements(&summary, "default").unwrap(), vec!["feature std"]);
        assert_eq!(requirements(&summary, "std").unwrap(), vec!["feature alloc", "serde@^1[derive,std]"]);
        assert_eq!(requirements(&summary, "json").unwrap(), vec!["feature serde", "serde_json@^1[default]"]);
        assert_eq!(requirements(&summary, "strong").unwrap(), vec!["feature log", "log@^0.4[default,std]"]);

        // Those named after an optional dependency only exist when the
        // crate doesn't use `dep:` for it
        assert_eq!(requirements(&summary, "serde").unwrap(), vec!["serde@^1[derive]"]);
        assert_eq!(requirements(&summary, "serde_json"), None);

        assert_eq!(requirements(&summary, "missing"), None);
    }

    /// The packages some requirements ask for, by name and range, with the
    /// features they want.
    fn required_packages(requirements: impl IntoIterator<Item = Requirement>, packages: &mut BTreeMap<(String, String), BTreeSet<String>>) {
        for requirement in requirements {
            if let Requirement::Package {ident, range, features, ..} = requirement {
                packages.entry((ident.to_file_string(), range))
                    .or_default()
                    .extend(features);
            }
        }
    }

    #[test]
    fn it_should_require_the_same_feature_by_feature_as_all_at_once() {
        let summary
            = summary(FEATURES);

        for features in [&[][..], &["default"], &["json"], &["strong", "net"], &["std", "json"]] {
            // What the solver asks for: the crate, then each of its
            // features, and those they enable
            let mut solved
                = BTreeMap::new();

            required_packages(summary.requirements(&BTreeSet::new()), &mut solved);

            let mut queue
                = features.iter().map(|feature| feature.to_string()).collect::<Vec<_>>();
            let mut enabled
                = BTreeSet::new();

            while let Some(feature) = queue.pop() {
                if !enabled.insert(feature.clone()) {
                    continue;
                }

                for requirement in summary.feature_requirements(&feature).unwrap() {
                    match requirement {
                        Requirement::OwnFeature(feature) => queue.push(feature),
                        requirement => required_packages([requirement], &mut solved),
                    }
                }
            }

            // What the solution is then converted with (cf `CargoEcosystem::solved_resolution`)
            let mut converted
                = BTreeMap::new();

            required_packages(summary.requirements(&features.iter().map(|feature| feature.to_string()).collect()), &mut converted);

            assert_eq!(solved, converted, "with the features {:?}", features);
        }
    }

    #[test]
    fn it_should_accept_the_crates_without_default_features() {
        let summary
            = summary(r#"{"name":"foo","vers":"1.0.0","cksum":"ab","yanked":false,"features":{},"links":"z","deps":[]}"#);

        assert_eq!(requirements(&summary, "default").unwrap(), Vec::<String>::new());
        assert_eq!(summary.requirements(&BTreeSet::new()).len(), 1);
    }

    #[test]
    fn it_should_refuse_the_features_that_do_not_exist() {
        assert!(try_summary(r#"{"name":"foo","vers":"1.0.0","cksum":"ab","yanked":false,"features":{"a":["b"]},"deps":[]}"#).is_err());
        assert!(try_summary(r#"{"name":"foo","vers":"1.0.0","cksum":"ab","yanked":false,"features":{"a":["dep:b"]},"deps":[]}"#).is_err());
    }

    #[test]
    fn it_should_give_each_line_a_version() {
        for (line, version) in [("1", "1.0.0"), ("0.3", "0.3.0"), ("0.0.5", "0.0.5"), ("0.0.0", "0.0.0")] {
            assert_eq!(line_version(line).to_file_string(), version);
            assert_eq!(line_version(line).compatibility_line(), line);
        }
    }
}
