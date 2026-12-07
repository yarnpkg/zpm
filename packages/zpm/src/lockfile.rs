use std::{collections::{BTreeMap, BTreeSet}, fmt::{self, Debug, Display}, hash::Hash, marker::PhantomData, sync::Arc};

use rkyv::Archive;
use serde::{de::{self, Visitor}, Deserialize, Deserializer, Serialize, Serializer};
use serde_with::{serde_as, DefaultOnError};
use zpm_primitives::{Descriptor, Ident, Locator, PeerRange, Range, Reference, RegistryReference, SemverDescriptor};
use zpm_utils::{FromFileString, Hash64, ToFileString};

use crate::{
    error::Error, install::{DependencyNormalizer, InstallContext, normalize_resolutions_with}, manifest::resolutions::ResolutionsField, primitives_exts::RangeExt, project::Project, resolvers::{Resolution, workspace::applicable_profiles}
};

const LOCKFILE_VERSION: u64 = 12;

/// Written in place of `LOCKFILE_VERSION` when an island doesn't see a
/// package the way the rest of the project does. The builds from before the
/// islands had a view of their own read the sections of the islands over
/// the entries of the project, and would then install the project with the
/// dependencies of the island. A version they don't know has them resolve
/// the dependencies of every package again, from the locked versions.
///
/// Nothing else differs: once read, such a lockfile is a regular one.
const LOCKFILE_VERSION_WITH_ISLAND_VIEWS: u64 = 13;

/// The checksums of the lockfiles older than this were computed on the
/// archives of an older `CACHE_VERSION`, and would never match ours. They're
/// discarded when reading them, so that they're computed again rather than
/// reported as mismatches (say, by the lazy packages).
const FIRST_VERSION_WITH_CURRENT_CHECKSUMS: u64 = 12;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LockfilePeerDependencyMeta {
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optional: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LockfilePackageExtension {
    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub dependencies: BTreeMap<Ident, Range>,

    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub peer_dependencies: BTreeMap<Ident, PeerRange>,

    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub peer_dependencies_meta: BTreeMap<Ident, LockfilePeerDependencyMeta>,
}

impl LockfilePackageExtension {
    pub fn from_config(extension: &zpm_config::PackageExtension) -> Self {
        Self {
            dependencies: extension.dependencies.iter()
                .map(|(ident, range)| (ident.clone(), range.value.clone()))
                .collect(),
            peer_dependencies: extension.peer_dependencies.iter()
                .map(|(ident, range)| (ident.clone(), range.value.clone()))
                .collect(),
            peer_dependencies_meta: extension.peer_dependencies_meta.iter()
                .map(|(ident, meta)| (ident.clone(), LockfilePeerDependencyMeta {optional: meta.optional.value}))
                .collect(),
        }
    }
}

pub type LockfileCatalogs = BTreeMap<String, BTreeMap<Ident, Range>>;

pub fn catalogs_from_config(catalogs: &BTreeMap<String, BTreeMap<Ident, zpm_config::Setting<Range>>>) -> LockfileCatalogs {
    catalogs.iter()
        .map(|(name, catalog)| {
            let entries = catalog.iter()
                .map(|(ident, range)| (ident.clone(), range.value.clone()))
                .collect();

            (name.clone(), entries)
        })
        .collect()
}

/**
 * A workspace profile, reduced to what it brings to the dependencies of the
 * workspaces that extend it.
 */
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LockfileWorkspaceProfile {
    #[serde(default)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extends: Vec<String>,

    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub dev_dependencies: BTreeMap<Ident, Range>,
}

pub type LockfileWorkspaceProfiles = BTreeMap<String, LockfileWorkspaceProfile>;

pub fn workspace_profiles_from_config(profiles: &BTreeMap<String, zpm_config::WorkspaceProfile>) -> LockfileWorkspaceProfiles {
    profiles.iter()
        .map(|(name, profile)| {
            let extends = profile.extends.iter()
                .map(|name| name.value.clone())
                .collect();

            let dev_dependencies = profile.dev_dependencies.iter()
                .map(|(ident, range)| (ident.clone(), range.value.clone()))
                .collect();

            (name.clone(), LockfileWorkspaceProfile {extends, dev_dependencies})
        })
        .collect()
}

/**
 * Project-level rules that, together with the lockfile entries and the
 * manifests of the workspaces, are enough to reconstruct the dependency tree
 * without having to load the configuration the lockfile was generated with
 * (which may not be around anymore, typically when the lockfile is read from
 * a past commit).
 *
 * The workspaces themselves aren't stored: their manifests are the source of
 * truth, and whoever needs them as of a past commit can ask git for them.
 */
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LockfileProject {
    /**
     * The entries from the `catalog` and `catalogs` settings that are
     * referenced by the project; the former is stored under the `default`
     * key, just like it is in the configuration.
     */
    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub catalogs: LockfileCatalogs,

    /**
     * The entries from the `resolutions` field of the root manifest that
     * apply to at least one dependency.
     */
    #[serde(default)]
    #[serde(skip_serializing_if = "ResolutionsField::is_empty")]
    pub dependency_overrides: ResolutionsField,

    /**
     * The entries from the `packageExtensions` setting that match at least
     * one package.
     */
    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub package_extensions: BTreeMap<SemverDescriptor, LockfilePackageExtension>,

    /**
     * The entries from the `workspaceProfiles` setting that apply to at
     * least one workspace. They add dependencies to the workspaces without
     * their manifests saying so.
     */
    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub workspace_profiles: LockfileWorkspaceProfiles,

    /**
     * The engines of the project (`.node-version`, `.python-version`). They
     * add dependencies to the root workspace without its manifest saying so.
     */
    #[serde(default)]
    #[serde(skip_serializing_if = "crate::engines::Engines::is_empty")]
    pub engines: crate::engines::Engines,
}

impl LockfileProject {
    pub fn is_empty(&self) -> bool {
        self.catalogs.is_empty()
            && self.dependency_overrides.is_empty()
            && self.package_extensions.is_empty()
            && self.workspace_profiles.is_empty()
            && self.engines.is_empty()
    }

    /**
     * Snapshots the rules the given project applies on its dependency tree.
     * We only keep those that have an actual effect on the given packages
     * (workspaces included), so that the lockfile doesn't change when
     * unrelated settings are modified.
     */
    pub fn from_project<'a>(project: &Project, resolutions: impl IntoIterator<Item = &'a Resolution>) -> Result<Self, Error> {
        let context
            = InstallContext::default()
                .with_project(Some(project));

        let all_overrides
            = &project.root_workspace().manifest.resolutions;

        // Finding out which rules are used requires to normalize all the
        // packages once more; no need to pay for it if there's no rule.
        let has_rules
            = !all_overrides.is_empty()
                || !context.package_extensions.is_empty()
                || context.catalogs.values().any(|catalog| !catalog.is_empty());

        if has_rules {
            let normalizer
                = DependencyNormalizer::from_context(&context);

            for resolution in resolutions {
                normalize_resolutions_with(&normalizer, resolution)?;
            }
        }

        let rule_usage
            = context.rule_usage.lock().unwrap();

        let mut catalogs
            = LockfileCatalogs::new();

        for (catalog_name, idents) in &rule_usage.catalog_entries {
            let entries = idents.iter()
                .filter_map(|ident| Some((ident.clone(), context.catalogs.get(catalog_name)?.get(ident)?.clone())))
                .collect();

            catalogs.insert(catalog_name.clone(), entries);
        }

        // Two entries can share a selector (`**/foo` and `foo` both parse
        // into the same one), in which case only the first can ever match.
        // Keeping both would write the same JSON key twice, and the value
        // any other tool would read back is the one we never applied.
        let mut stored_selectors
            = BTreeSet::new();

        let dependency_overrides = all_overrides.iter()
            .filter(|(selector, _)| selector.to_matcher().is_some_and(|matcher| rule_usage.dependency_overrides.contains(&matcher)))
            .filter(|(selector, _)| stored_selectors.insert((*selector).clone()))
            .map(|(selector, range)| (selector.clone(), range.clone()));

        let package_extensions = context.package_extensions.iter()
            .filter(|(descriptor, _)| rule_usage.package_extensions.contains_key(descriptor))
            .map(|(descriptor, extension)| (descriptor.clone(), extension.clone()))
            .collect();

        let mut workspace_profiles
            = LockfileWorkspaceProfiles::new();

        for workspace in &project.workspaces {
            for name in applicable_profiles(&context.workspace_profiles, &workspace.manifest)? {
                if let Some(profile) = context.workspace_profiles.get(name) {
                    workspace_profiles.entry(name.to_string())
                        .or_insert_with(|| profile.clone());
                }
            }
        }

        Ok(Self {
            catalogs,
            dependency_overrides: ResolutionsField::from_entries(dependency_overrides),
            package_extensions,
            workspace_profiles,
            engines: project.engines.clone(),
        })
    }
}

/**
 * Whether the given resolution must be recomputed by every install rather
 * than be reused from the lockfile.
 */
fn is_transient_resolution(descriptor: &Descriptor) -> bool {
    descriptor.range.details().transient_resolution
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(serialize_bounds(__S: rkyv::ser::Writer + rkyv::ser::Allocator + rkyv::ser::Sharing, <__S as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source))]
#[rkyv(deserialize_bounds(__D: rkyv::de::Pooling, <__D as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source))]
#[rkyv(bytecheck(bounds(__C: rkyv::validation::ArchiveContext + rkyv::validation::SharedContext, <__C as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
pub struct LockfileEntry {
    pub checksum: Option<Hash64>,
    pub resolution: Resolution,
}

/**
 * What an island resolved to. Unlike the rest of the project, where a
 * package is the same whoever depends on it, islands each have their own
 * view of the packages they share: the dependencies of a package can depend
 * on what the island targets (its Python version, to start with).
 */
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LockfileIsland {
    pub resolutions: BTreeMap<Descriptor, Locator>,

    /**
     * The packages of the island, as the island sees them: with the
     * dependencies they have in it, and the variants it resolves. Their
     * checksums don't depend on the island; they're kept with the entries
     * of the lockfile.
     */
    pub packages: BTreeMap<Locator, Resolution>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lockfile {
    pub metadata: LockfileMetadata,
    pub project: LockfileProject,
    pub resolutions: BTreeMap<Descriptor, Locator>,
    pub entries: BTreeMap<Locator, LockfileEntry>,

    /**
     * Transient resolutions are recomputed by every install, so they're kept
     * out of the regular resolution tables to guarantee that nothing ever
     * reuses them. They're only stored in the lockfile so that the dependency
     * tree can be reconstructed without having to fetch what they point at.
     *
     * Workspaces aren't part of them: they're resolved from the manifests,
     * which is also where the dependency tree gets them from.
     */
    pub transient_resolutions: BTreeMap<Descriptor, Locator>,
    pub transient_entries: BTreeMap<Locator, LockfileEntry>,

    pub islands: BTreeMap<String, LockfileIsland>,

    /**
     * Hash of the inputs each island was resolved from (workspace
     * dependencies, overrides, constraints, Python targets). When it
     * doesn't change the island is reused as-is, without running the solver
     * (cf `island::locked_island_hash` for what is stored exactly).
     */
    pub island_hashes: BTreeMap<String, Hash64>,

    /**
     * Versions another package manager locked, for lockfiles imported from
     * one. Some of them don't record the ranges the transitive dependencies
     * were requested with (pnpm), so the npm descriptors that aren't pinned
     * by `resolutions` resolve to the highest of those versions that
     * satisfies them. Never written to the lockfile.
     */
    pub preferred_versions: BTreeMap<Ident, BTreeSet<zpm_semver::Version>>,
}

impl Lockfile {
    pub fn new() -> Self {
        Self {
            metadata: LockfileMetadata::new(),
            project: LockfileProject::default(),
            resolutions: BTreeMap::new(),
            entries: BTreeMap::new(),
            transient_resolutions: BTreeMap::new(),
            transient_entries: BTreeMap::new(),
            islands: BTreeMap::new(),
            island_hashes: BTreeMap::new(),
            preferred_versions: BTreeMap::new(),
        }
    }

    /**
     * Returns the locator a descriptor resolved to when the lockfile was
     * generated, regardless of whether an install would reuse it or not.
     */
    pub fn recorded_resolution(&self, descriptor: &Descriptor) -> Option<&Locator> {
        self.resolutions.get(descriptor)
            .or_else(|| self.transient_resolutions.get(descriptor))
    }

    pub fn recorded_entry(&self, locator: &Locator) -> Option<&LockfileEntry> {
        self.entries.get(locator)
            .or_else(|| self.transient_entries.get(locator))
    }
}

impl<'de> Deserialize<'de> for Lockfile {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error> where D: Deserializer<'de> {
        let payload = LockfilePayload::deserialize(deserializer)?;

        let mut lockfile = Lockfile::new();

        let has_current_checksums
            = payload.metadata.version >= FIRST_VERSION_WITH_CURRENT_CHECKSUMS;

        let with_current_checksum = |mut entry: LockfileEntry| {
            if !has_current_checksums {
                entry.checksum = None;
            }

            entry
        };

        lockfile.metadata = payload.metadata;
        lockfile.project = payload.project;

        if lockfile.metadata.version == LOCKFILE_VERSION_WITH_ISLAND_VIEWS {
            lockfile.metadata.version = LOCKFILE_VERSION;
        }

        for (key, entry) in payload.entries {
            let entry
                = with_current_checksum(entry);

            // Workspaces are always resolved from the project itself, whatever
            // the range that led to them. We don't write them in the lockfile,
            // but some older versions did.
            if entry.resolution.locator.reference.is_workspace_reference() {
                continue;
            }

            let (transient_descriptors, descriptors): (Vec<_>, Vec<_>)
                = key.0.into_iter()
                    .partition(is_transient_resolution);

            if !transient_descriptors.is_empty() {
                for descriptor in transient_descriptors {
                    lockfile.transient_resolutions.insert(descriptor, entry.resolution.locator.clone());
                }

                lockfile.transient_entries.insert(entry.resolution.locator.clone(), entry.clone());
            }

            if !descriptors.is_empty() {
                for descriptor in descriptors {
                    lockfile.resolutions.insert(descriptor, entry.resolution.locator.clone());
                }

                lockfile.entries.insert(entry.resolution.locator.clone(), entry);
            }
        }

        // Deserialize island entries
        for (island_id, island_entries) in payload.islands {
            let mut island
                = LockfileIsland::default();

            for (key, entry) in island_entries {
                let entry
                    = with_current_checksum(entry);

                for descriptor in key.0 {
                    island.resolutions.insert(descriptor, entry.resolution.locator.clone());
                }

                island.packages.insert(entry.resolution.locator.clone(), entry.resolution.clone());

                // The entries of the lockfile are what the rest of the
                // project resolved, when it uses the package too; the view
                // an island has of it must not replace them
                lockfile.entries.entry(entry.resolution.locator.clone())
                    .or_insert(entry);
            }

            // Older builds wrote the variants of every island in each
            // section
            for resolution in island.packages.values_mut() {
                resolution.variants.retain(|variant| island.resolutions.contains_key(variant));
            }

            lockfile.islands.insert(island_id, island);
        }

        lockfile.island_hashes = payload.island_hashes;

        Ok(lockfile)
    }
}

impl Serialize for Lockfile {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error> where S: Serializer {
        struct MultiKeyLockfileEntry {
            key: MultiKey<Descriptor>,
            inner: LockfileEntry,
        }

        let recorded_resolutions: BTreeMap<&Descriptor, &Locator>
            = self.transient_resolutions.iter()
                .chain(self.resolutions.iter())
                .collect();

        let mut descriptors_to_resolutions: BTreeMap<Locator, MultiKeyLockfileEntry> = BTreeMap::new();
        for (descriptor, locator) in recorded_resolutions {
            // Workspaces are always resolved from the project itself (a
            // transparent workspace can even be reached through a regular
            // registry range), and their manifests already say everything
            // there is to know about them.
            if locator.reference.is_workspace_reference() {
                continue;
            }

            let entry = self.recorded_entry(locator)
                .expect("Expected a matching resolution to be found in the lockfile for any resolved locator.");

            descriptors_to_resolutions.entry(entry.resolution.locator.clone())
                .or_insert_with(|| MultiKeyLockfileEntry {inner: entry.clone(), key: MultiKey::new()})
                .key.0
                .push(descriptor.clone());
        }

        let mut entries = BTreeMap::new();
        for mut entry in descriptors_to_resolutions.into_values() {
            // The checksum of a transient package is the hash of an archive
            // we generate locally, so it depends on the working tree rather
            // than on anything the lockfile pins. Nothing ever reads it back
            // either: keys that are entirely transient are hydrated into the
            // side tables, which installs never look at. Keys shared with a
            // regular descriptor (an alias and its inner package) keep theirs.
            if entry.key.0.iter().all(is_transient_resolution) {
                entry.inner.checksum = None;
            }

            entries.insert(entry.key, entry.inner);
        }

        // Serialize island entries
        let mut islands_payload: BTreeMap<String, BTreeMap<MultiKey<Descriptor>, LockfileEntry>> = BTreeMap::new();
        for (island_id, island) in &self.islands {
            let mut island_entries_map: BTreeMap<Locator, MultiKeyLockfileEntry> = BTreeMap::new();
            for (descriptor, locator) in &island.resolutions {
                if descriptor.range.details().transient_resolution {
                    continue;
                }

                let entry = self.entries.get(locator)
                    .expect("Expected a matching resolution to be found in the lockfile for any resolved island locator.");

                let resolution = island.packages.get(locator)
                    .expect("Expected the island to hold the packages its descriptors resolve to.");

                island_entries_map.entry(entry.resolution.locator.clone())
                    .or_insert_with(|| {
                        // The island stores the package the way it sees it;
                        // all it shares with whoever else uses the package
                        // is its checksum
                        let inner = LockfileEntry {
                            checksum: entry.checksum.clone(),
                            resolution: resolution.clone(),
                        };

                        MultiKeyLockfileEntry {inner, key: MultiKey::new()}
                    })
                    .key.0
                    .push(descriptor.clone());
            }

            let mut island_entries = BTreeMap::new();
            for entry in island_entries_map.into_values() {
                island_entries.insert(entry.key, entry.inner);
            }
            islands_payload.insert(island_id.clone(), island_entries);
        }

        let project_views: BTreeMap<&Locator, &Resolution>
            = entries.values()
                .map(|entry| (&entry.resolution.locator, &entry.resolution))
                .collect();

        let has_island_views = islands_payload.values()
            .flat_map(|island_entries| island_entries.values())
            .any(|entry| project_views.get(&entry.resolution.locator).is_some_and(|resolution| *resolution != &entry.resolution));

        let mut metadata
            = self.metadata.clone();

        if has_island_views && metadata.version == LOCKFILE_VERSION {
            metadata.version = LOCKFILE_VERSION_WITH_ISLAND_VIEWS;
        }

        let payload = LockfilePayload {
            metadata,
            project: self.project.clone(),
            entries,
            islands: islands_payload,
            island_hashes: self.island_hashes.clone(),
        };

        payload.serialize(serializer)
    }
}

#[derive(Clone, Debug)]
struct TolerantMap<K, V>(BTreeMap<K, V>);

impl<'de, K, V> Deserialize<'de> for TolerantMap<K, V> where K: Debug + Eq + Ord + Deserialize<'de>, V: Debug + Deserialize<'de> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error> where D: Deserializer<'de> {
        struct MapVisitor<K, V> {
            marker: PhantomData<fn() -> TolerantMap<K, V>>,
        }

        impl<'de, K, V> Visitor<'de> for MapVisitor<K, V> where K: Debug + Eq + Ord + Deserialize<'de>, V: Debug + Deserialize<'de> {
            type Value = TolerantMap<K, V>;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a map")
            }

            fn visit_map<A>(self, mut map: A) -> Result<TolerantMap<K, V>, A::Error> where A: de::MapAccess<'de> {
                let mut values = BTreeMap::new();

                loop {
                    let entry = map.next_entry::<K, V>();

                    if let Ok(val) = entry {
                        if let Some((key, value)) = val {
                            values.insert(key, value);
                        } else {
                            break;
                        }
                    }
                }

                Ok(TolerantMap(values))
            }
        }

        let visitor = MapVisitor {
            marker: PhantomData
        };

        deserializer.deserialize_map(visitor)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
struct MultiKey<T>(Vec<T>);

impl<T> MultiKey<T> {
    fn new() -> Self {
        MultiKey(vec![])
    }
}

impl<T> Serialize for MultiKey<T> where T: ToFileString {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error> where S: Serializer {
        let mut string = String::new();

        for (index, item) in self.0.iter().enumerate() {
            if index > 0 {
                string.push_str(", ");
            }

            let serialized = item.to_file_string();
            for ch in serialized.chars() {
                if ch == ',' || ch == '\\' {
                    string.push('\\');
                }

                string.push(ch);
            }
        }

        serializer.serialize_str(&string)
    }
}

impl<'de, T: FromFileString> Deserialize<'de> for MultiKey<T> where <T as FromFileString>::Error: Display {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error> where D: Deserializer<'de> {
        struct VecVisitor<T> {
            marker: PhantomData<fn() -> T>,
        }

        impl<T: FromFileString> Visitor<'_> for VecVisitor<T> where <T as FromFileString>::Error: Display {
            type Value = Vec<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a string of comma-separated values")
            }

            fn visit_str<E>(self, value: &str) -> Result<Vec<T>, E> where E: de::Error {
                let mut chunks = Vec::new();
                let mut current = String::new();
                let mut chars = value.chars().peekable();

                while let Some(ch) = chars.next() {
                    if ch == ',' {
                        chunks.push(current);
                        current = String::new();
                        continue;
                    }

                    if ch != '\\' {
                        current.push(ch);
                        continue;
                    }

                    match chars.peek() {
                        Some(',') | Some('\\') => {
                            current.push(chars.next().expect("peeked character should be present"));
                        }
                        _ => {
                            // Keep unknown escapes as-is to stay backward-compatible with legacy lockfiles.
                            current.push('\\');
                        }
                    }
                }

                chunks.push(current);

                // Only the space following the separator is formatting;
                // trailing whitespace can be part of the descriptor itself
                // (`dir-compare@4.2.0` depends on `p-limit@^3.1.0 `)
                let result = chunks.into_iter()
                    .map(|s| T::from_file_string(s.trim_start()))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(de::Error::custom)?;

                Ok(result)
            }
        }

        let visitor
            = VecVisitor { marker: PhantomData };

        deserializer.deserialize_str(visitor).map(MultiKey)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct LockfileMetadata {
    pub version: u64,
}

impl LockfileMetadata {
    pub fn new() -> Self {
        let version
            = std::env::var("YARN_LOCKFILE_VERSION_OVERRIDE")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(LOCKFILE_VERSION);

        LockfileMetadata {
            version,
        }
    }
}

impl Default for LockfileMetadata {
    fn default() -> Self {
        LockfileMetadata::new()
    }
}

#[serde_as]
#[derive(Deserialize, Serialize)]
struct LockfilePayload {
    #[serde(rename = "__metadata")]
    #[serde(default)]
    metadata: LockfileMetadata,

    // The project section is only informative; should we fail to make sense
    // of it, the next install will regenerate it anyway.
    #[serde(default)]
    #[serde(skip_serializing_if = "LockfileProject::is_empty")]
    #[serde_as(deserialize_as = "DefaultOnError")]
    project: LockfileProject,

    #[serde(default)]
    entries: BTreeMap<MultiKey<Descriptor>, LockfileEntry>,

    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    islands: BTreeMap<String, BTreeMap<MultiKey<Descriptor>, LockfileEntry>>,

    #[serde(default, rename = "__islandHashes")]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    island_hashes: BTreeMap<String, Hash64>,
}

#[derive(Debug, Deserialize)]
struct LegacyBerryLockfileEntry {
    resolution: Locator,
}

#[derive(Deserialize)]
struct LegacyBerryLockfilePayload {
    #[serde(rename = "__metadata")]
    _metadata: serde_yaml::Value,

    #[serde(flatten)]
    entries: TolerantMap<MultiKey<Descriptor>, LegacyBerryLockfileEntry>,
}

pub fn from_legacy_berry_lockfile(data: &str) -> Result<Lockfile, Error> {
    let payload: LegacyBerryLockfilePayload = serde_yaml::from_str(data)
        .map_err(|err| Error::LegacyLockfileParseError(Arc::new(err)))?;

    let mut lockfile
        = Lockfile::new();

    lockfile.metadata.version = 1;

    for (key, entry) in payload.entries.0 {
        let (same_idents, aliased_idents): (Vec<_>, Vec<_>)
            = key.0.into_iter()
                .partition(|descriptor| descriptor.ident == entry.resolution.ident);

        if !same_idents.is_empty() {
            lockfile.entries.insert(entry.resolution.clone(), LockfileEntry {
                checksum: None,
                resolution: Resolution::new_empty(entry.resolution.clone(), Default::default()),
            });

            for descriptor in same_idents {
                lockfile.resolutions.insert(descriptor, entry.resolution.clone());
            }
        }

        if !aliased_idents.is_empty() {
            let Reference::Registry(params) = entry.resolution.reference.clone() else {
                continue;
            };

            for descriptor in aliased_idents {
                let aliased_locator
                    = Locator::new(descriptor.ident.clone(), RegistryReference {
                        ident: entry.resolution.ident.clone(),
                        version: params.version.clone(),
                        url: params.url.clone(),
                    }.into());

                lockfile.entries.insert(entry.resolution.clone(), LockfileEntry {
                    checksum: None,
                    resolution: Resolution::new_empty(aliased_locator, Default::default()),
                });

                lockfile.resolutions.insert(descriptor, entry.resolution.clone());
            }
        }
    }

    Ok(lockfile)
}

/// Builds the lockfile that keeps the versions locked by another package
/// manager. Its outdated version makes the install resolve each pinned
/// locator again instead of trusting its entry.
pub fn from_lockfile_import(import: zpm_import::LockfileImport) -> Lockfile {
    let mut lockfile
        = Lockfile::new();

    lockfile.metadata.version = 1;

    for (descriptor, locator) in import.pins {
        lockfile.entries.insert(locator.clone(), LockfileEntry {
            checksum: None,
            resolution: Resolution::new_empty(locator.clone(), Default::default()),
        });

        lockfile.resolutions.insert(descriptor, locator);
    }

    lockfile.preferred_versions
        = import.preferred_versions;

    lockfile
}

/// Returns the `__metadata.version` of a Berry (Yarn 2+) YAML lockfile, or
/// `None` if the content isn't one. Berry always writes the `__metadata`
/// block right after the header comments, so we only look at the first
/// lines rather than parsing the whole lockfile.
pub fn legacy_berry_lockfile_version(data: &str) -> Option<u64> {
    if !data.starts_with('#') || data.starts_with("# THIS IS AN AUTOGENERATED FILE. DO NOT EDIT THIS FILE DIRECTLY.") {
        return None;
    }

    let mut lines = data.lines()
        .map(|line| line.trim_end())
        .skip_while(|line| line.is_empty() || line.starts_with('#'));

    if lines.next() != Some("__metadata:") {
        return None;
    }

    lines
        .take_while(|line| line.starts_with(' '))
        .find_map(|line| line.trim_start().strip_prefix("version:"))
        .and_then(|version| version.trim().trim_matches(|c| c == '"' || c == '\'').parse().ok())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use zpm_parsers::JsonDocument;
    use zpm_primitives::{Descriptor, Ident, Locator};
    use zpm_utils::FromFileString;

    use crate::resolvers::Resolution;

    use super::{Lockfile, LockfileEntry, LockfileIsland, legacy_berry_lockfile_version};

    fn descriptor(src: &str) -> Descriptor {
        Descriptor::from_file_string(src).unwrap()
    }

    fn locator(src: &str) -> Locator {
        Locator::from_file_string(src).unwrap()
    }

    const LOCKFILE: &str = r#"{
  "__metadata": {
    "version": 9
  },
  "project": {
    "catalogs": {
      "default": {
        "bar": "npm:^2.0.0"
      },
      "legacy": {
        "bar": "npm:^1.0.0"
      }
    },
    "dependencyOverrides": {
      "foo/bar": "catalog:legacy",
      "bar": "catalog:",
      "qux@^1.0.0": "npm:1.2.3"
    },
    "packageExtensions": {
      "foo@*": {
        "dependencies": {
          "bar": "^1.0.0"
        },
        "peerDependenciesMeta": {
          "baz": {
            "optional": true
          }
        }
      }
    },
    "workspaceProfiles": {
      "base": {
        "devDependencies": {
          "typescript": "^5.0.0"
        }
      },
      "testing": {
        "extends": [
          "base"
        ],
        "devDependencies": {
          "jest": "catalog:"
        }
      }
    }
  },
  "entries": {
    "foo@npm:^1.0.0, foo-alias@npm:foo@^1.0.0": {
      "checksum": null,
      "resolution": {
        "resolution": "foo@npm:1.0.0",
        "version": "1.0.0"
      }
    },
    "left-pad@npm:^1.3.0, left-pad@npm:^1.3.0 ": {
      "checksum": null,
      "resolution": {
        "resolution": "left-pad@npm:1.3.0",
        "version": "1.3.0"
      }
    },
    "linked@link:./linked::parent=root@workspace:root": {
      "checksum": null,
      "resolution": {
        "resolution": "linked@link:./linked::parent=root@workspace:root",
        "version": "0.0.0"
      }
    },
    "typescript@npm:^5.0.0": {
      "checksum": null,
      "resolution": {
        "resolution": "typescript@npm:5.9.3",
        "version": "5.9.3"
      }
    },
    "typescript@patch:typescript%40npm%3A%5E5.0.0#<builtin>": {
      "checksum": null,
      "resolution": {
        "resolution": "typescript@patch:typescript%40npm%3A5.9.3#<builtin>&checksum=85eaa72caadee6a5622c928b1473f16d3507770cd417f35e56c48bcc9b50a1d71dfd49ad5a227767d79fdf331a578e26ef8045e83e3f7356f72a1412ae2be199",
        "version": "5.9.3"
      }
    }
  }
}"#;

    #[test]
    fn should_keep_transient_resolutions_out_of_the_resolution_tables() {
        let lockfile: Lockfile
            = JsonDocument::hydrate_from_str(LOCKFILE).unwrap();

        // Ranges can end with whitespace (some published manifests do), so
        // it must survive a lockfile round-trip
        assert_eq!(lockfile.resolutions.keys().cloned().collect::<Vec<_>>(), vec![
            descriptor("foo@npm:^1.0.0"),
            descriptor("left-pad@npm:^1.3.0"),
            descriptor("left-pad@npm:^1.3.0 "),
            descriptor("typescript@npm:^5.0.0"),
        ]);

        assert_eq!(lockfile.entries.keys().cloned().collect::<Vec<_>>(), vec![
            locator("foo@npm:1.0.0"),
            locator("left-pad@npm:1.3.0"),
            locator("typescript@npm:5.9.3"),
        ]);

        assert_eq!(lockfile.transient_resolutions.keys().cloned().collect::<Vec<_>>(), vec![
            descriptor("foo-alias@npm:foo@^1.0.0"),
            descriptor("linked@link:./linked::parent=root@workspace:root"),
            descriptor("typescript@patch:typescript%40npm%3A%5E5.0.0#<builtin>"),
        ]);

        // Transient resolutions remain available to those who explicitly ask for them
        assert_eq!(
            lockfile.recorded_resolution(&descriptor("foo-alias@npm:foo@^1.0.0")),
            Some(&locator("foo@npm:1.0.0")),
        );

        assert!(lockfile.recorded_entry(&locator("linked@link:./linked::parent=root@workspace:root")).is_some());
    }

    #[test]
    fn should_be_stable_once_serialized_again() {
        let lockfile: Lockfile
            = JsonDocument::hydrate_from_str(LOCKFILE).unwrap();

        assert_eq!(JsonDocument::to_string_pretty(&lockfile).unwrap(), LOCKFILE);
    }

    #[test]
    fn should_preserve_the_dependency_overrides_order() {
        let lockfile: Lockfile
            = JsonDocument::hydrate_from_str(LOCKFILE).unwrap();

        // The first matching override wins, so the order matters
        let selectors = lockfile.project.dependency_overrides.iter()
            .map(|(selector, _)| zpm_utils::ToFileString::to_file_string(selector))
            .collect::<Vec<_>>();

        assert_eq!(selectors, vec!["foo/bar", "bar", "qux@^1.0.0"]);

        // The overrides are stored verbatim; the catalogs they reference are kept on the side
        let ranges = lockfile.project.dependency_overrides.iter()
            .map(|(_, range)| zpm_utils::ToFileString::to_file_string(range.as_ref().unwrap()))
            .collect::<Vec<_>>();

        assert_eq!(ranges, vec!["catalog:legacy", "catalog:", "npm:1.2.3"]);

        assert_eq!(
            lockfile.project.catalogs["legacy"][&Ident::new("bar")],
            zpm_primitives::Range::from_file_string("npm:^1.0.0").unwrap(),
        );

        let extension
            = lockfile.project.package_extensions.values().next().unwrap();

        assert_eq!(extension.dependencies.keys().cloned().collect::<Vec<_>>(), vec![Ident::new("bar")]);
        assert_eq!(extension.peer_dependencies_meta[&Ident::new("baz")].optional, Some(true));
    }

    #[test]
    fn should_keep_git_commits_when_importing_berry_lockfiles() {
        let commit = "0123456789abcdef0123456789abcdef01234567";

        let entries = [
            ("a", "git://example.com/a.git", "git://example.com/a.git", "git:git://example.com/a.git"),
            ("b", "git://github.com/user/b.git#tag=v1.0.0", "https://github.com/user/b.git", "git:github:user/b"),
            ("c", "git+ssh://git@example.com/c.git#head=main", "git+ssh://git@example.com/c.git", "git:git+ssh://git@example.com/c.git"),
            ("d", "ssh://git@example.com/d.git", "ssh://git@example.com/d.git", "git:ssh://git@example.com/d.git"),
            ("e", "git@example.com:user/e.git", "git@example.com:user/e.git", "git:git@example.com:user/e.git"),
        ];

        let mut data
            = "# This file is generated by running \"yarn install\" inside your project.\n\n__metadata:\n  version: 8\n  cacheKey: 10c0\n".to_string();

        for (name, range, url, _) in &entries {
            data.push_str(&format!("\n\"{name}@{range}\":\n  version: 1.0.0\n  resolution: \"{name}@{url}#commit={commit}\"\n  languageName: node\n  linkType: hard\n"));
        }

        let lockfile
            = super::from_legacy_berry_lockfile(&data).unwrap();

        for (name, range, _, expected) in &entries {
            assert_eq!(
                lockfile.resolutions.get(&descriptor(&format!("{name}@{range}"))),
                Some(&locator(&format!("{name}@{expected}#commit={commit}"))),
            );
        }
    }

    #[test]
    fn should_discard_the_workspaces_stored_by_older_versions() {
        let lockfile: Lockfile = JsonDocument::hydrate_from_str(r#"{
            "__metadata": {"version": 9},
            "workspaces": {
                "root": "786a02f742015903c6c6fd852552d272912f4740e15847618a86e217f71f5419d25e1031afee585313896444934eb04b903a685b1448b755d56f701afe9be2ce"
            },
            "entries": {
                "lib@npm:^1.0.0": {
                    "checksum": null,
                    "resolution": {"resolution": "lib@workspace:lib", "version": "1.0.0"}
                }
            }
        }"#).unwrap();

        assert!(lockfile.resolutions.is_empty());
        assert!(lockfile.entries.is_empty());
    }

    #[test]
    fn should_discard_the_workspace_entries_stored_by_older_versions() {
        let lockfile: Lockfile = JsonDocument::hydrate_from_str(r#"{
            "__metadata": {"version": 10},
            "entries": {
                "lib@npm:^1.0.0, lib@workspace:^": {
                    "checksum": null,
                    "resolution": {"resolution": "lib@workspace:lib", "version": "1.0.0", "dependencies": {"foo": "^1.0.0"}}
                },
                "foo@npm:^1.0.0": {
                    "checksum": null,
                    "resolution": {"resolution": "foo@npm:1.0.0", "version": "1.0.0"}
                }
            }
        }"#).unwrap();

        assert_eq!(lockfile.resolutions.keys().cloned().collect::<Vec<_>>(), vec![descriptor("foo@npm:^1.0.0")]);
        assert_eq!(lockfile.entries.keys().cloned().collect::<Vec<_>>(), vec![locator("foo@npm:1.0.0")]);

        assert!(lockfile.transient_resolutions.is_empty());
        assert!(lockfile.transient_entries.is_empty());
    }

    #[test]
    fn should_discard_the_checksums_of_older_archives() {
        let read_checksum = |version: u64| {
            let lockfile: Lockfile = JsonDocument::hydrate_from_str(&format!(r#"{{
                "__metadata": {{"version": {version}}},
                "entries": {{
                    "foo@npm:^1.0.0": {{
                        "checksum": "786a02f742015903c6c6fd852552d272912f4740e15847618a86e217f71f5419d25e1031afee585313896444934eb04b903a685b1448b755d56f701afe9be2ce",
                        "resolution": {{"resolution": "foo@npm:1.0.0", "version": "1.0.0"}}
                    }}
                }}
            }}"#)).unwrap();

            lockfile.entries.get(&locator("foo@npm:1.0.0")).unwrap().checksum.clone()
        };

        assert_eq!(read_checksum(11), None);
        assert!(read_checksum(12).is_some());
    }

    #[test]
    fn should_not_write_the_workspaces() {
        let mut lockfile: Lockfile = JsonDocument::hydrate_from_str(r#"{
            "__metadata": {"version": 11},
            "entries": {
                "foo@npm:^1.0.0": {
                    "checksum": null,
                    "resolution": {"resolution": "foo@npm:1.0.0", "version": "1.0.0"}
                }
            }
        }"#).unwrap();

        let expected
            = JsonDocument::to_string_pretty(&lockfile).unwrap();

        // Installs work on resolution tables that include the workspaces,
        // whatever the range that led to them
        for workspace_descriptor in ["lib@workspace:^", "lib@npm:^1.0.0"] {
            lockfile.resolutions.insert(descriptor(workspace_descriptor), locator("lib@workspace:lib"));
        }

        lockfile.entries.insert(locator("lib@workspace:lib"), LockfileEntry {
            checksum: None,
            resolution: Resolution::new_empty(locator("lib@workspace:lib"), Default::default()),
        });

        assert_eq!(JsonDocument::to_string_pretty(&lockfile).unwrap(), expected);
    }

    #[test]
    fn should_tolerate_project_sections_it_cannot_understand() {
        let lockfile: Lockfile = JsonDocument::hydrate_from_str(r#"{
            "__metadata": {"version": 9},
            "project": {
                "workspaces": {"root": "786a02f742015903"},
                "dependencyOverrides": {"this is not/a valid@selector/at all": 42}
            },
            "entries": {
                "foo@npm:^1.0.0": {
                    "checksum": null,
                    "resolution": {"resolution": "foo@npm:1.0.0", "version": "1.0.0"}
                }
            }
        }"#).unwrap();

        assert_eq!(lockfile.project, Default::default());
        assert_eq!(lockfile.resolutions.len(), 1);
    }

    #[test]
    fn should_keep_the_dependencies_of_each_island() {
        let shared
            = locator("shared@npm:1.0.0");

        let without_dependencies
            = Resolution::new_empty(shared.clone(), zpm_semver::Version::from_file_string("1.0.0").unwrap());

        let mut with_dependencies
            = without_dependencies.clone();

        with_dependencies.dependencies.insert(Ident::new("extra"), descriptor("extra@npm:^1.0.0"));

        let extra
            = Resolution::new_empty(locator("extra@npm:1.0.0"), zpm_semver::Version::from_file_string("1.0.0").unwrap());

        let mut lockfile
            = Lockfile::new();

        lockfile.entries.insert(shared.clone(), LockfileEntry {checksum: None, resolution: without_dependencies.clone()});
        lockfile.entries.insert(extra.locator.clone(), LockfileEntry {checksum: None, resolution: extra.clone()});

        lockfile.islands.insert("a".to_string(), LockfileIsland {
            resolutions: BTreeMap::from([(descriptor("shared@npm:^1.0.0"), shared.clone())]),
            packages: BTreeMap::from([(shared.clone(), without_dependencies.clone())]),
        });

        lockfile.islands.insert("b".to_string(), LockfileIsland {
            resolutions: BTreeMap::from([
                (descriptor("shared@npm:^1.0.0"), shared.clone()),
                (descriptor("extra@npm:^1.0.0"), extra.locator.clone()),
            ]),
            packages: BTreeMap::from([
                (shared.clone(), with_dependencies.clone()),
                (extra.locator.clone(), extra.clone()),
            ]),
        });

        let serialized
            = JsonDocument::to_string_pretty(&lockfile).unwrap();

        let hydrated: Lockfile
            = JsonDocument::hydrate_from_str(&serialized).unwrap();

        assert_eq!(hydrated.islands["a"].packages[&shared].dependencies, without_dependencies.dependencies);
        assert_eq!(hydrated.islands["b"].packages[&shared].dependencies, with_dependencies.dependencies);

        assert_eq!(JsonDocument::to_string_pretty(&hydrated).unwrap(), serialized);
    }

    #[test]
    fn should_keep_the_entries_of_the_project_apart_from_those_of_its_islands() {
        let shared
            = locator("shared@npm:1.0.0");

        let extra
            = Resolution::new_empty(locator("extra@npm:1.0.0"), zpm_semver::Version::from_file_string("1.0.0").unwrap());

        let mut with_dependencies
            = Resolution::new_empty(shared.clone(), zpm_semver::Version::from_file_string("1.0.0").unwrap());

        with_dependencies.dependencies.insert(Ident::new("extra"), descriptor("extra@npm:^1.0.0"));

        // The island removed the dependency
        let without_dependencies
            = Resolution::new_empty(shared.clone(), zpm_semver::Version::from_file_string("1.0.0").unwrap());

        let mut lockfile
            = Lockfile::new();

        lockfile.resolutions.insert(descriptor("shared@npm:^1.0.0"), shared.clone());
        lockfile.resolutions.insert(descriptor("extra@npm:^1.0.0"), extra.locator.clone());

        lockfile.entries.insert(shared.clone(), LockfileEntry {checksum: None, resolution: with_dependencies.clone()});
        lockfile.entries.insert(extra.locator.clone(), LockfileEntry {checksum: None, resolution: extra.clone()});

        lockfile.islands.insert("a".to_string(), LockfileIsland {
            resolutions: BTreeMap::from([(descriptor("shared@npm:^1.0.0"), shared.clone())]),
            packages: BTreeMap::from([(shared.clone(), without_dependencies.clone())]),
        });

        let serialized
            = JsonDocument::to_string_pretty(&lockfile).unwrap();

        let hydrated: Lockfile
            = JsonDocument::hydrate_from_str(&serialized).unwrap();

        assert_eq!(hydrated.entries[&shared].resolution.dependencies, with_dependencies.dependencies);
        assert_eq!(hydrated.islands["a"].packages[&shared].dependencies, without_dependencies.dependencies);

        assert_eq!(JsonDocument::to_string_pretty(&hydrated).unwrap(), serialized);
    }

    #[test]
    fn should_keep_the_optional_peers_of_each_island() {
        let shared
            = locator("shared@npm:1.0.0");

        // The first island removed the peer dependency
        let without_peers
            = Resolution::new_empty(shared.clone(), zpm_semver::Version::from_file_string("1.0.0").unwrap());

        let mut with_peers
            = without_peers.clone();

        with_peers.peer_dependencies.insert(Ident::new("peer"), zpm_primitives::SemverPeerRange {range: zpm_semver::Range::any()}.into());
        with_peers.optional_peer_dependencies.insert(Ident::new("peer"));

        for (first, second) in [(&without_peers, &with_peers), (&with_peers, &without_peers)] {
            let mut lockfile
                = Lockfile::new();

            // The entry is the one of the first island
            lockfile.entries.insert(shared.clone(), LockfileEntry {checksum: None, resolution: first.clone()});

            for (island_id, resolution) in [("a", first), ("b", second)] {
                lockfile.islands.insert(island_id.to_string(), LockfileIsland {
                    resolutions: BTreeMap::from([(descriptor("shared@npm:^1.0.0"), shared.clone())]),
                    packages: BTreeMap::from([(shared.clone(), resolution.clone())]),
                });
            }

            let serialized
                = JsonDocument::to_string_pretty(&lockfile).unwrap();

            let hydrated: Lockfile
                = JsonDocument::hydrate_from_str(&serialized).unwrap();

            assert_eq!(&hydrated.islands["a"].packages[&shared], first);
            assert_eq!(&hydrated.islands["b"].packages[&shared], second);

            assert_eq!(JsonDocument::to_string_pretty(&hydrated).unwrap(), serialized);
        }
    }

    #[test]
    fn should_only_give_islands_the_variants_they_resolve() {
        let shared
            = locator("shared@npm:1.0.0");

        let variant_a
            = descriptor("shared-a@npm:^1.0.0");
        let variant_b
            = descriptor("shared-b@npm:^1.0.0");

        let resolution_with = |variants: &[&Descriptor]| {
            let mut resolution
                = Resolution::new_empty(shared.clone(), zpm_semver::Version::from_file_string("1.0.0").unwrap());

            resolution.variants = variants.iter().map(|variant| (*variant).clone()).collect();
            resolution
        };

        let variant_package = |name: &str| {
            Resolution::new_empty(locator(&format!("{name}@npm:1.0.0")), zpm_semver::Version::from_file_string("1.0.0").unwrap())
        };

        // The rest of the project resolves the first variant, like the
        // first island, and the second island another one
        let mut lockfile
            = Lockfile::new();

        lockfile.resolutions.insert(descriptor("shared@npm:^1.0.0"), shared.clone());
        lockfile.resolutions.insert(variant_a.clone(), variant_package("shared-a").locator);

        lockfile.entries.insert(shared.clone(), LockfileEntry {checksum: None, resolution: resolution_with(&[&variant_a])});

        for (island_id, variant, name) in [("a", &variant_a, "shared-a"), ("b", &variant_b, "shared-b")] {
            let variant_package
                = variant_package(name);

            lockfile.entries.insert(variant_package.locator.clone(), LockfileEntry {checksum: None, resolution: variant_package.clone()});

            lockfile.islands.insert(island_id.to_string(), LockfileIsland {
                resolutions: BTreeMap::from([
                    (descriptor("shared@npm:^1.0.0"), shared.clone()),
                    (variant.clone(), variant_package.locator.clone()),
                ]),
                packages: BTreeMap::from([
                    (shared.clone(), resolution_with(&[variant])),
                    (variant_package.locator.clone(), variant_package),
                ]),
            });
        }

        let serialized
            = JsonDocument::to_string_pretty(&lockfile).unwrap();

        let hydrated: Lockfile
            = JsonDocument::hydrate_from_str(&serialized).unwrap();

        // Everyone gets back what it resolved: the variants of an island
        // aren't replaced by those of the project, nor the other way around
        assert_eq!(hydrated.islands, lockfile.islands);
        assert_eq!(hydrated.entries[&shared].resolution.variants, vec![variant_a.clone()]);

        assert_eq!(JsonDocument::to_string_pretty(&hydrated).unwrap(), serialized);

        // Older builds listed the variants of all the islands in each
        // section; an island only reads its own
        let mut legacy: serde_json::Value
            = serde_json::from_str(&serialized).unwrap();

        for island_id in ["a", "b"] {
            legacy["islands"][island_id]["shared@npm:^1.0.0"]["resolution"]["variants"]
                = serde_json::json!(["shared-a@npm:^1.0.0", "shared-b@npm:^1.0.0"]);
        }

        let hydrated: Lockfile
            = JsonDocument::hydrate_from_str(&legacy.to_string()).unwrap();

        assert_eq!(hydrated.islands, lockfile.islands);
    }

    #[test]
    fn should_keep_older_builds_from_trusting_the_views_of_the_islands() {
        let shared
            = locator("shared@npm:1.0.0");

        let without_dependencies
            = Resolution::new_empty(shared.clone(), zpm_semver::Version::from_file_string("1.0.0").unwrap());

        let mut with_dependencies
            = without_dependencies.clone();

        with_dependencies.dependencies.insert(Ident::new("extra"), descriptor("extra@npm:^1.0.0"));

        let lockfile_with = |project: Option<&Resolution>, island: &Resolution| {
            let mut lockfile
                = Lockfile::new();

            if project.is_some() {
                lockfile.resolutions.insert(descriptor("shared@npm:^1.0.0"), shared.clone());
            }

            lockfile.entries.insert(shared.clone(), LockfileEntry {checksum: None, resolution: project.unwrap_or(island).clone()});

            lockfile.islands.insert("a".to_string(), LockfileIsland {
                resolutions: BTreeMap::from([(descriptor("shared@npm:^1.0.0"), shared.clone())]),
                packages: BTreeMap::from([(shared.clone(), island.clone())]),
            });

            lockfile
        };

        let written_version = |lockfile: &Lockfile| {
            let serialized
                = JsonDocument::to_string_pretty(lockfile).unwrap();

            let payload: serde_json::Value
                = serde_json::from_str(&serialized).unwrap();

            let hydrated: Lockfile
                = JsonDocument::hydrate_from_str(&serialized).unwrap();

            // However it's written, the lockfile is read as a current one
            assert_eq!(hydrated.metadata, lockfile.metadata);
            assert_eq!(JsonDocument::to_string_pretty(&hydrated).unwrap(), serialized);

            payload["__metadata"]["version"].as_u64().unwrap()
        };

        // Older builds read the section of the island over the entry of
        // the project; they mustn't trust what they then get
        let diverging
            = lockfile_with(Some(&with_dependencies), &without_dependencies);

        assert_eq!(written_version(&diverging), super::LOCKFILE_VERSION_WITH_ISLAND_VIEWS);

        // Nothing to protect when both agree, or when only islands use
        // the package
        let agreeing
            = lockfile_with(Some(&with_dependencies), &with_dependencies);

        assert_eq!(written_version(&agreeing), super::LOCKFILE_VERSION);

        let island_only
            = lockfile_with(None, &without_dependencies);

        assert_eq!(written_version(&island_only), super::LOCKFILE_VERSION);
    }

    #[test]
    fn should_read_the_version_of_berry_lockfiles() {
        let lockfile = "# This file is generated by running \"yarn install\" inside your project.\n# Manual changes might be lost - proceed with caution!\n\n__metadata:\n  version: 8\n  cacheKey: 10c0\n\n\"no-deps@npm:^1.0.0\":\n  version: 1.0.0\n";
        assert_eq!(legacy_berry_lockfile_version(lockfile), Some(8));

        let lockfile = "# header\r\n\r\n__metadata:\r\n  cacheKey: 10c0\r\n  version: 6\r\n";
        assert_eq!(legacy_berry_lockfile_version(lockfile), Some(6));
    }

    #[test]
    fn should_not_read_a_version_from_other_lockfiles() {
        assert_eq!(legacy_berry_lockfile_version("{\n  \"__metadata\": {\n    \"version\": 10\n  }\n}\n"), None);
        assert_eq!(legacy_berry_lockfile_version("# THIS IS AN AUTOGENERATED FILE. DO NOT EDIT THIS FILE DIRECTLY.\n# yarn lockfile v1\n"), None);
        assert_eq!(legacy_berry_lockfile_version("# header\n\n\"no-deps@npm:^1.0.0\":\n  version: 1.0.0\n"), None);
    }
}
