//! What a crate depends on, depending on the features it's used with.
//!
//! This follows what Cargo does when it makes a `Cargo.lock`, which isn't
//! what it builds: the features are those needed by any of the dependents,
//! platforms and kinds of dependencies, and `dep?/feature` brings `dep`
//! even when nothing else enables it.

use std::collections::{BTreeMap, BTreeSet};

use zpm_primitives::{CargoRange, CargoRangeParameters, CargoRequirement, CargoVersion, Descriptor, EcosystemName, Ident, Locator, PortalRange, PortalReference, QualifiedRange, QualifiedReference, Range, WorkspaceIdentRange};
use zpm_utils::{FromFileString, Path, ToFileString, ToHumanString};

use crate::{
    cargo::{
        index::{CRATES_IO_GIT_INDEX, DependencyKind, IndexEntry},
        requirement::RequirementSet,
    },
    ecosystems::Requirement,
    error::Error,
    island_types::{IslandSlot, IslandVersion, IslandVersionSet},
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

    /// A crate of the island, by the name of its workspace.
    Workspace(Ident),

    /// A crate that a crate of the island reaches through `path =` without
    /// it being a member, which Cargo reads in place (cf `path_crate_locator`).
    Path {
        ident: Ident,
        path: Path,
    },
}

/// The package of a crate reached through `path =`, by its folder relative
/// to the project root. It isn't bound to its dependent: the crates reaching
/// the same folder share it, as they share it in `Cargo.lock`.
pub fn path_crate_locator(ident: &Ident, path: &Path) -> Locator {
    Locator::new(ident.clone(), QualifiedReference {
        ecosystem: EcosystemName::Cargo,
        inner: Box::new(PortalReference {path: path.to_file_string(), hash: None}.into()),
    }.into())
}

/// The slot of a crate reached through `path =`, which isn't a line: Cargo
/// tells it apart from the crates of crates.io, whatever their versions.
pub fn path_crate_slot(path: &Path) -> IslandSlot {
    IslandSlot(format!("path:{}", path.to_file_string()))
}

fn path_crate_range(path: &Path) -> Range {
    QualifiedRange {
        ecosystem: EcosystemName::Cargo,
        inner: Box::new(PortalRange {path: path.to_file_string()}.into()),
    }.into()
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
        let (crate_name, requirement) = match &self.source {
            CrateSource::Registry {crate_name, requirement} => (crate_name, requirement),

            // The crates of the project already have all their features
            CrateSource::Workspace(ident) => return Requirement::Workspace(ident.clone()),

            // A single version, whose features are those of its dependents
            CrateSource::Path {ident, path} => return Requirement::Package {
                ident: ident.clone(),
                range: path.to_file_string(),
                versions: IslandVersionSet::exact_singleton(IslandVersion(path_crate_locator(ident, path))),
                slot: Some(path_crate_slot(path)),
                features: self.requested_features(),
            },
        };

        let set
            = RequirementSet::new(requirement);

        Requirement::Package {
            ident: Ident::new(crate_name),
            range: requirement.to_file_string(),
            versions: IslandVersionSet::Cargo(set.versions),
            slot: set.line.map(IslandSlot),
            features: self.requested_features(),
        }
    }

    fn requested_features(&self) -> BTreeSet<String> {
        let mut features
            = self.features.clone();

        if self.default_features {
            features.insert(DEFAULT_FEATURE.to_string());
        }

        features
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

        // Cargo only looks at the development dependencies of the crates
        // of the workspace, but the features may still name them
        let mut summary
            = CrateSummary::new(dependencies, &entry.features, entry.links.clone())?;

        summary.dependencies.retain(|dependency| dependency.kind != DependencyKind::Dev);
        summary.check_names()?;

        Ok(summary)
    }

    /// Makes sure that the lockfile can tell the dependencies apart. It has
    /// a single dependency per name, which the declarations on the same
    /// compatibility line of a crate share; the lines of crates.io crates
    /// sharing a name get one each (cf `declare_dependencies`), but nothing
    /// else can share a name.
    pub fn check_names(&self) -> Result<(), String> {
        let mut declared: BTreeMap<&str, Vec<&CrateSource>>
            = BTreeMap::new();

        for dependency in &self.dependencies {
            // The crates of the project are known by their workspace
            let name = match &dependency.source {
                CrateSource::Workspace(ident) | CrateSource::Path {ident, ..} => ident.as_str(),
                CrateSource::Registry {..} => dependency.name.as_str(),
            };

            let sources
                = declared.entry(name).or_default();

            if !sources.iter().any(|existing| is_same_dependency(existing, &dependency.source)) {
                sources.push(&dependency.source);
            }
        }

        for (name, sources) in declared {
            if sources.len() > 1 && !has_distinct_lines(&sources) {
                let last = sources.last().expect("Assertion failed: There should be several sources");

                return Err(format!("it depends on `{}` several times ({}), which Yarn can't tell apart; one of them can get another name (`package = \"{}\"`)", name, sources.iter().map(|source| describe_source(source)).collect::<Vec<_>>().join(", "), match last {
                    CrateSource::Registry {crate_name, ..} => crate_name.as_str(),
                    CrateSource::Workspace(ident) | CrateSource::Path {ident, ..} => ident.as_str(),
                }));
            }
        }

        Ok(())
    }

    /// Where the dependencies come from, whichever features enable them.
    pub fn sources(&self) -> Vec<&CrateSource> {
        self.dependencies.iter()
            .map(|dependency| &dependency.source)
            .collect()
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

/// The dependencies of a crate the way the lockfile stores them, along with
/// the declarations each of them comes from.
///
/// A crate can depend on a crate several times under the same name (for
/// different platforms, or for its build script). Cargo has a single version
/// of a compatibility line of each crate, so the declarations on the same
/// line make a single dependency, which accepts what they all accept. When a
/// name has several lines, each of them gets its own (cf `line_alias`).
pub fn declare_dependencies(dependencies: &[ActiveDependency]) -> Result<Vec<(Descriptor, Vec<CrateSource>)>, Error> {
    let dependencies
        = merge_lines(dependencies);

    let mut name_counts: BTreeMap<&str, usize>
        = BTreeMap::new();

    for (dependency, _) in &dependencies {
        *name_counts.entry(dependency.name.as_str()).or_default() += 1;
    }

    let name_counts = name_counts.into_iter()
        .map(|(name, count)| (name.to_string(), count))
        .collect::<BTreeMap<_, _>>();

    let mut declared
        = Vec::new();

    for (dependency, sources) in dependencies {
        let (crate_name, requirement) = match &dependency.source {
            CrateSource::Registry {crate_name, requirement} => (crate_name, requirement),

            CrateSource::Workspace(ident) => {
                declared.push((Descriptor::new(ident.clone(), WorkspaceIdentRange {ident: ident.clone()}.into()), sources));
                continue;
            },

            CrateSource::Path {ident, path} => {
                declared.push((Descriptor::new(ident.clone(), path_crate_range(path)), sources));
                continue;
            },
        };

        let name = match name_counts[&dependency.name] {
            1 => dependency.name.clone(),
            _ => line_alias(&dependency.name, requirement)
                .ok_or_else(|| Error::InvalidResolution(format!("{}: several dependencies are named `{}`", crate_name, dependency.name)))?,
        };

        let parameters
            = CargoRangeParameters::new(&dependency.features, dependency.default_features)
                .map_err(|err| Error::InvalidResolution(format!("{}: {}", crate_name, err)))?;

        let range = Range::Cargo(CargoRange {
            ident: (*crate_name != name).then(|| Ident::new(crate_name)),
            requirement: requirement.clone(),
            parameters,
        });

        declared.push((Descriptor::new(Ident::new(name), range), sources));
    }

    Ok(declared)
}

/// The name in the lockfile of a line of a crate, when the dependent uses
/// several under the same name: `name+line`. The crate names can't have a
/// `+`, so it doesn't collide with the dependencies named after their crate.
fn line_alias(name: &str, requirement: &CargoRequirement) -> Option<String> {
    RequirementSet::new(requirement).line
        .map(|line| format!("{}+{}", name, line))
}

/// Whether the declarations under a name are lines of crates.io crates that
/// `line_alias` names differently.
fn has_distinct_lines(sources: &[&CrateSource]) -> bool {
    let mut lines
        = BTreeSet::new();

    sources.iter().all(|source| match source {
        CrateSource::Registry {requirement, ..} => RequirementSet::new(requirement).line.is_some_and(|line| lines.insert(line)),
        CrateSource::Workspace(_) | CrateSource::Path {..} => false,
    })
}

/// Whether two declarations under the same name are of the same dependency:
/// the same crate of the project, or the same compatibility line of a crate.
fn is_same_dependency(a: &CrateSource, b: &CrateSource) -> bool {
    match (a, b) {
        (CrateSource::Workspace(a), CrateSource::Workspace(b)) => a == b,
        (CrateSource::Path {path: a, ..}, CrateSource::Path {path: b, ..}) => a == b,

        (CrateSource::Registry {crate_name: a_crate, requirement: a_requirement}, CrateSource::Registry {crate_name: b_crate, requirement: b_requirement}) => {
            a_crate == b_crate && (a_requirement == b_requirement || RequirementSet::new(a_requirement).line.is_some_and(|line| RequirementSet::new(b_requirement).line == Some(line)))
        },

        _ => false,
    }
}

fn describe_source(source: &CrateSource) -> String {
    match source {
        CrateSource::Workspace(ident) => format!("the crate {} of the project", ident.as_str()),
        CrateSource::Path {ident, path} => format!("the crate {} in {}", ident.as_str(), path.to_print_string()),
        CrateSource::Registry {crate_name, requirement} => format!("{} {}", crate_name, requirement.to_file_string()),
    }
}

/// Merges the dependencies on the same compatibility line of a crate under
/// the same name, along with the declarations they come from.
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

                _ => false,
            }
        });

        let Some((existing, sources)) = existing else {
            merged.push((dependency.clone(), vec![dependency.source.clone()]));
            continue;
        };

        if let (CrateSource::Registry {requirement: existing_requirement, ..}, CrateSource::Registry {requirement, ..}) = (&mut existing.source, &dependency.source) {
            *existing_requirement = existing_requirement.intersect(requirement);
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
    fn it_should_give_each_line_of_a_name_its_own_dependency() {
        let summary = summary(r#"{"name":"foo","vers":"1.0.0","cksum":"ab","features":{},"yanked":false,"deps":[
            {"name":"rand","req":"^0.8","features":[],"optional":false,"default_features":true,"target":null,"kind":"build"},
            {"name":"rand","req":"^0.9","features":["small_rng"],"optional":false,"default_features":true,"target":null,"kind":"normal"},
            {"name":"rand","req":"=0.9.1","features":[],"optional":false,"default_features":true,"target":"cfg(unix)","kind":"normal"},
            {"name":"cc","req":"^1","features":[],"optional":false,"default_features":true,"target":null,"kind":"normal"},
            {"name":"cc","req":"^0.9","features":[],"optional":false,"default_features":true,"target":null,"kind":"dev"}
        ]}"#);

        // The development dependencies of the crates of the registry don't
        // count
        assert_eq!(declare(&summary, &[]), vec![
            "rand+0.9@cargo:rand@^0.9, =0.9.1#features=small_rng",
            "cc@cargo:^1",
            "rand+0.8@cargo:rand@^0.8",
        ]);
    }

    #[test]
    fn it_should_refuse_the_dependencies_that_a_line_does_not_tell_apart() {
        let reason = try_summary(r#"{"name":"foo","vers":"1.0.0","cksum":"ab","features":{},"yanked":false,"deps":[
            {"name":"rand","req":"^0.8","features":[],"optional":false,"default_features":true,"target":null,"kind":"build"},
            {"name":"rand","req":">=0.8","features":[],"optional":false,"default_features":true,"target":null,"kind":"normal"}
        ]}"#).unwrap_err();

        assert!(reason.contains("depends on `rand` several times"), "{reason}");

        // Two crates under the same name, on the same line
        assert!(try_summary(r#"{"name":"foo","vers":"1.0.0","cksum":"ab","features":{},"yanked":false,"deps":[
            {"name":"rng","req":"^1","features":[],"optional":false,"default_features":true,"target":null,"kind":"build","package":"rand"},
            {"name":"rng","req":"^1","features":[],"optional":false,"default_features":true,"target":null,"kind":"normal","package":"fastrand"}
        ]}"#).is_err());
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
