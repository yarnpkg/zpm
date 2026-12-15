use std::{collections::{BTreeMap, BTreeSet}, fmt, marker::PhantomData, sync::LazyLock};

use itertools::Itertools;
use regex::Regex;
use chrono::{DateTime, Utc};
use serde::{de::{Error as _, IgnoredAny, MapAccess, Visitor}, Deserialize, Deserializer};
use serde_with::{serde_as, DefaultOnError, DeserializeAs};
use zpm_formats::{iter_ext::IterExt, Entry};
use zpm_parsers::{JsonDocument, RawJsonValue};
use zpm_primitives::Ident;
use zpm_semver::Version;
use zpm_utils::{Path, ToFileString};

use crate::{error::Error, manifest::BinManifest};

pub trait NpmEntryExt<'a> {
    /// Turns the files of a package into the entries of its archive.
    /// Packages whose paths only differ by case are rejected: they can't
    /// be installed on case-insensitive filesystems.
    fn prepare_npm_entries(self, subdir: &Path) -> Result<Vec<Entry<'a>>, Error>;

    /// Same as [`NpmEntryExt::prepare_npm_entries`], for distributions
    /// built for the current platform only (the Node.js and CPython
    /// builtins), which don't have to be portable: the Linux builds of
    /// python-build-standalone ship a terminfo database that has both
    /// `E/Eterm` and `e/eterm`.
    fn prepare_platform_entries(self, subdir: &Path) -> Result<Vec<Entry<'a>>, Error>;
}

impl<'a, T> NpmEntryExt<'a> for T where T: Iterator<Item = Entry<'a>> {
    fn prepare_npm_entries(self, subdir: &Path) -> Result<Vec<Entry<'a>>, Error> {
        let entries
            = self.collect::<Vec<_>>();

        if let Some((first, second)) = zpm_formats::find_case_conflict(&entries) {
            return Err(Error::CaseConflictingPaths(first, second));
        }

        entries.into_iter().prepare_platform_entries(subdir)
    }

    fn prepare_platform_entries(self, subdir: &Path) -> Result<Vec<Entry<'a>>, Error> {
        let mut entries
            = self.collect::<Vec<_>>();

        mark_bin_entries_executable(&mut entries)?;

        Ok(entries
            .into_iter()

            // We first sort by file name; we do this first because we
            // can't return references from `sorted_by_cached_key`
            .sorted_by(|a, b| {
                a.name.cmp(&b.name)
            })

            // Now that we've sorted by name, we perform a second sort to
            // list values that are near the root first, and package.json
            // files as well. Since `sorted_by_cached_key` is a stable sort
            // we don't lose the by-name order for other entries.
            .sorted_by_cached_key(|entry| {
                let segment_count
                    = entry.name.as_str().chars()
                        .filter(|&c| c == '/')
                        .count();

                let is_package_json
                    = entry.name.basename() == Some("package.json");

                (segment_count, !is_package_json)
            })

            .prefix_path(subdir)
            .collect::<Vec<_>>())
    }
}

fn mark_bin_entries_executable(entries: &mut [Entry<'_>]) -> Result<(), Error> {
    let Some(manifest_entry) = entries.iter().find(|entry| entry.name.as_str() == "package.json") else {
        return Ok(());
    };

    let manifest
        = JsonDocument::hydrate_from_slice::<BinManifest>(&manifest_entry.data)?;

    let Some(bin) = manifest.bin else {
        return Ok(());
    };

    let bin_paths
        = bin.paths().cloned().collect::<BTreeSet<_>>();

    for entry in entries {
        if bin_paths.contains(&entry.name) {
            entry.mode = 0o755;
        }
    }

    Ok(())
}

static NPM_REGISTRY_URL_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https?:(\/\/(?:[^/]+\.)?npmjs.org(?:$|\/))").unwrap()
});

pub fn is_conventional_tarball_url(registry: &str, ident: &Ident, version: &zpm_semver::Version, mut url: String) -> bool {
    // From time to time the npm registry returns http urls instead of https 🤡
    url = NPM_REGISTRY_URL_REGEX.replace(&url, "https:$1").to_string();

    let path
        = registry_url_for_package_data(ident, version);

    if url == format!("{}{}", registry, path) {
       return true;
    }

    let path_with_slash
        = path.replace("%2f", "/");

    if url == format!("{}{}", registry, path_with_slash) {
        return true;
    }

    false
}

pub fn registry_url_for_all_versions(ident: &Ident) -> String {
    let mut url = String::new();

    url.push('/');

    let (scope, name)
        = ident.split();

    if let Some(scope) = scope {
        url.push_str(scope);
        url.push_str("%2f");
    }

    url.push_str(name);

    url
}

pub fn registry_url_for_one_version(ident: &Ident, version: &Version) -> String {
    let mut url
        = registry_url_for_all_versions(ident);

    url.push('/');
    url.push_str(&version.to_file_string());

    url
}

pub fn registry_url_for_package_data(ident: &Ident, version: &Version) -> String {
    let mut url
        = registry_url_for_all_versions(ident);

    url.push_str("/-/");
    url.push_str(&ident.name());
    url.push('-');
    url.push_str(&version.to_file_string());
    url.push_str(".tgz");

    url
}

/**
 * Registries still serve versions published before npm enforced strict semver
 * (`1.0`, `1.2.3.4`, `01.02.03`, ...). Like Yarn 4 (and npm), we ignore them
 * rather than let a single one of them prevent the whole package from being
 * resolved. This visitor parses a version key of a packument map and yields
 * `None` for those we must ignore, without allocating.
 */
struct PackumentVersionVisitor;

impl<'de> Visitor<'de> for PackumentVersionVisitor {
    type Value = Option<Version>;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a version")
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Ok(Version::from_strict_str(value))
    }
}

struct PackumentVersionKey(Option<Version>);

impl<'de> Deserialize<'de> for PackumentVersionKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(PackumentVersionVisitor).map(PackumentVersionKey)
    }
}

/**
 * `serde_with` adapter that only accepts the version keys we don't ignore
 * (see `PackumentVersionVisitor`); meant to be combined with `MapSkipError`
 * for maps (such as `time`) that also contain non-version keys.
 */
pub struct PackumentVersion;

impl<'de> DeserializeAs<'de, Version> for PackumentVersion {
    fn deserialize_as<D: Deserializer<'de>>(deserializer: D) -> Result<Version, D::Error> {
        deserializer.deserialize_str(PackumentVersionVisitor)?
            .ok_or_else(|| D::Error::custom("invalid semver version"))
    }
}

/**
 * Deserializes the `versions` field of a packument, skipping the entries whose
 * key isn't a valid version (see `PackumentVersionVisitor`). Their values are
 * skipped without being parsed, and the other values are deserialized in
 * place, so it works with borrowed values such as `RawJsonValue`.
 */
pub fn deserialize_packument_versions<'de, D, V>(deserializer: D) -> Result<BTreeMap<Version, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct VersionsVisitor<V>(PhantomData<V>);

    impl<'de, V: Deserialize<'de>> Visitor<'de> for VersionsVisitor<V> {
        type Value = BTreeMap<Version, V>;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a map of versions")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut versions
                = BTreeMap::new();

            while let Some(PackumentVersionKey(version)) = map.next_key()? {
                match version {
                    Some(version) => {
                        versions.insert(version, map.next_value()?);
                    },

                    None => {
                        map.next_value::<IgnoredAny>()?;
                    },
                }
            }

            Ok(versions)
        }
    }

    deserializer.deserialize_map(VersionsVisitor(PhantomData))
}

/**
 * Returns the version a dist-tag points to. Dist-tags are kept as raw strings
 * so that a tag pointing to an ignored version only fails when requested.
 */
pub fn get_dist_tag_version(ident: &Ident, dist_tags: &BTreeMap<String, String>, tag: &str) -> Result<Version, Error> {
    let version
        = dist_tags.get(tag)
            .ok_or_else(|| Error::TagNotFound(tag.to_string()))?;

    Version::from_strict_str(version)
        .ok_or_else(|| Error::InvalidDistTagVersion(ident.clone(), tag.to_string(), version.clone()))
}

/**
 * Returns an error explaining that the packument lists `version` but that we
 * ignore it, if that's the case. It parses the packument again, so it's only
 * meant to improve the error reported when a resolution fails.
 */
pub fn find_ignored_version_error(ident: &Ident, packument: &[u8], version: &str) -> Option<Error> {
    #[derive(Deserialize)]
    struct RegistryMetadata {
        versions: BTreeMap<String, IgnoredAny>,
    }

    let registry_data: RegistryMetadata
        = JsonDocument::hydrate_from_slice(packument).ok()?;

    let is_ignored
        = registry_data.versions.contains_key(version)
            && Version::from_strict_str(version).is_none();

    is_ignored.then(|| Error::InvalidRegistryVersion(ident.clone(), version.to_string()))
}

/**
 * How a package version proves that it was published through the process its
 * maintainers set up, from the weakest to the strongest evidence. It's the
 * scale pnpm's `trustPolicy` uses, so that both agree on what's a downgrade.
 */
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TrustEvidence {
    None,

    /// The registry has a provenance attestation for the version, which
    /// links it to the source repository and CI workflow that built it.
    Provenance,

    /// The version was published from a CI workflow through npm's trusted
    /// publishing, without long-lived token, and has a provenance attestation.
    TrustedPublisher,

    /// A maintainer approved the publication of the version with 2FA (npm's
    /// staged publishing).
    StagedPublish,
}

impl TrustEvidence {
    /**
     * Reads the evidence of a version from its entry in the packument. Only
     * the full packuments have it (the abbreviated ones don't list
     * `_npmUser`), and the metadata cache only keeps it when asked to (see
     * `http_npm::needs_trust_evidence`).
     */
    pub fn from_packument_version(manifest: &RawJsonValue<'_>) -> TrustEvidence {
        // Only their presence matters; the fields holding objects are read
        // leniently, so that unexpected values count as missing evidence
        // rather than failing the resolution

        #[derive(Default, Deserialize)]
        struct NpmUser {
            #[serde(default, rename = "trustedPublisher")]
            trusted_publisher: Option<IgnoredAny>,
            #[serde(default)]
            approver: Option<IgnoredAny>,
        }

        #[derive(Default, Deserialize)]
        struct Attestations {
            #[serde(default)]
            provenance: Option<IgnoredAny>,
        }

        #[serde_as]
        #[derive(Default, Deserialize)]
        struct Dist {
            #[serde(default)]
            #[serde_as(deserialize_as = "DefaultOnError")]
            attestations: Option<Attestations>,
        }

        #[serde_as]
        #[derive(Default, Deserialize)]
        struct Fields {
            #[serde(default, rename = "_npmUser")]
            #[serde_as(deserialize_as = "DefaultOnError")]
            npm_user: Option<NpmUser>,
            #[serde(default)]
            #[serde_as(deserialize_as = "DefaultOnError")]
            dist: Option<Dist>,
        }

        let fields: Fields
            = JsonDocument::hydrate_from_value(manifest)
                .unwrap_or_default();

        let npm_user
            = fields.npm_user.unwrap_or_default();

        let has_provenance
            = fields.dist.and_then(|dist| dist.attestations).is_some_and(|attestations| attestations.provenance.is_some());

        if npm_user.approver.is_some() {
            TrustEvidence::StagedPublish
        } else if npm_user.trusted_publisher.is_some() && has_provenance {
            TrustEvidence::TrustedPublisher
        } else if has_provenance {
            TrustEvidence::Provenance
        } else {
            TrustEvidence::None
        }
    }

    /// How the version was published, as in "it was published {}".
    pub fn to_publication_string(&self) -> &'static str {
        match self {
            TrustEvidence::None => "without trust evidence",
            TrustEvidence::Provenance => "with a provenance attestation",
            TrustEvidence::TrustedPublisher => "by a trusted publisher",
            TrustEvidence::StagedPublish => "through a staged publish",
        }
    }
}

/// Why `npmTrustPolicy` rejects a version: an earlier version was published
/// with stronger evidence.
#[derive(Clone, Debug)]
pub struct TrustDowngrade {
    pub version: Version,
    pub evidence: TrustEvidence,
    pub earlier_version: Version,
    pub earlier_evidence: TrustEvidence,
}

/**
 * The versions of a package that have trust evidence, in publication order,
 * to find the strongest evidence published before a given version without
 * going through all the others each time.
 */
pub struct TrustHistory {
    /// For each version with evidence, sorted by publication date: its date,
    /// and the strongest evidence among it and the versions published before
    /// it, along with the latest version that has it.
    all: Vec<(DateTime<Utc>, TrustEvidence, Version)>,

    /// Same, without the prereleases.
    stable: Vec<(DateTime<Utc>, TrustEvidence, Version)>,
}

impl TrustHistory {
    pub fn new(versions: impl IntoIterator<Item = (Version, DateTime<Utc>, TrustEvidence)>) -> TrustHistory {
        let mut published
            = versions.into_iter()
                .filter(|(_, _, evidence)| *evidence > TrustEvidence::None)
                .map(|(version, released, evidence)| (released, evidence, version))
                .collect::<Vec<_>>();

        published.sort();

        fn accumulate<'a>(entries: impl Iterator<Item = &'a (DateTime<Utc>, TrustEvidence, Version)>) -> Vec<(DateTime<Utc>, TrustEvidence, Version)> {
            let mut strongest: Option<(TrustEvidence, &Version)>
                = None;

            entries.map(|(released, evidence, version)| {
                if strongest.is_none_or(|(strongest_evidence, _)| *evidence >= strongest_evidence) {
                    strongest = Some((*evidence, version));
                }

                let (evidence, version)
                    = strongest.unwrap();

                (*released, evidence, version.clone())
            }).collect()
        }

        TrustHistory {
            all: accumulate(published.iter()),
            stable: accumulate(published.iter().filter(|(_, _, version)| version.rc.is_none())),
        }
    }

    /**
     * Returns the strongest evidence of the versions published strictly
     * before the given date, and the latest version that has it. Prereleases
     * only count when `include_prereleases` is set, so that a prerelease
     * published by a trusted publisher doesn't prevent installing a stable
     * release that wasn't.
     */
    pub fn strongest_before(&self, date: &DateTime<Utc>, include_prereleases: bool) -> Option<(TrustEvidence, &Version)> {
        let entries = match include_prereleases {
            true => &self.all,
            false => &self.stable,
        };

        let published_before
            = entries.partition_point(|(released, _, _)| released < date);

        published_before.checked_sub(1)
            .map(|index| (entries[index].1, &entries[index].2))
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use zpm_formats::Entry;
    use zpm_utils::Path;

    use crate::npm::NpmEntryExt;

    #[test]
    pub fn should_sort_npm_entries() {
        let entries = vec![
            Entry::new(Path::try_from("b").unwrap()),
            Entry::new(Path::try_from("a/b/c").unwrap()),
            Entry::new(Path::try_from("a/package.json").unwrap()),
            Entry::new_file(Path::try_from("package.json").unwrap(), Cow::Borrowed(br#"{}"#)),
            Entry::new(Path::try_from("a/b/package.json").unwrap()),
        ];

        let prepared_entries
            = entries.into_iter()
                .prepare_npm_entries(&Path::try_from("foo").unwrap())
                .unwrap();

        let prepared_names = prepared_entries.iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>();

        assert_eq!(prepared_names, vec![
            "foo/package.json",
            "foo/b",
            "foo/a/package.json",
            "foo/a/b/package.json",
            "foo/a/b/c",
        ]);
    }

    #[test]
    pub fn should_mark_manifest_bins_executable() {
        let entries = vec![
            Entry::new_file(
                Path::try_from("package.json").unwrap(),
                Cow::Borrowed(br#"{"bin":"./bin.js"}"#),
            ),
            Entry::new_file(Path::try_from("bin.js").unwrap(), Cow::Borrowed(b"")),
            Entry::new_file(Path::try_from("index.js").unwrap(), Cow::Borrowed(b"")),
        ];

        let prepared_entries
            = entries.into_iter()
                .prepare_npm_entries(&Path::try_from("foo").unwrap())
                .unwrap();

        let bin_entry = prepared_entries.iter()
            .find(|entry| entry.name.as_str() == "foo/bin.js")
            .unwrap();
        let regular_entry = prepared_entries.iter()
            .find(|entry| entry.name.as_str() == "foo/index.js")
            .unwrap();

        assert_eq!(bin_entry.mode, 0o755);
        assert_eq!(regular_entry.mode, 0o644);
    }

    #[test]
    pub fn should_reject_paths_only_differing_by_case() {
        let entries = || vec![
            Entry::new_file(Path::try_from("package.json").unwrap(), Cow::Borrowed(br#"{}"#)),
            Entry::new(Path::try_from("lib/a.js").unwrap()),
            Entry::new(Path::try_from("Lib/b.js").unwrap()),
        ];

        let error = entries().into_iter()
            .prepare_npm_entries(&Path::try_from("foo").unwrap())
            .unwrap_err();

        assert!(matches!(error, crate::error::Error::CaseConflictingPaths(first, second) if first.as_str() == "lib" && second.as_str() == "Lib"));

        // Platform builds are installed where they were built for
        assert!(entries().into_iter().prepare_platform_entries(&Path::try_from("foo").unwrap()).is_ok());
    }

    #[derive(serde::Deserialize)]
    struct Packument<'a> {
        #[serde(borrow, deserialize_with = "crate::npm::deserialize_packument_versions")]
        versions: std::collections::BTreeMap<zpm_semver::Version, zpm_parsers::RawJsonValue<'a>>,
    }

    fn version(version: &str) -> zpm_semver::Version {
        zpm_semver::Version::from_strict_str(version).unwrap()
    }

    #[test]
    pub fn should_keep_valid_packument_versions() {
        let packument
            = br#"{"versions": {"2.0.0": {"name": "foo", "version": "2.0.0"}, "1.0.0": {"name": "foo", "version": "1.0.0", "dist": {"tarball": "a\"b"}}, "1.0.0-rc.1": [1, {"a": null}]}}"#;

        let data: Packument<'_>
            = zpm_parsers::JsonDocument::hydrate_from_slice(packument).unwrap();

        let entries = data.versions.iter()
            .map(|(version, value)| (version.clone(), zpm_parsers::JsonDocument::hydrate_from_value::<serde_json::Value>(value).unwrap()))
            .collect::<Vec<_>>();

        assert_eq!(entries, vec![
            (version("1.0.0-rc.1"), serde_json::json!([1, {"a": null}])),
            (version("1.0.0"), serde_json::json!({"name": "foo", "version": "1.0.0", "dist": {"tarball": "a\"b"}})),
            (version("2.0.0"), serde_json::json!({"name": "foo", "version": "2.0.0"})),
        ]);
    }

    #[test]
    pub fn should_skip_invalid_packument_versions() {
        let packument
            = br#"{"versions": {"1.0": {"version": "1.0"}, "1.0.0": {"version": "1.0.0"}, "1.2.3.4": {"deep": {"a": [1, 2, {"b": "}"}]}}, "01.0.0": 42, "9007199254740992.0.0": "x", "2.0.0-01": null, "\u0032.0.0": {"version": "2.0.0"}, "3.0.0": {"version": "3.0.0"}}}"#;

        let data: Packument<'_>
            = zpm_parsers::JsonDocument::hydrate_from_slice(packument).unwrap();

        let entries = data.versions.iter()
            .map(|(version, value)| (version.clone(), zpm_parsers::JsonDocument::hydrate_from_value::<serde_json::Value>(value).unwrap()))
            .collect::<Vec<_>>();

        assert_eq!(entries, vec![
            (version("1.0.0"), serde_json::json!({"version": "1.0.0"})),
            (version("2.0.0"), serde_json::json!({"version": "2.0.0"})),
            (version("3.0.0"), serde_json::json!({"version": "3.0.0"})),
        ]);
    }

    fn trust_evidence(manifest: &str) -> crate::npm::TrustEvidence {
        let packument
            = format!(r#"{{"versions": {{"1.0.0": {manifest}}}}}"#);

        let data: Packument<'_>
            = zpm_parsers::JsonDocument::hydrate_from_slice(packument.as_bytes()).unwrap();

        crate::npm::TrustEvidence::from_packument_version(&data.versions[&version("1.0.0")])
    }

    #[test]
    pub fn should_read_the_trust_evidence_of_versions() {
        use crate::npm::TrustEvidence;

        const PROVENANCE: &str = r#"{"url": "https://registry.npmjs.org/-/npm/v1/attestations/foo@1.0.0", "provenance": {"predicateType": "https://slsa.dev/provenance/v1"}}"#;
        const TRUSTED_PUBLISHER: &str = r#"{"id": "github", "oidcConfigId": "oidc:1234"}"#;

        assert_eq!(trust_evidence(r#"{}"#), TrustEvidence::None);
        assert_eq!(trust_evidence(r#"{"_npmUser": {"name": "foo", "email": "foo@example.org"}}"#), TrustEvidence::None);
        assert_eq!(trust_evidence(r#"{"dist": {"attestations": {"url": "https://example.org"}}}"#), TrustEvidence::None);
        assert_eq!(trust_evidence(r#"{"dist": {"attestations": {"provenance": null}}}"#), TrustEvidence::None);

        assert_eq!(trust_evidence(&format!(r#"{{"dist": {{"attestations": {PROVENANCE}}}}}"#)), TrustEvidence::Provenance);

        // Like pnpm, we only trust the trusted publishers that come with provenance
        assert_eq!(trust_evidence(&format!(r#"{{"_npmUser": {{"trustedPublisher": {TRUSTED_PUBLISHER}}}}}"#)), TrustEvidence::None);
        assert_eq!(trust_evidence(&format!(r#"{{"_npmUser": {{"trustedPublisher": {TRUSTED_PUBLISHER}}}, "dist": {{"attestations": {PROVENANCE}}}}}"#)), TrustEvidence::TrustedPublisher);

        assert_eq!(trust_evidence(r#"{"_npmUser": {"approver": {"name": "foo", "email": "foo@example.org"}}}"#), TrustEvidence::StagedPublish);
        assert_eq!(trust_evidence(&format!(r#"{{"_npmUser": {{"trustedPublisher": {TRUSTED_PUBLISHER}, "approver": {{"name": "foo"}}}}, "dist": {{"attestations": {PROVENANCE}}}}}"#)), TrustEvidence::StagedPublish);
    }

    #[test]
    pub fn should_read_malformed_trust_evidence_as_missing() {
        use crate::npm::TrustEvidence;

        assert_eq!(trust_evidence(r#"{"_npmUser": "foo <foo@example.org>", "dist": {"attestations": {"provenance": {}}}}"#), TrustEvidence::Provenance);
        assert_eq!(trust_evidence(r#"{"_npmUser": {"approver": {}}, "dist": "https://example.org"}"#), TrustEvidence::StagedPublish);
        assert_eq!(trust_evidence(r#"{"dist": {"attestations": [1, 2]}}"#), TrustEvidence::None);
        assert_eq!(trust_evidence(r#"[]"#), TrustEvidence::None);
    }

    #[test]
    pub fn should_find_the_strongest_trust_evidence_published_before_a_version() {
        use chrono::{DateTime, Utc};
        use crate::npm::{TrustEvidence, TrustHistory};

        let day = |day: u32| -> DateTime<Utc> {
            format!("2025-01-{day:02}T00:00:00Z").parse().unwrap()
        };

        let history = TrustHistory::new([
            (version("1.0.0"), day(1), TrustEvidence::Provenance),
            (version("1.1.0"), day(2), TrustEvidence::TrustedPublisher),
            (version("1.1.1"), day(3), TrustEvidence::TrustedPublisher),
            (version("1.2.0"), day(4), TrustEvidence::Provenance),
            (version("2.0.0-beta.1"), day(5), TrustEvidence::StagedPublish),
            (version("1.3.0"), day(6), TrustEvidence::None),
        ]);

        // Only the versions published strictly before count
        assert_eq!(history.strongest_before(&day(1), false), None);
        assert_eq!(history.strongest_before(&day(2), false), Some((TrustEvidence::Provenance, &version("1.0.0"))));

        // The latest version with the strongest evidence is the one reported
        assert_eq!(history.strongest_before(&day(4), false), Some((TrustEvidence::TrustedPublisher, &version("1.1.1"))));
        assert_eq!(history.strongest_before(&day(7), false), Some((TrustEvidence::TrustedPublisher, &version("1.1.1"))));

        // Prereleases only count when asked to
        assert_eq!(history.strongest_before(&day(6), true), Some((TrustEvidence::StagedPublish, &version("2.0.0-beta.1"))));
        assert_eq!(history.strongest_before(&day(5), true), Some((TrustEvidence::TrustedPublisher, &version("1.1.1"))));
    }

    #[test]
    pub fn should_find_no_trust_evidence_in_packages_without_any() {
        use crate::npm::{TrustEvidence, TrustHistory};

        let history = TrustHistory::new([
            (version("1.0.0"), "2025-01-01T00:00:00Z".parse().unwrap(), TrustEvidence::None),
        ]);

        assert_eq!(history.strongest_before(&"2026-01-01T00:00:00Z".parse().unwrap(), true), None);
    }

    #[test]
    pub fn should_skip_invalid_packument_times() {
        #[serde_with::serde_as]
        #[derive(serde::Deserialize)]
        struct Times {
            #[serde_as(as = "serde_with::MapSkipError<crate::npm::PackumentVersion, _>")]
            time: std::collections::BTreeMap<zpm_semver::Version, String>,
        }

        let data: Times
            = zpm_parsers::JsonDocument::hydrate_from_slice(br#"{"time": {"created": "a", "1.0": "b", "1.0.0": "c", "2.0.0": 42}}"#).unwrap();

        assert_eq!(data.time.into_iter().collect::<Vec<_>>(), vec![
            (version("1.0.0"), "c".to_string()),
        ]);
    }
}
