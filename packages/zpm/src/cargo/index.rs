//! A client for Cargo's sparse registry protocol (RFC 2789): the index
//! file of each crate, which lists all its versions with their
//! dependencies, features and checksum, and the `config.json` telling
//! where the `.crate` archives are downloaded from.
//!
//! Index files go through the disk cache of the registry responses (cf
//! `metadata_cache`): an install revalidates them with the registry rather
//! than downloading them again, and doesn't ask the registry at all when
//! the cached file already has the version a lockfile names.

use std::{collections::BTreeMap, sync::{Arc, LazyLock}};

use bytes::Bytes;
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use reqwest::Url;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, OnceCell};
use zpm_config::Configuration;
use zpm_primitives::{CargoVersion, EcosystemName, Ident};
use zpm_utils::{FromFileString, Hash64, Path, ToFileString};

use crate::{
    cargo::rust_version::{RustVersion, parse_rust_version},
    error::Error,
    http::HttpClient,
    metadata_cache::{BackgroundWrites, ResponseValidators, StoredMetadata, read_stored_metadata, write_cache},
    registry_policy::RegistryPolicy,
};

/// The index of crates.io itself, ie. the default `cargoRegistryServer`.
pub const CRATES_IO_INDEX: &str = "https://index.crates.io/";

/// The source Cargo records the crates of crates.io with in `Cargo.lock`,
/// whichever protocol and mirror they're downloaded through.
pub const CRATES_IO_SOURCE: &str = "registry+https://github.com/rust-lang/crates.io-index";

/// The git index of crates.io, as the index entries name it when they
/// depend on another registry.
pub const CRATES_IO_GIT_INDEX: &str = "https://github.com/rust-lang/crates.io-index";

/// Changes whenever what the disk cache holds for the index does, so that
/// builds with different layouts don't read each other's entries.
const INDEX_CACHE_LAYOUT: &str = "v1";

/// The index versions of the entry format this client understands: 1, and
/// 2 for the entries with `features2`. Cargo ignores the others.
const MAX_INDEX_ENTRY_VERSION: u32 = 2;

/// The address of a sparse index, as given by the `cargoRegistryServer`
/// setting. Cargo writes it with a `sparse+` prefix, which is accepted as
/// well.
pub fn normalize_registry_url(url: &str) -> String {
    let url
        = url.strip_prefix("sparse+").unwrap_or(url);

    match url.ends_with('/') {
        true => url.to_string(),
        false => format!("{}/", url),
    }
}

/// Whether a `registryFilter` designates the given index. Like for the
/// other ecosystems, the filter is either its URL or the same one without
/// its protocol.
fn registry_filter_matches(filter: &str, registry: &str) -> bool {
    let filter
        = normalize_registry_url(filter.trim());

    let without_protocol
        = |url: &str| url.split_once("//").map(|(_, rest)| rest.to_string());

    match filter.starts_with("//") {
        true => without_protocol(&filter) == without_protocol(registry),
        false => filter == registry,
    }
}

/// The time from which on the versions of a crate are too recent to be
/// installed (cf `cargoMinimalAgeGate`), if any.
pub fn get_publication_cutoff(config: &Configuration, crate_name: &Ident) -> Option<DateTime<Utc>> {
    let registry
        = normalize_registry_url(&config.settings.cargo_registry_server.value);

    let gate = RegistryPolicy::new(config, EcosystemName::Cargo, registry_filter_matches).for_request(
        &registry,
        Some(crate_name),
        config.settings.cargo_minimal_age_gate.value,
        |rule| rule.cargo_minimal_age_gate.value,
        |rule| rule.cargo_minimal_age_gate.value,
    );

    if gate.is_zero() {
        return None;
    }

    Some(Utc::now() - chrono::Duration::from_std(gate).ok()?)
}

pub struct IndexClient<'a> {
    pub http_client: &'a HttpClient,

    /// The address of the sparse index (cf `normalize_registry_url`)
    pub registry_url: String,

    /// Where the disk cache of the index is
    pub global_folder: &'a Path,

    /// Whether to leave the disk cache aside (`--refresh-lockfile`)
    pub refresh: bool,

    pub background_writes: Option<&'a BackgroundWrites>,
}

impl IndexClient<'_> {
    /// The end of the name of the archives in the cache. The locators don't
    /// tell which registry the crates are from, but the archive that one of
    /// them has for a crate mustn't be used by the projects reading another
    /// one.
    pub fn archive_extension(&self) -> String {
        match self.registry_url == CRATES_IO_INDEX {
            true => ".zip".to_string(),
            false => format!("-{}.zip", Hash64::from_data(self.registry_url.as_bytes()).short()),
        }
    }
}

fn is_valid_crate_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The folders a crate's index file is in, from its lowercased name:
/// `1/`, `2/`, `3/<first letter>/` for the names of one to three letters,
/// `<first two>/<next two>/` for the others. The `{prefix}` of download
/// URLs is the same, without the trailing slash.
fn index_prefix(name: &str) -> String {
    match name.len() {
        1 => "1".to_string(),
        2 => "2".to_string(),
        3 => format!("3/{}", &name[..1]),
        _ => format!("{}/{}", &name[..2], &name[2..4]),
    }
}

pub fn index_path(name: &str) -> String {
    let name
        = name.to_ascii_lowercase();

    format!("{}/{}", index_prefix(&name), name)
}

/// The `config.json` at the root of a sparse index.
#[derive(Clone, Debug, Deserialize)]
pub struct IndexConfig {
    /// Where the archives are downloaded from: a URL template using the
    /// `{crate}`, `{version}`, `{prefix}`, `{lowerprefix}` and
    /// `{sha256-checksum}` markers, or the URL the
    /// `/<crate>/<version>/download` paths are relative to when it uses
    /// none of them.
    pub dl: String,

    #[serde(rename = "auth-required", default)]
    pub auth_required: bool,
}

impl IndexConfig {
    pub fn download_url(&self, name: &str, version: &CargoVersion, checksum: &str) -> String {
        const MARKERS: &[&str] = &["{crate}", "{version}", "{prefix}", "{lowerprefix}", "{sha256-checksum}"];

        if !MARKERS.iter().any(|marker| self.dl.contains(marker)) {
            return format!("{}/{}/{}/download", self.dl.trim_end_matches('/'), name, version.to_file_string());
        }

        // Only the case of the crate name differs between the two
        // prefixes; index paths are always the lowercased one
        let prefix
            = index_prefix(name);

        self.dl
            .replace("{crate}", name)
            .replace("{version}", &version.to_file_string())
            .replace("{prefix}", &prefix)
            .replace("{lowerprefix}", &prefix.to_ascii_lowercase())
            .replace("{sha256-checksum}", checksum)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DependencyKind {
    #[default]
    Normal,
    Build,
    Dev,
}

/// A dependency, as the index lists it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct IndexDependency {
    /// The name the crate refers to the dependency by: the one of the
    /// dependency, unless it's renamed (cf `package`).
    pub name: String,

    pub req: String,

    #[serde(default, deserialize_with = "deserialize_features")]
    pub features: Vec<String>,

    #[serde(default)]
    pub optional: bool,

    #[serde(default = "default_true")]
    pub default_features: bool,

    /// The `cfg(...)` expression or target triple the dependency is
    /// restricted to.
    #[serde(default)]
    pub target: Option<String>,

    #[serde(default, deserialize_with = "deserialize_kind")]
    pub kind: DependencyKind,

    /// The index of the dependency, when it isn't the one of the crate.
    #[serde(default)]
    pub registry: Option<String>,

    /// The name of the dependency, when the crate renames it.
    #[serde(default)]
    pub package: Option<String>,
}

fn default_true() -> bool {
    true
}

/// Some older entries list an empty feature, which Cargo ignores as well.
fn deserialize_features<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let mut features
        = Vec::<String>::deserialize(deserializer)?;

    features.retain(|feature| !feature.is_empty());

    Ok(features)
}

/// Older entries write `null` for normal dependencies.
fn deserialize_kind<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<DependencyKind, D::Error> {
    Ok(Option::<DependencyKind>::deserialize(deserializer)?.unwrap_or_default())
}

impl IndexDependency {
    pub fn crate_name(&self) -> &str {
        self.package.as_deref().unwrap_or(&self.name)
    }
}

/// A version of a crate, as the index lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexEntry {
    pub name: String,
    pub version: CargoVersion,
    pub dependencies: Vec<IndexDependency>,

    /// The sha256 of the `.crate` archive, in hexadecimal.
    pub checksum: String,

    /// The features of the crate, those of `features2` included (they're
    /// apart so that the Cargo versions not supporting their syntax skip
    /// them).
    pub features: BTreeMap<String, Vec<String>>,

    pub yanked: bool,
    pub links: Option<String>,
    pub rust_version: Option<String>,

    /// When the version was published; only the recent entries have it.
    pub published_at: Option<DateTime<Utc>>,
}

impl IndexEntry {
    /// How many of the given versions of Rust can compile this one. All of
    /// them, for the crates that don't tell.
    pub fn supported_rust_versions(&self, rust_versions: &[RustVersion]) -> usize {
        let Some(required) = self.rust_version.as_deref().and_then(parse_rust_version) else {
            return rust_versions.len();
        };

        rust_versions.iter()
            .filter(|rust_version| rust_version.0 == required.0 && **rust_version >= required)
            .count()
    }
}

#[derive(Deserialize)]
struct RawIndexEntry {
    name: String,
    vers: String,
    #[serde(default)]
    deps: Vec<IndexDependency>,
    cksum: String,
    #[serde(default)]
    features: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    features2: Option<BTreeMap<String, Vec<String>>>,
    #[serde(default)]
    yanked: bool,
    #[serde(default)]
    links: Option<String>,
    #[serde(default = "default_entry_version")]
    v: u32,
    #[serde(default)]
    rust_version: Option<String>,
    #[serde(default)]
    pubtime: Option<String>,
}

fn default_entry_version() -> u32 {
    1
}

/// The index file of a crate: one JSON document per line, one line per
/// version.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexFile {
    pub entries: Vec<IndexEntry>,
}

impl IndexFile {
    /// Like Cargo, skips the lines it can't read rather than failing on
    /// them: they're versions from a newer format, or that the registry
    /// shouldn't have accepted.
    pub fn parse(data: &[u8]) -> IndexFile {
        let entries = data.split(|byte| *byte == b'\n')
            .filter(|line| !line.iter().all(|byte| byte.is_ascii_whitespace()))
            .filter_map(|line| serde_json::from_slice::<RawIndexEntry>(line).ok())
            .filter(|raw| raw.v <= MAX_INDEX_ENTRY_VERSION)
            .filter_map(|raw| {
                let version
                    = CargoVersion::from_file_string(&raw.vers).ok()?;

                let mut features
                    = raw.features;

                features.extend(raw.features2.unwrap_or_default());

                let published_at = raw.pubtime.as_deref()
                    .and_then(|pubtime| DateTime::parse_from_rfc3339(pubtime).ok())
                    .map(|pubtime| pubtime.with_timezone(&Utc));

                Some(IndexEntry {
                    name: raw.name,
                    version,
                    dependencies: raw.deps,
                    checksum: raw.cksum.to_ascii_lowercase(),
                    features,
                    yanked: raw.yanked,
                    links: raw.links,
                    rust_version: raw.rust_version,
                    published_at,
                })
            })
            .collect();

        IndexFile {entries}
    }

    pub fn version(&self, version: &CargoVersion) -> Option<&IndexEntry> {
        self.entries.iter()
            .find(|entry| &entry.version == version)
    }
}

fn cache_file_path(global_folder: &Path, url: &str) -> Path {
    let url_hash
        = hex::encode(Sha256::digest(url.as_bytes()));

    global_folder
        .with_join_str("metadata/cargo")
        .with_join_str(INDEX_CACHE_LAYOUT)
        .with_join_str(&format!("{}.bin", url_hash))
}

/// Gets a document of the index from the registry, revalidating the disk
/// cache entry it has for it, if any. Returns `None` when the registry
/// doesn't have the document.
async fn fetch_document(client: &IndexClient<'_>, url: &str, cache_file: Path, stored: Option<StoredMetadata>) -> Result<Option<Bytes>, Error> {
    let mut request
        = client.http_client.get(url)?
            .enable_status_check(false);

    if let Some(stored) = &stored {
        request = stored.revalidate(request);
    }

    let request_time
        = Utc::now();

    let (response, body)
        = request.send_bytes().await?;

    // Cargo reads all three as "not in the index"
    if matches!(response.status().as_u16(), 404 | 410 | 451) {
        return Ok(None);
    }

    let validators
        = ResponseValidators::of(&response, request_time);

    let (body, validators) = match (response.status().as_u16(), stored) {
        (304, Some(stored)) => {
            let validators
                = validators.or_stored(&stored);

            (stored.metadata, validators)
        },

        _ => {
            response.error_for_status()?;
            (body, validators)
        },
    };

    let entry_body
        = body.to_vec();

    write_cache(client.background_writes, cache_file, move || validators.into_entry(entry_body));

    Ok(Some(body))
}

fn read_stored_document(client: &IndexClient<'_>, cache_file: &Path) -> Option<StoredMetadata> {
    match client.refresh {
        true => None,
        false => read_stored_metadata(cache_file),
    }
}

/// An index file read during this command.
struct CachedIndexFile {
    /// None when the crate isn't in the index
    file: Option<Arc<IndexFile>>,

    /// Whether the registry got asked for the file, rather than it being
    /// read from the disk cache only
    is_current: bool,
}

/// The index files read during this command, by URL. Each is behind a lock
/// for the tasks wanting the same file to wait for the first one to get it.
static INDEX_FILES: LazyLock<DashMap<String, Arc<Mutex<Option<CachedIndexFile>>>>>
    = LazyLock::new(DashMap::new);

/// The index file of a crate. Given the version a lockfile names, the disk
/// cache entry is used without asking the registry when it lists it.
pub async fn fetch_index_file(client: &IndexClient<'_>, name: &str, known_version: Option<&CargoVersion>) -> Result<Arc<IndexFile>, Error> {
    let index_file
        = load_index_file(client, name, known_version).await?
            .ok_or_else(|| Error::CrateNotFound(name.to_string()))?;

    // The paths of the index are in lowercase, unlike the names, which Cargo
    // wants to be exactly the ones that got published
    match index_file.entries.iter().find(|entry| entry.name != name) {
        Some(entry) => Err(Error::MisspelledCrate(name.to_string(), entry.name.clone())),
        None => Ok(index_file),
    }
}

async fn load_index_file(client: &IndexClient<'_>, name: &str, known_version: Option<&CargoVersion>) -> Result<Option<Arc<IndexFile>>, Error> {
    // The name may come from anywhere, and the registry wouldn't have any
    // other one; the path of its index file only makes sense for those
    if !is_valid_crate_name(name) {
        return Ok(None);
    }

    let url
        = format!("{}{}", client.registry_url, index_path(name));

    let slot
        = INDEX_FILES.entry(url.clone()).or_default().clone();
    let mut slot
        = slot.lock().await;

    let known_version
        = known_version.filter(|_| !client.refresh);
    let has_known_version = |file: &Option<Arc<IndexFile>>| {
        known_version.is_some_and(|version| file.as_ref().is_some_and(|file| file.version(version).is_some()))
    };

    if let Some(cached) = slot.as_ref() {
        if cached.is_current || has_known_version(&cached.file) {
            return Ok(cached.file.clone());
        }
    }

    let cache_file
        = cache_file_path(client.global_folder, &url);
    let stored
        = read_stored_document(client, &cache_file);

    // The disk cache entry is enough when it has the version a lockfile
    // names, or when the registry can't be asked; it was already read if
    // there's a file for this command, which then wasn't enough
    let is_offline
        = !client.http_client.config.is_network_enabled(&Url::parse(&url)?);

    if let Some(stored) = stored.as_ref().filter(|_| slot.is_none() && (known_version.is_some() || is_offline)) {
        let file
            = Some(Arc::new(IndexFile::parse(&stored.metadata)));

        if has_known_version(&file) || is_offline {
            *slot = Some(CachedIndexFile {file: file.clone(), is_current: false});
            return Ok(file);
        }
    }

    let file
        = fetch_document(client, &url, cache_file, stored).await?
            .map(|document| Arc::new(IndexFile::parse(&document)));

    *slot = Some(CachedIndexFile {file: file.clone(), is_current: true});

    Ok(file)
}

/// The `config.json` files read during this command, by URL.
static INDEX_CONFIGS: LazyLock<DashMap<String, Arc<OnceCell<IndexConfig>>>>
    = LazyLock::new(DashMap::new);

pub async fn fetch_index_config(client: &IndexClient<'_>) -> Result<IndexConfig, Error> {
    let url
        = format!("{}config.json", client.registry_url);

    let cell
        = INDEX_CONFIGS.entry(url.clone()).or_default().clone();

    let config = cell.get_or_try_init(|| async {
        let invalid
            = |reason: &str| Error::InvalidCargoIndex(client.registry_url.clone(), reason.to_string());

        let cache_file
            = cache_file_path(client.global_folder, &url);
        let stored
            = read_stored_document(client, &cache_file);

        let document = match stored {
            Some(stored) if !client.http_client.config.is_network_enabled(&Url::parse(&url)?) => Some(stored.metadata),
            stored => fetch_document(client, &url, cache_file, stored).await?,
        };

        let config: IndexConfig
            = serde_json::from_slice(&document.ok_or_else(|| invalid("missing config.json"))?)
                .map_err(|err| invalid(&err.to_string()))?;

        if config.auth_required {
            return Err(invalid("authenticated registries aren't supported yet"));
        }

        Ok::<_, Error>(config)
    }).await?;

    Ok(config.clone())
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case("a", "1/a")]
    #[case("ab", "2/ab")]
    #[case("abc", "3/a/abc")]
    #[case("cargo", "ca/rg/cargo")]
    #[case("Serde_JSON", "se/rd/serde_json")]
    fn test_index_path(#[case] name: &str, #[case] expected: &str) {
        assert_eq!(index_path(name), expected);
    }

    #[rstest]
    #[case("https://index.crates.io/", "https://index.crates.io/")]
    #[case("https://index.crates.io", "https://index.crates.io/")]
    #[case("sparse+https://index.crates.io/", "https://index.crates.io/")]
    fn test_registry_url(#[case] url: &str, #[case] expected: &str) {
        assert_eq!(normalize_registry_url(url), expected);
    }

    #[rstest]
    #[case("https://static.crates.io/crates", "https://static.crates.io/crates/Serde/1.0.0/download")]
    #[case("https://static.crates.io/crates/", "https://static.crates.io/crates/Serde/1.0.0/download")]
    #[case("https://dl.example/{crate}-{version}.crate", "https://dl.example/Serde-1.0.0.crate")]
    #[case("https://dl.example/{prefix}/{lowerprefix}/{sha256-checksum}", "https://dl.example/Se/rd/se/rd/abc123")]
    fn test_download_url(#[case] dl: &str, #[case] expected: &str) {
        let config
            = IndexConfig {dl: dl.to_string(), auth_required: false};

        assert_eq!(config.download_url("Serde", &CargoVersion::from_file_string("1.0.0").unwrap(), "abc123"), expected);
    }

    #[rstest]
    #[case("https://index.crates.io", true)]
    #[case("sparse+https://index.crates.io/", true)]
    #[case("//index.crates.io", true)]
    #[case("https://index.example.org/", false)]
    #[case("//index.example.org/", false)]
    fn test_registry_filter(#[case] filter: &str, #[case] expected: bool) {
        assert_eq!(registry_filter_matches(filter, "https://index.crates.io/"), expected);
    }

    #[test]
    fn test_parse_index_file() {
        let document = br#"
{"name":"foo","vers":"0.1.0","deps":[],"cksum":"AB","features":{},"yanked":false}
{"name":"foo","vers":"1.0.0+meta","deps":[{"name":"bar","req":"^1","features":["std"],"optional":false,"default_features":false,"target":"cfg(unix)","kind":"build","registry":null,"package":null},{"name":"qux","req":"^2","features":[],"optional":true,"default_features":true,"target":null,"kind":null,"registry":null,"package":"real-qux"}],"cksum":"cd","features":{"default":["std"]},"features2":{"extra":["dep:qux"]},"yanked":true,"links":"foo","v":2,"rust_version":"1.70","pubtime":"2026-01-02T03:04:05Z"}
{"name":"foo","vers":"2.0.0","deps":[],"cksum":"ef","features":{},"yanked":false,"v":3}
not json
{"name":"foo","vers":"not a version","deps":[],"cksum":"ef","features":{},"yanked":false}
"#;

        let index_file
            = IndexFile::parse(document);

        assert_eq!(index_file.entries.len(), 2);

        let entry
            = index_file.version(&CargoVersion::from_file_string("1.0.0+meta").unwrap()).unwrap();

        assert_eq!(entry.checksum, "cd");
        assert!(entry.yanked);
        assert_eq!(entry.links.as_deref(), Some("foo"));
        assert_eq!(entry.rust_version.as_deref(), Some("1.70"));
        assert_eq!(entry.published_at, Some(DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z").unwrap().with_timezone(&Utc)));
        assert_eq!(entry.features.keys().collect::<Vec<_>>(), vec!["default", "extra"]);

        assert_eq!(entry.dependencies[0].kind, DependencyKind::Build);
        assert_eq!(entry.dependencies[0].target.as_deref(), Some("cfg(unix)"));
        assert!(!entry.dependencies[0].default_features);
        assert_eq!(entry.dependencies[1].kind, DependencyKind::Normal);
        assert_eq!(entry.dependencies[1].crate_name(), "real-qux");

        assert_eq!(index_file.entries[0].checksum, "ab");
    }
}
