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
use tokio::sync::OnceCell;
use zpm_primitives::CargoVersion;
use zpm_utils::{FromFileString, Path, ToFileString};

use crate::{
    error::Error,
    install::InstallContext,
    metadata_cache::{CachedMetadataDisk, get_response_time, read_stored_metadata, write_cache_to_disk},
};

/// The source Cargo records the crates of crates.io with in `Cargo.lock`,
/// whichever protocol and mirror they're downloaded through.
pub const CRATES_IO_SOURCE: &str = "registry+https://github.com/rust-lang/crates.io-index";

/// Changes whenever what the disk cache holds for the index does, so that
/// builds with different layouts don't read each other's entries.
const INDEX_CACHE_LAYOUT: &str = "v1";

/// The index versions of the entry format this client understands: 1, and
/// 2 for the entries with `features2`. Cargo ignores the others.
const MAX_INDEX_ENTRY_VERSION: u32 = 2;

/// The address of the sparse index crates.io is read from, as given by the
/// `cargoRegistryServer` setting. Cargo writes it with a `sparse+` prefix,
/// which is accepted as well.
pub fn registry_url(context: &InstallContext<'_>) -> String {
    let project
        = context.project
            .expect("The project is required for resolving crates");

    normalize_registry_url(&project.config.settings.cargo_registry_server.value)
}

pub fn normalize_registry_url(url: &str) -> String {
    let url
        = url.strip_prefix("sparse+").unwrap_or(url);

    match url.ends_with('/') {
        true => url.to_string(),
        false => format!("{}/", url),
    }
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

    #[serde(default)]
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

/// Older entries write `null` for normal dependencies.
fn deserialize_kind<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<DependencyKind, D::Error> {
    Ok(Option::<DependencyKind>::deserialize(deserializer)?.unwrap_or_default())
}

impl IndexDependency {
    /// The name of the crate the dependency is on.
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

/// The index files and configs read during this command, by URL. A crate
/// missing from the index is remembered as `None`.
static INDEX_CACHE: LazyLock<DashMap<String, Arc<OnceCell<Option<Bytes>>>>>
    = LazyLock::new(DashMap::new);

fn cache_file_path(global_folder: &Path, url: &str) -> Path {
    let url_hash
        = hex::encode(Sha256::digest(url.as_bytes()));

    global_folder
        .with_join_str("metadata/cargo")
        .with_join_str(INDEX_CACHE_LAYOUT)
        .with_join_str(&format!("{}.bin", url_hash))
}

/// Where a document comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// The registry, during this command.
    Registry,

    /// The disk cache, without asking the registry whether it's current.
    DiskCache,
}

/// Gets a document of the index from the registry, revalidating the disk
/// cache entry when there's one. With `prefer_cache`, or when the network
/// is disabled, the disk cache entry is used as-is. Returns `None` when
/// the registry doesn't have the document.
async fn fetch_document(context: &InstallContext<'_>, url: &str, prefer_cache: bool) -> Result<Option<(Bytes, Origin)>, Error> {
    let cell
        = INDEX_CACHE.entry(url.to_string())
            .or_default()
            .clone();

    if let Some(document) = cell.get() {
        return Ok(document.clone().map(|document| (document, Origin::Registry)));
    }

    let project
        = context.project
            .expect("The project is required for resolving crates");

    let cache_file
        = cache_file_path(&project.config.settings.global_folder.value, url);

    let stored = match context.refresh_lockfile {
        true => None,
        false => read_stored_metadata(&cache_file),
    };

    if let Some(stored) = &stored {
        if prefer_cache || !project.http_client.config.is_network_enabled(&Url::parse(url)?) {
            return Ok(Some((stored.metadata.clone(), Origin::DiskCache)));
        }
    }

    let document = cell.get_or_try_init(|| async {
        let mut request
            = project.http_client.get(url)?
                .enable_status_check(false);

        if let Some(stored) = &stored {
            request = request
                .header("if-none-match", stored.etag.as_deref())
                .header("if-modified-since", stored.last_modified.as_deref());
        }

        let request_time
            = Utc::now();

        let (response, body)
            = request.send_bytes().await?;

        // Cargo reads all three as "not in the index"
        if matches!(response.status().as_u16(), 404 | 410 | 451) {
            return Ok(None);
        }

        let fetched_at
            = get_response_time(response.headers(), request_time).timestamp_millis();

        let header = |name: &str| response.headers().get(name)
            .and_then(|value| value.to_str().ok())
            .map(|value| value.to_string());

        let etag
            = header("etag");
        let last_modified
            = header("last-modified");

        let body = match (response.status().as_u16(), stored) {
            (304, Some(stored)) => stored.metadata.clone(),
            _ => {
                response.error_for_status()?;
                body
            },
        };

        let entry = CachedMetadataDisk {
            metadata: body.to_vec(),
            etag,
            last_modified,
            fetched_at,
        };

        match &context.background_writes {
            Some(background_writes) => background_writes.track(move || write_cache_to_disk(&cache_file, &entry)),
            None => write_cache_to_disk(&cache_file, &entry),
        }

        Ok::<_, Error>(Some(body))
    }).await?;

    Ok(document.clone().map(|document| (document, Origin::Registry)))
}

/// The index files parsed during this command, by URL and origin.
static INDEX_FILES: LazyLock<DashMap<(String, bool), Arc<IndexFile>>>
    = LazyLock::new(DashMap::new);

/// The index file of a crate. Given the version a lockfile names, the disk
/// cache entry is used as-is when it lists it.
pub async fn fetch_index_file(context: &InstallContext<'_>, name: &str, known_version: Option<&CargoVersion>) -> Result<Arc<IndexFile>, Error> {
    let url
        = format!("{}{}", registry_url(context), index_path(name));

    let fresh_key
        = (url.clone(), true);
    let cached_key
        = (url.clone(), false);

    if let Some(index_file) = INDEX_FILES.get(&fresh_key) {
        return Ok(index_file.clone());
    }

    let known_version
        = known_version.filter(|_| !context.refresh_lockfile);

    if let Some(version) = known_version {
        if let Some(index_file) = INDEX_FILES.get(&cached_key).filter(|index_file| index_file.version(version).is_some()) {
            return Ok(index_file.clone());
        }

        if let Some((document, origin)) = fetch_document(context, &url, true).await? {
            let index_file
                = Arc::new(IndexFile::parse(&document));

            let is_enough
                = origin == Origin::Registry || index_file.version(version).is_some();

            INDEX_FILES.insert((url.clone(), origin == Origin::Registry), index_file.clone());

            if is_enough {
                return Ok(index_file);
            }
        }
    }

    let (document, origin)
        = fetch_document(context, &url, false).await?
            .ok_or_else(|| Error::CrateNotFound(name.to_string()))?;

    let index_file
        = Arc::new(IndexFile::parse(&document));

    INDEX_FILES.insert((url, origin == Origin::Registry), index_file.clone());

    Ok(index_file)
}

/// The `config.json` of the index.
pub async fn fetch_index_config(context: &InstallContext<'_>) -> Result<IndexConfig, Error> {
    let registry
        = registry_url(context);

    let document
        = fetch_document(context, &format!("{}config.json", registry), true).await?
            .map(|(document, _)| document)
            .ok_or_else(|| Error::InvalidCargoIndex(registry.clone(), "missing config.json".to_string()))?;

    let config: IndexConfig
        = serde_json::from_slice(&document)
            .map_err(|err| Error::InvalidCargoIndex(registry.clone(), err.to_string()))?;

    if config.auth_required {
        return Err(Error::InvalidCargoIndex(registry, "authenticated registries aren't supported yet".to_string()));
    }

    Ok(config)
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
