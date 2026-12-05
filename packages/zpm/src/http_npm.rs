use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use bytes::Bytes;
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use regex::{Captures, Regex};
use reqwest::{Response, Url};
use serde::Deserialize;
use sha2::{Sha256, Digest};
use tokio::sync::OnceCell;
use tokio::task::JoinHandle;
use zpm_config::{Configuration, EcosystemFilter, NpmRegistry, NpmScope, NpmTrustPolicy, PackageRule, SourceRule};
use zpm_parsers::JsonDocument;
use zpm_primitives::Ident;
use zpm_utils::{DataType, Path, ToFileString};

use crate::{
    error::Error,
    http::{HttpClient, HttpRequest, HttpResponse},
    manifest::Manifest,
    npm,
    report::{current_report, PromptType},
};

pub struct NpmHttpParams<'a> {
    pub http_client: &'a HttpClient,
    pub registry: &'a str,
    pub path: &'a str,
    pub authorization: Option<&'a str>,
    pub otp: Option<&'a str>,
}

pub enum AuthorizationMode {
    RespectConfiguration,
    AlwaysAuthenticate,
    NeverAuthenticate,
    BestEffort,
}

fn normalize_registry_url(registry: &str) -> &str {
    registry.trim_end_matches('/')
}

fn ecosystem_matches(filter: Option<EcosystemFilter>, ecosystem: EcosystemFilter) -> bool {
    filter.map_or(true, |filter| filter == ecosystem)
}

fn package_rule_matches(rule: &PackageRule, ecosystem: EcosystemFilter, ident: Option<&Ident>) -> bool {
    ecosystem_matches(rule.ecosystem_filter.value, ecosystem)
        && rule.package_filter.value.as_ref().map_or(true, |filter| {
            ident.map_or(false, |ident| filter.check(ident))
        })
}

fn source_rule_matches(rule: &SourceRule, ecosystem: EcosystemFilter, registry: &str) -> bool {
    ecosystem_matches(rule.ecosystem_filter.value, ecosystem)
        && rule.registry_filter.value.as_ref().map_or(true, |filter| {
            registry_key_matches(filter, registry)
        })
}

fn legacy_scope_settings<'a>(config: &'a Configuration, ident: Option<&Ident>) -> Option<&'a NpmScope> {
    let scope = ident?.scope()?;
    config.settings.npm_scopes.get(scope.strip_prefix('@').unwrap_or(scope))
}

/// Returns the registry URL without its protocol (`https://host/path` becomes
/// `//host/path`), or `None` if it doesn't start with one. Mirrors the
/// `/^[a-z]+:/` substitution Berry applies in `getRegistryConfiguration`.
fn strip_registry_protocol(registry: &str) -> Option<&str> {
    let (protocol, rest)
        = registry.split_once(':')?;

    let is_protocol
        = !protocol.is_empty() && protocol.bytes().all(|byte| byte.is_ascii_lowercase());

    is_protocol.then_some(rest)
}

/// Returns, in their original order, the `npmRegistries` keys that apply to
/// the given registry, best match first. Trailing slashes are ignored on both
/// sides. Like in Berry, keys spelled as the registry URL come first; the
/// protocol-less `//host/path` keys (npm's own `.npmrc` style) come after
/// them and apply whatever the protocol of the registry.
pub fn matching_registry_keys<'a, I: IntoIterator<Item = &'a str>>(keys: I, registry: &str) -> Vec<&'a str> {
    let keys
        = keys.into_iter().collect::<Vec<_>>();

    let normalized_registry
        = normalize_registry_url(registry);

    let protocol_less_registry
        = strip_registry_protocol(normalized_registry);

    let exact_keys = keys.iter()
        .filter(|key| normalize_registry_url(key) == normalized_registry);

    let protocol_less_keys = keys.iter()
        .filter(|key| Some(normalize_registry_url(key)) == protocol_less_registry);

    let mut result
        = Vec::new();

    // Prefer the key spelled exactly like the registry, so that duplicated
    // spellings of the same URL keep resolving as they always did.
    result.extend(keys.iter().filter(|key| **key == registry));
    result.extend(exact_keys.chain(protocol_less_keys).filter(|key| **key != registry));

    result
}

/// Returns whether a registry key (an `npmRegistries` key or a
/// `sourceRules[].registryFilter`) designates the given registry; see
/// `matching_registry_keys` for the accepted forms.
pub fn registry_key_matches(key: &str, registry: &str) -> bool {
    !matching_registry_keys([key], registry).is_empty()
}

/// Returns the `npmRegistries` key whose settings apply to the given registry;
/// see `matching_registry_keys` for the precedence rules.
pub fn find_registry_key<'a, I: IntoIterator<Item = &'a str>>(keys: I, registry: &str) -> Option<&'a str> {
    matching_registry_keys(keys, registry).into_iter().next()
}

fn legacy_registry_settings<'a>(config: &'a Configuration, registry: &str) -> Option<&'a NpmRegistry> {
    let key
        = find_registry_key(config.settings.npm_registries.keys().map(|key| key.as_str()), registry)?;

    config.settings.npm_registries.get(key)
}

fn get_registry_raw<'a>(config: &'a Configuration, ident: Option<&Ident>, publish: bool) -> Result<&'a str, Error> {
    let mut registry
        = config.settings.npm_registry_server.value.as_str();

    if publish {
        if let Some(value) = config.settings.npm_publish_registry.value.as_deref() {
            registry = value;
        }
    }

    if let Some(scope_settings) = legacy_scope_settings(config, ident) {
        if let Some(value) = scope_settings.npm_registry_server.value.as_deref() {
            registry = value;
        }
    }

    if publish {
        if let Some(scope_settings) = legacy_scope_settings(config, ident) {
            if let Some(value) = scope_settings.npm_publish_registry.value.as_deref() {
                registry = value;
            }
        }
    }

    for rule in &config.settings.package_rules {
        if package_rule_matches(rule, EcosystemFilter::Npm, ident) {
            if let Some(value) = rule.npm_registry_server.value.as_deref() {
                registry = value;
            }
        }
    }

    if publish {
        for rule in &config.settings.package_rules {
            if package_rule_matches(rule, EcosystemFilter::Npm, ident) {
                if let Some(value) = rule.npm_publish_registry.value.as_deref() {
                    registry = value;
                }
            }
        }
    }

    Ok(registry)
}

pub fn get_registry_for_ident<'a>(config: &'a Configuration, ident: Option<&Ident>, publish: bool) -> Result<&'a str, Error> {
    let registry
        = get_registry_raw(config, ident, publish)?;

    Ok(normalize_registry_url(registry))
}

pub fn get_publish_registry<'a>(config: &'a Configuration, manifest: &'a Manifest) -> Result<&'a str, Error> {
    match manifest.publish_config.registry.as_deref() {
        Some(registry) => Ok(normalize_registry_url(registry)),
        None => get_registry_for_ident(config, manifest.name.as_ref(), true),
    }
}

pub fn get_registry<'a>(config: &'a Configuration, scope: Option<&str>, publish: bool) -> Result<&'a str, Error> {
    let scoped_ident
        = scope.map(|scope| Ident::new(format!("@{}/*", scope.strip_prefix('@').unwrap_or(scope))));

    get_registry_for_ident(config, scoped_ident.as_ref(), publish)
}

fn get_npm_always_auth(config: &Configuration, registry: &str, ident: Option<&Ident>) -> Option<bool> {
    let mut value
        = None;

    if let Some(registry_settings) = legacy_registry_settings(config, registry) {
        if let Some(next) = registry_settings.npm_always_auth.value {
            value = Some(next);
        }
    }

    if let Some(scope_settings) = legacy_scope_settings(config, ident) {
        if let Some(next) = scope_settings.npm_always_auth.value {
            value = Some(next);
        }
    }

    for rule in &config.settings.source_rules {
        if source_rule_matches(rule, EcosystemFilter::Npm, registry) {
            if let Some(next) = rule.npm_always_auth.value {
                value = Some(next);
            }
        }
    }

    for rule in &config.settings.package_rules {
        if package_rule_matches(rule, EcosystemFilter::Npm, ident) {
            if let Some(next) = rule.npm_always_auth.value {
                value = Some(next);
            }
        }
    }

    value
}

fn get_npm_auth_token<'a>(config: &'a Configuration, registry: &str, ident: Option<&Ident>) -> Option<&'a zpm_utils::Secret<String>> {
    let mut value
        = None;

    if let Some(registry_settings) = legacy_registry_settings(config, registry) {
        if let Some(next) = registry_settings.npm_auth_token.value.as_ref() {
            value = Some(next);
        }
    }

    if let Some(scope_settings) = legacy_scope_settings(config, ident) {
        if let Some(next) = scope_settings.npm_auth_token.value.as_ref() {
            value = Some(next);
        }
    }

    for rule in &config.settings.source_rules {
        if source_rule_matches(rule, EcosystemFilter::Npm, registry) {
            if let Some(next) = rule.npm_auth_token.value.as_ref() {
                value = Some(next);
            }
        }
    }

    for rule in &config.settings.package_rules {
        if package_rule_matches(rule, EcosystemFilter::Npm, ident) {
            if let Some(next) = rule.npm_auth_token.value.as_ref() {
                value = Some(next);
            }
        }
    }

    value
}

fn get_npm_auth_ident<'a>(config: &'a Configuration, registry: &str, ident: Option<&Ident>) -> Option<&'a String> {
    let mut value
        = None;

    if let Some(registry_settings) = legacy_registry_settings(config, registry) {
        if let Some(next) = registry_settings.npm_auth_ident.value.as_ref() {
            value = Some(next);
        }
    }

    if let Some(scope_settings) = legacy_scope_settings(config, ident) {
        if let Some(next) = scope_settings.npm_auth_ident.value.as_ref() {
            value = Some(next);
        }
    }

    for rule in &config.settings.source_rules {
        if source_rule_matches(rule, EcosystemFilter::Npm, registry) {
            if let Some(next) = rule.npm_auth_ident.value.as_ref() {
                value = Some(next);
            }
        }
    }

    for rule in &config.settings.package_rules {
        if package_rule_matches(rule, EcosystemFilter::Npm, ident) {
            if let Some(next) = rule.npm_auth_ident.value.as_ref() {
                value = Some(next);
            }
        }
    }

    value
}

pub fn get_minimal_age_gate(config: &Configuration, registry: &str, ident: &Ident) -> std::time::Duration {
    let mut value
        = config.settings.npm_minimal_age_gate.value;

    if let Some(scope_settings) = legacy_scope_settings(config, Some(ident)) {
        if let Some(next) = scope_settings.npm_minimal_age_gate.value {
            value = next;
        }
    }

    for rule in &config.settings.source_rules {
        if source_rule_matches(rule, EcosystemFilter::Npm, registry) {
            if let Some(next) = rule.npm_minimal_age_gate.value {
                value = next;
            }
        }
    }

    for rule in &config.settings.package_rules {
        if package_rule_matches(rule, EcosystemFilter::Npm, Some(ident)) {
            if let Some(next) = rule.npm_minimal_age_gate.value {
                value = next;
            }
        }
    }

    value
}

pub fn get_trust_policy(config: &Configuration, registry: &str, ident: &Ident) -> NpmTrustPolicy {
    let mut value
        = config.settings.npm_trust_policy.value;

    for rule in &config.settings.source_rules {
        if source_rule_matches(rule, EcosystemFilter::Npm, registry) {
            if let Some(next) = rule.npm_trust_policy.value {
                value = next;
            }
        }
    }

    for rule in &config.settings.package_rules {
        if package_rule_matches(rule, EcosystemFilter::Npm, Some(ident)) {
            if let Some(next) = rule.npm_trust_policy.value {
                value = next;
            }
        }
    }

    value
}

/// Whether the metadata of the package must include the trust evidence of
/// its versions (see `GetPackageMetadataParams::trust_evidence`).
pub fn needs_trust_evidence(config: &Configuration, registry: &str, ident: &Ident) -> bool {
    get_trust_policy(config, registry, ident) != NpmTrustPolicy::Off
}

pub struct GetAuthorizationOptions<'a> {
    pub configuration: &'a Configuration,
    pub http_client: &'a HttpClient,
    pub registry: &'a str,
    pub ident: Option<&'a Ident>,
    pub auth_mode: AuthorizationMode,
    pub allow_oidc: bool,
}

pub fn should_authenticate(options: &GetAuthorizationOptions<'_>) -> bool {
    match options.auth_mode {
        AuthorizationMode::RespectConfiguration => {
            // For scoped packages, always authenticate if credentials are available
            let is_scoped = options.ident
                .map(|ident| ident.scope().is_some())
                .unwrap_or(false);

            if is_scoped {
                return true;
            }

            // For unscoped packages, only authenticate if npmAlwaysAuth is true
            get_npm_always_auth(options.configuration, options.registry, options.ident)
                .unwrap_or(options.configuration.settings.npm_always_auth.value)
        },

        AuthorizationMode::AlwaysAuthenticate | AuthorizationMode::BestEffort => {
            true
        },

        AuthorizationMode::NeverAuthenticate => {
            false
        },
    }
}

pub struct GetIdTokenOptions<'a> {
    pub http_client: &'a HttpClient,
    pub audience: &'a str,
}

fn get_npm_audience(registry: &str) -> Result<String, Error> {
    let registry_url
        = url::Url::parse(registry)?;

    let registry_host
        = registry_url.host_str()
            .expect("\"http:\" URL should have a host");

    Ok(format!("npm:{}", registry_host))
}

pub async fn get_id_token(options: &GetIdTokenOptions<'_>) -> Result<Option<String>, Error> {
    if let Ok(oidc_token) = std::env::var("NPM_ID_TOKEN") {
        return Ok(Some(oidc_token));
    }

    let Ok(actions_id_token_request_url) = std::env::var("ACTIONS_ID_TOKEN_REQUEST_URL") else {
        return Ok(None);
    };

    let Ok(actions_id_token_request_token) = std::env::var("ACTIONS_ID_TOKEN_REQUEST_TOKEN") else {
        return Ok(None);
    };

    let mut actions_id_token_request_url
        = url::Url::parse(&actions_id_token_request_url)?;

    actions_id_token_request_url.query_pairs_mut()
        .append_pair("audience", options.audience);

    let body
        = options.http_client.get(actions_id_token_request_url)?
            .header("authorization", Some(format!("Bearer {}", actions_id_token_request_token)))
            .send_text()
            .await?;

    #[derive(Deserialize)]
    struct ActionsIdTokenResponse {
        value: String,
    }

    let data: ActionsIdTokenResponse
        = JsonDocument::hydrate_from_str(&body)?;

    Ok(Some(data.value))
}

pub fn get_ident_url(ident: &Ident) -> String {
    let (scope, name)
        = ident.split();

    if let Some(scope) = scope {
        format!("{}%2f{}", scope, name)
    } else {
        name.to_string()
    }
}

async fn get_oidc_token(options: &GetAuthorizationOptions<'_>) -> Result<Option<String>, Error> {
    let Some(ident) = options.ident else {
        return Ok(None);
    };

    let id_token
        = get_id_token(&GetIdTokenOptions {
            http_client: options.http_client,
            audience: &get_npm_audience(&options.registry)?,
        }).await?;

    let Some(id_token) = id_token else {
        return Ok(None);
    };

    let response
        = options.http_client.post(format!("{}/-/npm/v1/oidc/token/exchange/package/{}", options.registry, get_ident_url(ident)))?
            .header("authorization", Some(format!("Bearer {}", id_token)))
            .send()
            .await?;

    #[derive(Deserialize)]
    struct OidcTokenResponse {
        token: String,
    }

    let body
        = response.text().await?;

    let data: OidcTokenResponse
        = JsonDocument::hydrate_from_str(&body)?;

    Ok(Some(data.token))
}

/// Returns whether authentication is strictly required (should error if not configured).
/// This is different from should_authenticate, which returns whether auth should be sent if available.
fn is_auth_strictly_required(options: &GetAuthorizationOptions<'_>) -> bool {
    match options.auth_mode {
        AuthorizationMode::AlwaysAuthenticate => true,

        AuthorizationMode::RespectConfiguration => {
            // For scoped packages, auth is preferred but not strictly required
            // (the server may accept anonymous requests for public packages)
            let is_scoped = options.ident
                .map(|ident| ident.scope().is_some())
                .unwrap_or(false);

            if is_scoped {
                return false;
            }

            // For unscoped packages, npmAlwaysAuth=true means auth is strictly required
            get_npm_always_auth(options.configuration, options.registry, options.ident)
                .unwrap_or(options.configuration.settings.npm_always_auth.value)
        },

        AuthorizationMode::BestEffort | AuthorizationMode::NeverAuthenticate => false,
    }
}

pub async fn get_authorization(options: &GetAuthorizationOptions<'_>) -> Result<Option<String>, Error> {
    let should_authenticate
        = should_authenticate(options);

    if !should_authenticate {
        return Ok(None);
    }

    let auth_token
        = get_npm_auth_token(options.configuration, options.registry, options.ident)
            .or_else(|| options.configuration.settings.npm_auth_token.value.as_ref());

    if let Some(auth_token) = auth_token {
        return Ok(Some(format!("Bearer {}", auth_token.value)));
    }

    let auth_ident
        = get_npm_auth_ident(options.configuration, options.registry, options.ident)
            .or_else(|| options.configuration.settings.npm_auth_ident.value.as_ref());

    if let Some(auth_ident) = auth_ident {
        if auth_ident.contains(':') {
            return Ok(Some(format!("Basic {}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, auth_ident.as_bytes()))));
        } else {
            return Ok(Some(format!("Basic {}", auth_ident)));
        }
    }

    if options.allow_oidc {
        let oidc_token
            = get_oidc_token(options).await?;

        if let Some(oidc_token) = oidc_token {
            return Ok(Some(format!("Bearer {}", oidc_token)));
        }
    }

    // If auth is strictly required but no credentials were found, error
    if is_auth_strictly_required(options) {
        return Err(Error::AuthenticationError(
            "No authentication configured for request".to_string()
        ));
    }

    Ok(None)
}

pub async fn get(params: &NpmHttpParams<'_>) -> Result<Bytes, Error> {
    let url
        = format!("{}{}", params.registry, params.path);

    let bytes = match params.authorization {
        Some(authorization) => {
            let (response, bytes) = params.http_client.get(&url)?
                .header("authorization", Some(authorization))
                .enable_status_check(false)
                .send_bytes().await?;

            let response
                = handle_invalid_authentication_error(params, response).await?;

            response.error_for_status()?;
            bytes
        },

        None => {
            params.http_client.cached_get(&url).await?
        },
    };

    Ok(bytes)
}

/// Fetch a response without retaining its body in the process-wide HTTP
/// cache. Package archives are already deduplicated by the install fetch map
/// and can be released as soon as they have been converted into cache zips.
pub async fn get_uncached(params: &NpmHttpParams<'_>) -> Result<Bytes, Error> {
    let url
        = format!("{}{}", params.registry, params.path);

    let (response, bytes) = params.http_client.get(&url)?
        .header("authorization", params.authorization)
        .enable_status_check(false)
        .send_bytes().await?;

    let response = if params.authorization.is_some() {
        handle_invalid_authentication_error(params, response).await?
    } else {
        response
    };

    response.error_for_status()?;
    Ok(bytes)
}

const CACHED_VERSION_FIELDS: &[&str] = &[
    "bin",
    "cpu",
    "dependenciesMeta",
    "dependencies",
    "dist",
    "libc",
    "name",
    "optionalDependencies",
    "os",
    "peerDependenciesMeta",
    "peerDependencies",
    "scripts",
    "version",
];

const CACHED_TOP_LEVEL_FIELDS: &[&str] = &[
    "dist-tags",
    "time",
    "versions",
];

/// Changes whenever the layout of `CachedMetadataDisk` does, so that builds
/// with different layouts don't keep overwriting each other's entries.
const METADATA_CACHE_LAYOUT: &str = "fetched-at";

/// The `_npmUser` fields that `npmTrustPolicy` reads (the provenance
/// attestations are part of `dist`, which is always cached). Only the
/// packages under a trust policy keep them, in a cache of their own, so that
/// the cache of the others doesn't grow.
const CACHED_TRUST_EVIDENCE_FIELDS: &[&str] = &[
    "approver",
    "trustedPublisher",
];

static METADATA_CACHE_KEY: LazyLock<String> = LazyLock::new(|| {
    let mut hasher
        = Sha256::new();

    hasher.update(METADATA_CACHE_LAYOUT.as_bytes());

    for field in CACHED_TOP_LEVEL_FIELDS {
        hasher.update(field.as_bytes());
    }

    for field in CACHED_VERSION_FIELDS {
        hasher.update(field.as_bytes());
    }

    hex::encode(&hasher.finalize()[..3])
});

static TRUST_METADATA_CACHE_KEY: LazyLock<String> = LazyLock::new(|| {
    let mut hasher
        = Sha256::new();

    hasher.update(METADATA_CACHE_KEY.as_bytes());

    for field in CACHED_TRUST_EVIDENCE_FIELDS {
        hasher.update(field.as_bytes());
    }

    hex::encode(&hasher.finalize()[..3])
});

fn metadata_cache_key(trust_evidence: bool) -> &'static str {
    match trust_evidence {
        true => TRUST_METADATA_CACHE_KEY.as_str(),
        false => METADATA_CACHE_KEY.as_str(),
    }
}

/// The metadata fetched from the registry during this command (see
/// `get_metadata_cache_key`).
static METADATA_CACHE: LazyLock<DashMap<String, Arc<OnceCell<Bytes>>>>
    = LazyLock::new(DashMap::new);

/// The entries read from the disk cache during this command, keyed by
/// path, so that the descriptors of a package don't each read it.
static STORED_METADATA: LazyLock<DashMap<String, Arc<std::sync::OnceLock<Option<Arc<StoredMetadata>>>>>>
    = LazyLock::new(DashMap::new);

#[derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
struct CachedMetadataDisk {
    metadata: Vec<u8>,
    etag: Option<String>,
    last_modified: Option<String>,
    /// When the registry produced the metadata, in milliseconds since the
    /// epoch, as told by the registry (see `get_response_time`).
    fetched_at: i64,
}

struct StoredMetadata {
    metadata: Bytes,
    etag: Option<String>,
    last_modified: Option<String>,
    fetched_at: DateTime<Utc>,
}

pub struct GetPackageMetadataParams<'a> {
    pub http_client: &'a HttpClient,
    pub registry: &'a str,
    pub ident: &'a Ident,
    pub authorization: Option<&'a str>,
    pub global_folder: &'a Path,
    pub refresh_lockfile: bool,
    /// Whether the metadata must include the trust evidence of the versions
    /// (see `CACHED_TRUST_EVIDENCE_FIELDS`); set it with `needs_trust_evidence`
    /// so that all the requests for a package share the same cache.
    pub trust_evidence: bool,
    /// Offloads the on-disk metadata cache write to a `spawn_blocking`
    /// task; the owner must `drain` before the runtime exits. `None`
    /// falls back to an inline write (slower under parallel fetches,
    /// but safe for one-shot subcommands with no drain point).
    pub background_writes: Option<&'a BackgroundWrites>,
}

/// Tracks `spawn_blocking` cache-write tasks so the install can await
/// them before returning. Without an explicit join, `tokio::main`
/// drops the runtime out from under the writes when the outer future
/// resolves.
#[derive(Default)]
pub struct BackgroundWrites {
    handles: Mutex<Vec<JoinHandle<()>>>,
}

impl BackgroundWrites {
    pub fn new() -> Self {
        Self::default()
    }

    fn track<F>(&self, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let handle = tokio::task::spawn_blocking(f);
        self.handles.lock().unwrap().push(handle);
    }

    pub async fn drain(&self) {
        let handles = std::mem::take(&mut *self.handles.lock().unwrap());
        for handle in handles {
            let _ = handle.await;
        }
    }
}

/// The key of a package in `METADATA_CACHE`. The metadata read from the
/// disk caches only has the fields they keep, so the trust evidence must be
/// requested from the right one.
fn get_metadata_cache_key(params: &GetPackageMetadataParams<'_>) -> String {
    match params.trust_evidence {
        true => format!("{}#trust-evidence", params.ident),
        false => params.ident.to_string(),
    }
}

pub async fn get_package_metadata(params: &GetPackageMetadataParams<'_>) -> Result<Bytes, Error> {
    let cell
        = METADATA_CACHE
            .entry(get_metadata_cache_key(params))
            .or_default()
            .clone();

    let result = cell.get_or_try_init(|| async {
        fetch_metadata_with_disk_cache(params).await
    }).await?;

    Ok(result.clone())
}

/// Returns the metadata of a package without querying the registry, if it
/// was fetched less than `max_age` before `now`: either during this command,
/// or by a previous one (from the disk cache).
///
/// With `max_age` set to the age gate of the package, this metadata lists
/// every version the gate approves at `now`: the versions published since
/// it was fetched are younger than the gate.
pub fn get_recent_package_metadata(params: &GetPackageMetadataParams<'_>, max_age: std::time::Duration, now: DateTime<Utc>) -> Option<Bytes> {
    if params.refresh_lockfile || max_age.is_zero() {
        return None;
    }

    let fetched
        = METADATA_CACHE.get(&get_metadata_cache_key(params))
            .and_then(|cell| cell.get().cloned());

    if fetched.is_some() {
        return fetched;
    }

    let cache_file
        = get_cache_file_path(params.global_folder, &get_metadata_url(params), params.trust_evidence);
    let stored
        = get_stored_metadata(&cache_file)?;

    let is_recent = chrono::Duration::from_std(max_age).ok()
        .and_then(|max_age| stored.fetched_at.checked_add_signed(max_age))
        .is_none_or(|limit| now < limit);

    is_recent.then(|| stored.metadata.clone())
}

fn get_metadata_url(params: &GetPackageMetadataParams<'_>) -> String {
    format!("{}{}", params.registry, npm::registry_url_for_all_versions(params.ident))
}

fn get_stored_metadata(cache_file: &Path) -> Option<Arc<StoredMetadata>> {
    let cell
        = STORED_METADATA
            .entry(cache_file.to_file_string())
            .or_default()
            .clone();

    cell.get_or_init(|| read_stored_metadata(cache_file).map(Arc::new)).clone()
}

/// The disk cache entry of a package, which the in-memory cache stops
/// holding: it's only needed until the registry answers.
fn take_stored_metadata(cache_file: &Path) -> Option<Arc<StoredMetadata>> {
    let stored
        = get_stored_metadata(cache_file);

    STORED_METADATA.remove(&cache_file.to_file_string());

    stored
}

fn read_stored_metadata(cache_file: &Path) -> Option<StoredMetadata> {
    // Not going through `fs_read_prealloc`: the errors are discarded, and
    // the file is missing for every package of a cold install
    let data
        = std::fs::read(cache_file.to_path_buf()).ok()?;
    let entry
        = rkyv::from_bytes::<CachedMetadataDisk, rkyv::rancor::BoxedError>(&data).ok()?;

    Some(StoredMetadata {
        metadata: Bytes::from(entry.metadata),
        etag: entry.etag,
        last_modified: entry.last_modified,
        fetched_at: DateTime::from_timestamp_millis(entry.fetched_at)?,
    })
}

/// When the registry produced a response. Like the release dates of the
/// versions, this comes from the registry's clock rather than ours, and
/// accounts for the time the response spent in a cache (CDN) on the way.
fn get_response_time(headers: &reqwest::header::HeaderMap, request_time: DateTime<Utc>) -> DateTime<Utc> {
    let date = headers.get("date")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| DateTime::parse_from_rfc2822(value).ok())
        .map(|value| value.with_timezone(&Utc))
        .unwrap_or(request_time);

    let age = headers.get("age")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<i64>().ok())
        .unwrap_or(0);

    date - chrono::Duration::seconds(age.max(0))
}

pub fn ensure_metadata_cache_dir(global_folder: &Path) {
    let cache_dir = global_folder
        .with_join_str("metadata/npm")
        .with_join_str(&*METADATA_CACHE_KEY);

    let _ = cache_dir.fs_create_dir_all();
}

fn get_cache_file_path(global_folder: &Path, url: &str, trust_evidence: bool) -> Path {
    let mut hasher = Sha256::new();
    hasher.update(url.as_bytes());
    let url_hash = hex::encode(hasher.finalize());

    global_folder
        .with_join_str("metadata/npm")
        .with_join_str(metadata_cache_key(trust_evidence))
        .with_join_str(&format!("{}.bin", url_hash))
}

/// Captures a field as-is, `null` included, so that the trimmed document
/// keeps the same keys as the original one.
fn deserialize_raw_field<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<zpm_parsers::RawJsonValue<'de>>, D::Error> {
    zpm_parsers::RawJsonValue::deserialize(deserializer).map(Some)
}

/// Serde lets derived structs be deserialized from arrays (positionally);
/// this wrapper only accepts objects, as the trimming expects.
struct ObjectOnly<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for ObjectOnly<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for ObjectVisitor<T> {
            type Value = T;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("an object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
            }
        }

        deserializer.deserialize_map(ObjectVisitor(std::marker::PhantomData)).map(ObjectOnly)
    }
}

impl<T: serde::Serialize> serde::Serialize for ObjectOnly<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// The fields of `CACHED_VERSION_FIELDS`, borrowed from the packument
/// rather than parsed. Unknown fields are skipped without being allocated.
#[derive(Deserialize, serde::Serialize)]
struct TrimmedVersion<'a> {
    #[serde(borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    bin: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    cpu: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(rename = "dependenciesMeta", borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    dependencies_meta: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    dependencies: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    dist: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    libc: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    name: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(rename = "optionalDependencies", borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    optional_dependencies: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    os: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(rename = "peerDependenciesMeta", borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    peer_dependencies_meta: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(rename = "peerDependencies", borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    peer_dependencies: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    scripts: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    version: Option<zpm_parsers::RawJsonValue<'a>>,
    /// Dropped by `trim_metadata` unless the trust evidence is requested
    #[serde(rename = "_npmUser", borrow, default, deserialize_with = "deserialize_npm_user", skip_serializing_if = "Option::is_none")]
    npm_user: Option<TrimmedNpmUser<'a>>,
}

/// The fields of `CACHED_TRUST_EVIDENCE_FIELDS`
#[derive(Deserialize, serde::Serialize)]
struct TrimmedNpmUser<'a> {
    #[serde(borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    approver: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(rename = "trustedPublisher", borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    trusted_publisher: Option<zpm_parsers::RawJsonValue<'a>>,
}

/// Like `trim_npm_user`: a publisher without trust evidence (or that isn't
/// an object) isn't kept.
fn deserialize_npm_user<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<TrimmedNpmUser<'de>>, D::Error> {
    struct NpmUserVisitor;

    impl<'de> serde::de::Visitor<'de> for NpmUserVisitor {
        type Value = Option<TrimmedNpmUser<'de>>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("any value")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            let npm_user
                = TrimmedNpmUser::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;

            Ok((npm_user.approver.is_some() || npm_user.trusted_publisher.is_some()).then_some(npm_user))
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(None)
        }

        fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> { Ok(None) }
        fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> { Ok(None) }
        fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> { Ok(None) }
        fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> { Ok(None) }
        fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> { Ok(None) }
        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> { Ok(None) }
        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> { Ok(None) }
    }

    deserializer.deserialize_any(NpmUserVisitor)
}

#[derive(Deserialize, serde::Serialize)]
struct TrimmedMetadata<'a> {
    #[serde(rename = "dist-tags", borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    dist_tags: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(borrow, default, deserialize_with = "deserialize_raw_field", skip_serializing_if = "Option::is_none")]
    time: Option<zpm_parsers::RawJsonValue<'a>>,
    #[serde(borrow, default, skip_serializing_if = "Option::is_none")]
    versions: Option<indexmap::IndexMap<std::borrow::Cow<'a, str>, ObjectOnly<TrimmedVersion<'a>>>>,
}

fn trim_metadata(raw: &[u8], trust_evidence: bool) -> Vec<u8> {
    // Building a DOM of the whole packument (and dropping it) used to be
    // the most expensive part of a cold install; the fields we keep are
    // instead copied verbatim from the input
    if let Ok(ObjectOnly(mut trimmed)) = JsonDocument::hydrate_from_slice::<ObjectOnly<TrimmedMetadata>>(raw) {
        if !trust_evidence {
            for version in trimmed.versions.iter_mut().flat_map(|versions| versions.values_mut()) {
                version.0.npm_user = None;
            }
        }

        if let Ok(serialized) = JsonDocument::to_string(&trimmed) {
            return serialized.into_bytes();
        }
    }

    // Documents that don't have the expected shape keep going through the
    // generic path, which preserves what it doesn't understand
    trim_metadata_dom(raw, trust_evidence)
}

fn trim_metadata_dom(raw: &[u8], trust_evidence: bool) -> Vec<u8> {
    let Ok(mut metadata) = serde_json::from_slice::<serde_json::Value>(raw) else {
        return raw.to_vec();
    };

    let top_level_fields: HashSet<_>
        = CACHED_TOP_LEVEL_FIELDS.iter()
            .copied()
            .collect();

    let version_fields: HashSet<_>
        = CACHED_VERSION_FIELDS.iter()
            .copied()
            .collect();

    if let Some(obj) = metadata.as_object_mut() {
        obj.retain(|k, _| top_level_fields.contains(k.as_str()));
    }

    if let Some(versions) = metadata.get_mut("versions").and_then(|v| v.as_object_mut()) {
        for version_data in versions.values_mut() {
            if let Some(obj) = version_data.as_object_mut() {
                let npm_user = match trust_evidence {
                    true => obj.remove("_npmUser").and_then(trim_npm_user),
                    false => None,
                };

                obj.retain(|k, _| version_fields.contains(k.as_str()));

                if let Some(npm_user) = npm_user {
                    obj.insert("_npmUser".to_string(), npm_user);
                }
            }
        }
    }

    serde_json::to_vec(&metadata).unwrap_or_else(|_| raw.to_vec())
}

/// Only keeps the trust evidence of the publisher of a version, or nothing
/// if it doesn't have any (as is the case of most versions)
fn trim_npm_user(mut npm_user: serde_json::Value) -> Option<serde_json::Value> {
    let obj
        = npm_user.as_object_mut()?;

    obj.retain(|k, _| CACHED_TRUST_EVIDENCE_FIELDS.contains(&k.as_str()));

    if obj.is_empty() {
        return None;
    }

    Some(npm_user)
}

fn write_cache_to_disk(cache_file: &Path, entry: &CachedMetadataDisk) {
    let Ok(encoded) = rkyv::to_bytes::<rkyv::rancor::BoxedError>(entry) else {
        return;
    };

    let _ = cache_file.fs_create_parent();

    let _ = cache_file.fs_write_atomic(|tmp| {
        tmp.fs_write(&encoded)?;
        Ok::<_, zpm_utils::PathError>(())
    });
}

async fn fetch_metadata_with_disk_cache(params: &GetPackageMetadataParams<'_>) -> Result<Bytes, Error> {
    let registry_path
        = npm::registry_url_for_all_versions(params.ident);
    let url
        = get_metadata_url(params);

    let cache_file
        = get_cache_file_path(params.global_folder, &url, params.trust_evidence);

    let cached = if !params.refresh_lockfile {
        take_stored_metadata(&cache_file)
    } else {
        None
    };

    if let Some(ref cached) = cached {
        let url_obj
            = Url::parse(&url)?;

        if !params.http_client.config.is_network_enabled(&url_obj) {
            return Ok(cached.metadata.clone());
        }
    }

    let mut request
        = params.http_client.get(&url)?
            .enable_status_check(false);

    if let Some(auth) = params.authorization {
        request = request.header("authorization", Some(auth));
    }

    if let Some(ref cached) = cached {
        if let Some(ref etag) = cached.etag {
            request = request.header("if-none-match", Some(etag.as_str()));
        }
        if let Some(ref last_modified) = cached.last_modified {
            request = request.header("if-modified-since", Some(last_modified.as_str()));
        }
    }

    let request_time
        = Utc::now();

    let (response, fresh_body)
        = request.send_bytes().await?;

    let response = if params.authorization.is_some() {
        let npm_params = NpmHttpParams {
            http_client: params.http_client,
            registry: params.registry,
            path: &registry_path,
            authorization: params.authorization,
            otp: None,
        };
        handle_invalid_authentication_error(&npm_params, response).await?
    } else {
        response
    };

    let fetched_at
        = get_response_time(response.headers(), request_time).timestamp_millis();

    let etag
        = response.headers().get("etag")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
    let last_modified
        = response.headers().get("last-modified")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

    if response.status().as_u16() == 304 {
        if let Some(cached) = cached {
            // The cache entry is up-to-date as of now; it's rewritten as-is
            // (it's already trimmed) so that its new date is remembered
            let metadata
                = cached.metadata.clone();

            write_cache_in_background(params, cache_file, move || CachedMetadataDisk {
                metadata: cached.metadata.to_vec(),
                etag: etag.or_else(|| cached.etag.clone()),
                last_modified: last_modified.or_else(|| cached.last_modified.clone()),
                fetched_at,
            });

            return Ok(metadata);
        }
    }

    response.error_for_status()?;

    // Keep stale version entries the fresh response omits so
    // resolution still works when a published version is later
    // removed or hidden behind an allow-list.
    let merged_body = match &cached {
        Some(cached) => Bytes::from(merge_versions_into_fresh(&cached.metadata, &fresh_body)),
        None => fresh_body,
    };

    let body_for_disk
        = merged_body.clone();
    let trust_evidence
        = params.trust_evidence;

    write_cache_in_background(params, cache_file, move || CachedMetadataDisk {
        metadata: trim_metadata(&body_for_disk, trust_evidence),
        etag,
        last_modified,
        fetched_at,
    });

    Ok(merged_body)
}

/// Offloads the trim/encode/write when the caller passes a tracker;
/// otherwise falls back to an inline write (safe for one-shot subcommands
/// with no drain point).
fn write_cache_in_background<F: FnOnce() -> CachedMetadataDisk + Send + 'static>(params: &GetPackageMetadataParams<'_>, cache_file: Path, make_entry: F) {
    let write = move || {
        write_cache_to_disk(&cache_file, &make_entry());
    };

    if let Some(background_writes) = params.background_writes {
        background_writes.track(write);
    } else {
        write();
    }
}

/// Reintroduces stale `versions` entries the fresh response dropped.
/// Fresh always wins on conflicts; only the version-map is merged.
fn merge_versions_into_fresh(stale: &[u8], fresh: &[u8]) -> Vec<u8> {
    let Ok(mut fresh_json) = serde_json::from_slice::<serde_json::Value>(fresh) else {
        return fresh.to_vec();
    };

    let Ok(stale_json) = serde_json::from_slice::<serde_json::Value>(stale) else {
        return fresh.to_vec();
    };

    let Some(stale_versions) = stale_json.get("versions").and_then(|v| v.as_object()) else {
        return fresh.to_vec();
    };

    // Fast-path: skip re-serialising hundreds of KBs of metadata when
    // every stale version is already in the fresh response.
    if let Some(fresh_versions) = fresh_json.get("versions").and_then(|v| v.as_object()) {
        if stale_versions.keys().all(|k| fresh_versions.contains_key(k)) {
            return fresh.to_vec();
        }
    }

    let Some(fresh_obj) = fresh_json.as_object_mut() else {
        return fresh.to_vec();
    };

    let fresh_versions_entry = fresh_obj
        .entry("versions".to_string())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));

    if let Some(fresh_versions) = fresh_versions_entry.as_object_mut() {
        for (version, value) in stale_versions {
            fresh_versions.entry(version.clone()).or_insert_with(|| value.clone());
        }
    }

    serde_json::to_vec(&fresh_json).unwrap_or_else(|_| fresh.to_vec())
}

pub async fn post(params: &NpmHttpParams<'_>, body: String) -> Result<HttpResponse, Error> {
    let url
        = format!("{}{}", params.registry, params.path);

    let mut request
        = params.http_client.post(url)?
            .enable_status_check(false)
            .header("content-type", Some("application/json"))
            .header("authorization", params.authorization)
            .body(body);

    let mut response
        = request
            .try_clone()
            .expect("Failed to clone request")
            .send()
            .await?;

    if is_otp_error(&response) {
        let otp
            = ask_for_otp(params, &response).await?;

        request = inject_otp_headers(request, otp);
        drop(response);
        response = request.send().await?;
    }

    let response
        = handle_invalid_authentication_error(params, response).await?;

    Ok(response.error_for_status()?)
}

pub async fn delete(params: &NpmHttpParams<'_>) -> Result<HttpResponse, Error> {
    let url
        = format!("{}{}", params.registry, params.path);

    let mut request
        = params.http_client.request(url, reqwest::Method::DELETE)?
            .enable_status_check(false)
            .header("authorization", params.authorization);

    let mut response
        = request
            .try_clone()
            .expect("Failed to clone request")
            .send()
            .await?;

    if is_otp_error(&response) {
        let otp
            = ask_for_otp(params, &response).await?;

        request = inject_otp_headers(request, otp);
        drop(response);
        response = request.send().await?;
    }

    let response
        = handle_invalid_authentication_error(params, response).await?;

    Ok(response.error_for_status()?)
}

pub async fn put(params: &NpmHttpParams<'_>, body: String) -> Result<HttpResponse, Error> {
    let url
        = format!("{}{}", params.registry, params.path);

    let mut request
        = params.http_client.put(url)?
            .enable_status_check(false)
            .header("content-type", Some("application/json"))
            .header("authorization", params.authorization)
            .body(body);

    let mut response
        = request
            .try_clone()
            .expect("Failed to clone request")
            .send()
            .await?;

    if is_otp_error(&response) {
        let otp
            = ask_for_otp(params, &response).await?;

        request = inject_otp_headers(request, otp);
        drop(response);
        response = request.send().await?;
    }

    let response
        = handle_invalid_authentication_error(params, response).await?;

    if let Err(error) = response.error_for_status_ref() {
        let body
            = response.text().await?;

        #[derive(Deserialize)]
        struct ErrorResponse {
            error: String,
        }

        let message
            = JsonDocument::hydrate_from_str::<ErrorResponse>(&body)
                .ok()
                .map(|data| data.error);

        return Err(Error::HttpError { inner: Arc::new(error), extra: message });
    }

    Ok(response)
}

fn inject_otp_headers(request: HttpRequest<'_>, otp: String) -> HttpRequest<'_> {
    request.header("npm-otp", Some(otp))
}

async fn handle_invalid_authentication_error(params: &NpmHttpParams<'_>, response: HttpResponse) -> Result<HttpResponse, Error> {
    if is_otp_error(&response) {
        forget_prompted_otp(params.registry);

        return Err(Error::AuthenticationError(
            "Invalid OTP token".to_string()
        ));
    }

    if response.status().as_u16() == 401 {
        drop(response);

        let attempted_as = match whoami(params.http_client, params.registry, params.authorization).await {
            Ok(Some(username)) => username,
            Ok(None) => "an anonymous user".to_string(),
            Err(_) => "an unknown user".to_string(),
        };

        return Err(Error::AuthenticationError(
            format!("Invalid authentication (as {})", attempted_as)
        ));
    }

    Ok(response)
}

fn is_otp_error(response: &Response) -> bool {
    let www_authenticate
        = response.headers()
            .get("www-authenticate");

    if let Some(www_authenticate) = www_authenticate {
        if let Ok(www_authenticate_value) = www_authenticate.to_str() {
            return www_authenticate_value.split(",").any(|s| s.trim() == "OTP");
        }
    }

    false
}

async fn whoami(http_client: &HttpClient, registry: &str, authorization: Option<&str>) -> Result<Option<String>, Error> {
    let Some(authorization) = authorization else {
        return Ok(None);
    };

    let response
        = http_client
            .get(format!("{}/-/whoami", registry))?
            .header("authorization", Some(authorization))
            .send()
            .await?;

    if !response.status().is_success() {
        return Ok(None);
    }

    #[derive(Deserialize)]
    struct WhoamiResponse {
        username: String,
    }

    let body
        = response.text().await?;

    let data: WhoamiResponse
        = JsonDocument::hydrate_from_str(&body)?;

    Ok(Some(data.username))
}

static URL_REGEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https?://[^ ]+").unwrap());

async fn render_otp_notice(response: &Response) {
    let notice
        = response.headers()
            .get("npm-notice")
            .map(|notice| notice.to_str())
            .transpose()
            .unwrap_or_default();

    if let Some(notice) = notice {
        let formatted_notice = URL_REGEX.replace(notice, |caps: &Captures| {
            DataType::Url.colorize(caps.get(0).unwrap().as_str()).to_string()
        });

        crate::report::if_active_async(|report| {
            report.info(formatted_notice.to_string());
        }).await;
    }
}

/// The one-time password last entered at the prompt, along with the registry
/// that asked for it. Some commands (`yarn npm unpublish`, or `yarn npm stage
/// approve` with several packages) send more than one request that requires
/// one; like npm, Yarn only asks for it once, and sends it again to the same
/// registry until the registry rejects it.
static PROMPTED_OTP: Mutex<Option<(String, String)>> = Mutex::new(None);

fn get_prompted_otp(registry: &str) -> Option<String> {
    PROMPTED_OTP.lock().unwrap().as_ref()
        .filter(|(otp_registry, _)| otp_registry == registry)
        .map(|(_, otp)| otp.clone())
}

fn forget_prompted_otp(registry: &str) {
    let mut prompted_otp
        = PROMPTED_OTP.lock().unwrap();

    if prompted_otp.as_ref().is_some_and(|(otp_registry, _)| otp_registry == registry) {
        *prompted_otp = None;
    }
}

async fn ask_for_otp(params: &NpmHttpParams<'_>, response: &Response) -> Result<String, Error> {
    if let Some(otp) = params.otp {
        return Ok(otp.to_owned());
    }

    if std::env::var("YARN_IS_TEST_ENV").is_ok() {
        return Ok(std::env::var("YARN_INJECT_NPM_2FA_TOKEN").unwrap_or_default());
    }

    if let Some(otp) = get_prompted_otp(params.registry) {
        return Ok(otp);
    }

    render_otp_notice(&response).await;

    // Nobody's there to answer the prompt when we're not attached to a
    // terminal; erroring out is better than hanging forever.
    if !zpm_utils::is_terminal() {
        return Err(Error::AuthenticationError(
            "The registry requires additional authentication, but Yarn isn't running in an interactive terminal; rerun this command with --otp <code>".to_string()
        ));
    }

    let report_guard
        = current_report().await;

    let Some(report) = report_guard.as_ref() else {
        return Err(Error::AuthenticationError(
            "One-time password required; rerun this command with --otp <code>".to_string()
        ));
    };

    let otp = report
        .prompt(PromptType::Input("One-time password".to_string()))
        .await;

    *PROMPTED_OTP.lock().unwrap()
        = Some((params.registry.to_string(), otp.clone()));

    Ok(otp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_metadata_matches_the_dom_trim() {
        let mut version = serde_json::Map::new();
        for field in CACHED_VERSION_FIELDS {
            version.insert(field.to_string(), serde_json::json!({"kept": field}));
        }
        version.insert("bin".to_string(), serde_json::Value::Null);
        version.insert("readme".to_string(), serde_json::json!("a \"long\" readme \u{2603}"));
        version.insert("_npmUser".to_string(), serde_json::json!({"name": "someone"}));

        let packument = serde_json::json!({
            "_id": "pkg",
            "name": "pkg",
            "readme": "dropped",
            "dist-tags": {"latest": "2.0.0"},
            "time": {"created": "2020-01-01T00:00:00.000Z", "1.0.0": "2020-01-01T00:00:00.000Z"},
            "versions": {"1.0.0": version.clone(), "2.0.0-rc.1+build": version},
        });

        let raw
            = serde_json::to_vec(&packument).unwrap();

        for trust_evidence in [false, true] {
            let fast: serde_json::Value
                = serde_json::from_slice(&trim_metadata(&raw, trust_evidence)).unwrap();
            let dom: serde_json::Value
                = serde_json::from_slice(&trim_metadata_dom(&raw, trust_evidence)).unwrap();

            assert_eq!(fast, dom);
            assert_eq!(fast["versions"]["1.0.0"].as_object().unwrap().len(), CACHED_VERSION_FIELDS.len());
        }
    }

    #[test]
    fn trim_metadata_matches_the_dom_trim_for_publishers() {
        let npm_users = [
            serde_json::json!({"name": "someone", "trustedPublisher": {"id": "github"}, "approver": {"name": "maintainer"}}),
            serde_json::json!({"name": "someone", "approver": null}),
            serde_json::json!({"name": "someone"}),
            serde_json::json!({}),
            serde_json::json!("someone"),
            serde_json::json!(["someone"]),
            serde_json::json!(42),
            serde_json::Value::Null,
        ];

        let versions: serde_json::Map<String, serde_json::Value> = npm_users.iter().enumerate()
            .map(|(index, npm_user)| (format!("1.0.{}", index), serde_json::json!({"version": format!("1.0.{}", index), "_npmUser": npm_user})))
            .collect();

        let raw
            = serde_json::to_vec(&serde_json::json!({"name": "pkg", "versions": versions})).unwrap();

        for trust_evidence in [false, true] {
            let fast: serde_json::Value
                = serde_json::from_slice(&trim_metadata(&raw, trust_evidence)).unwrap();
            let dom: serde_json::Value
                = serde_json::from_slice(&trim_metadata_dom(&raw, trust_evidence)).unwrap();

            assert_eq!(fast, dom);
        }
    }

    #[test]
    fn trim_metadata_keeps_unexpected_documents() {
        let documents: [&[u8]; 5] = [
            b"not json",
            br#"[1, 2]"#,
            br#"{"versions": {"1.0.0": "not an object"}}"#,
            br#"{"versions": {"1.0.0": ["a", "b"]}}"#,
            br#"{"versions": {"1.0.0": {"dist": 1, "dist": 2}}}"#,
        ];

        for raw in documents {
            for trust_evidence in [false, true] {
                let fast: Option<serde_json::Value>
                    = serde_json::from_slice(&trim_metadata(raw, trust_evidence)).ok();
                let dom: Option<serde_json::Value>
                    = serde_json::from_slice(&trim_metadata_dom(raw, trust_evidence)).ok();

                assert_eq!(fast, dom);
            }
        }
    }

    fn headers(entries: &[(&'static str, &'static str)]) -> reqwest::header::HeaderMap {
        entries.iter()
            .map(|(name, value)| (reqwest::header::HeaderName::from_static(name), reqwest::header::HeaderValue::from_static(value)))
            .collect()
    }

    #[test]
    fn response_time_uses_the_registry_clock() {
        let request_time
            = DateTime::parse_from_rfc3339("2026-12-04T10:00:00Z").unwrap().with_timezone(&Utc);

        assert_eq!(
            get_response_time(&headers(&[("date", "Fri, 04 Dec 2026 22:15:51 GMT")]), request_time),
            DateTime::parse_from_rfc3339("2026-12-04T22:15:51Z").unwrap(),
        );
    }

    #[test]
    fn response_time_accounts_for_the_time_spent_in_caches() {
        let request_time
            = DateTime::parse_from_rfc3339("2026-12-04T10:00:00Z").unwrap().with_timezone(&Utc);

        assert_eq!(
            get_response_time(&headers(&[("date", "Fri, 04 Dec 2026 22:15:51 GMT"), ("age", "268")]), request_time),
            DateTime::parse_from_rfc3339("2026-12-04T22:11:23Z").unwrap(),
        );

        assert_eq!(
            get_response_time(&headers(&[("age", "60")]), request_time),
            DateTime::parse_from_rfc3339("2026-12-04T09:59:00Z").unwrap(),
        );
    }

    #[test]
    fn response_time_defaults_to_the_request_time() {
        let request_time
            = DateTime::parse_from_rfc3339("2026-12-04T10:00:00Z").unwrap().with_timezone(&Utc);

        assert_eq!(get_response_time(&headers(&[]), request_time), request_time);
        assert_eq!(get_response_time(&headers(&[("date", "yesterday"), ("age", "soon")]), request_time), request_time);
    }

    fn body_with_versions(keys: &[&str]) -> Vec<u8> {
        let map: serde_json::Map<String, serde_json::Value> = keys.iter()
            .map(|k| (k.to_string(), serde_json::json!({"dist": {"tarball": "https://example/x.tgz"}})))
            .collect();
        serde_json::to_vec(&serde_json::json!({"name": "pkg", "versions": serde_json::Value::Object(map)})).unwrap()
    }

    fn packument_with_trust_evidence() -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "name": "pkg",
            "readme": "Some long readme",
            "time": {"1.0.0": "2025-01-01T00:00:00.000Z", "1.1.0": "2025-02-01T00:00:00.000Z"},
            "versions": {
                "1.0.0": {
                    "name": "pkg",
                    "version": "1.0.0",
                    "description": "Not cached",
                    "_npmUser": {
                        "name": "GitHub Actions",
                        "email": "npm-oidc-no-reply@github.com",
                        "trustedPublisher": {"id": "github", "oidcConfigId": "oidc:1234"},
                        "approver": {"name": "maintainer", "email": "maintainer@example.org"},
                    },
                    "dist": {
                        "tarball": "https://example/pkg-1.0.0.tgz",
                        "attestations": {"url": "https://example/attestations/pkg@1.0.0", "provenance": {"predicateType": "https://slsa.dev/provenance/v1"}},
                    },
                },
                "1.1.0": {
                    "name": "pkg",
                    "version": "1.1.0",
                    "_npmUser": {"name": "maintainer", "email": "maintainer@example.org"},
                    "dist": {"tarball": "https://example/pkg-1.1.0.tgz"},
                },
            },
        })).unwrap()
    }

    #[test]
    fn trimming_drops_the_publishers_by_default() {
        let trimmed: serde_json::Value
            = serde_json::from_slice(&trim_metadata(&packument_with_trust_evidence(), false)).unwrap();

        assert_eq!(trimmed["versions"]["1.0.0"], serde_json::json!({
            "name": "pkg",
            "version": "1.0.0",
            "dist": {
                "tarball": "https://example/pkg-1.0.0.tgz",
                "attestations": {"url": "https://example/attestations/pkg@1.0.0", "provenance": {"predicateType": "https://slsa.dev/provenance/v1"}},
            },
        }));

        assert_eq!(trimmed["versions"]["1.1.0"].get("_npmUser"), None);
        assert_eq!(trimmed.get("readme"), None);
    }

    #[test]
    fn trimming_keeps_the_trust_evidence_when_asked_to() {
        let trimmed: serde_json::Value
            = serde_json::from_slice(&trim_metadata(&packument_with_trust_evidence(), true)).unwrap();

        assert_eq!(trimmed["versions"]["1.0.0"]["_npmUser"], serde_json::json!({
            "trustedPublisher": {"id": "github", "oidcConfigId": "oidc:1234"},
            "approver": {"name": "maintainer", "email": "maintainer@example.org"},
        }));

        assert_eq!(trimmed["versions"]["1.0.0"]["dist"]["attestations"]["provenance"]["predicateType"], "https://slsa.dev/provenance/v1");
        assert_eq!(trimmed["versions"]["1.0.0"].get("description"), None);

        // Publishers without trust evidence aren't worth caching
        assert_eq!(trimmed["versions"]["1.1.0"].get("_npmUser"), None);
    }

    #[test]
    fn packages_with_trust_evidence_use_their_own_cache() {
        let global_folder
            = Path::try_from("/global").unwrap();

        assert_ne!(
            get_cache_file_path(&global_folder, "https://registry.npmjs.org/pkg", false),
            get_cache_file_path(&global_folder, "https://registry.npmjs.org/pkg", true),
        );
    }

    #[test]
    fn merge_returns_fresh_unchanged_when_stale_is_a_subset() {
        let stale = body_with_versions(&["1.0.0", "1.1.0"]);
        let fresh = body_with_versions(&["1.0.0", "1.1.0", "2.0.0"]);
        // The fast-path should hand back `fresh` byte-for-byte instead
        // of going through a JSON round-trip that may reorder keys.
        assert_eq!(merge_versions_into_fresh(&stale, &fresh), fresh);
    }

    #[test]
    fn merge_layers_in_missing_stale_versions() {
        let stale = body_with_versions(&["1.0.0", "0.9.0"]);
        let fresh = body_with_versions(&["1.0.0", "2.0.0"]);
        let merged = merge_versions_into_fresh(&stale, &fresh);
        let parsed: serde_json::Value = serde_json::from_slice(&merged).unwrap();
        let versions = parsed.get("versions").unwrap().as_object().unwrap();
        // 0.9.0 from stale should now be present alongside the fresh
        // entries; 2.0.0 from fresh must still be there.
        assert!(versions.contains_key("0.9.0"));
        assert!(versions.contains_key("2.0.0"));
    }

    #[test]
    fn registry_keys_match_with_or_without_protocol_and_trailing_slash() {
        let cases = [
            ("https://npm.pkg.github.com", "https://npm.pkg.github.com"),
            ("https://npm.pkg.github.com/", "https://npm.pkg.github.com"),
            ("//npm.pkg.github.com", "https://npm.pkg.github.com"),
            ("//npm.pkg.github.com/", "https://npm.pkg.github.com"),
            ("//npm.pkg.github.com", "https://npm.pkg.github.com/"),
            ("//localhost:4873", "http://localhost:4873"),
            ("//host/artifactory/api/npm/repo/", "https://host/artifactory/api/npm/repo"),
            ("https://host/artifactory/api/npm/repo/", "https://host/artifactory/api/npm/repo/"),
        ];

        for (key, registry) in cases {
            assert_eq!(find_registry_key([key], registry), Some(key), "{key} should match {registry}");
        }
    }

    #[test]
    fn registry_keys_dont_match_other_registries() {
        let cases = [
            // The protocol is only ignored when the key doesn't have one
            ("http://npm.pkg.github.com", "https://npm.pkg.github.com"),
            ("https://npm.pkg.github.com", "http://npm.pkg.github.com"),
            // Paths must match exactly; keys aren't prefixes
            ("//host", "https://host/artifactory/api/npm/repo"),
            ("//host/artifactory/api/npm/repo", "https://host"),
            ("https://host", "https://host/artifactory/api/npm/repo"),
            ("//host:8080", "https://host"),
            ("host", "https://host"),
            ("///host", "https://host"),
        ];

        for (key, registry) in cases {
            assert_eq!(find_registry_key([key], registry), None, "{key} shouldn't match {registry}");
        }
    }

    #[test]
    fn registry_keys_spelled_with_the_protocol_win() {
        // Same rule as Berry: the full URL entry wins over the protocol-less
        // one regardless of their order, and the entries aren't merged.
        assert_eq!(find_registry_key(["//host", "https://host/"], "https://host"), Some("https://host/"));
        assert_eq!(find_registry_key(["https://host/", "//host"], "https://host"), Some("https://host/"));

        // A key spelled exactly like the registry beats its trailing-slash
        // variants; other variants of the same form keep their order
        assert_eq!(find_registry_key(["https://host/", "https://host"], "https://host"), Some("https://host"));
        assert_eq!(find_registry_key(["//host/", "//host"], "https://host"), Some("//host/"));

        assert_eq!(
            matching_registry_keys(["//host", "//other", "https://host", "https://host/", "http://host"], "https://host"),
            vec!["https://host", "https://host/", "//host"],
        );
    }

    #[test]
    fn single_registry_keys_match_like_npm_registries_keys() {
        // Used for `sourceRules[].registryFilter`
        assert!(registry_key_matches("https://host/repo/", "https://host/repo"));
        assert!(registry_key_matches("//host/repo", "https://host/repo"));
        assert!(registry_key_matches("//host/repo/", "http://host/repo"));

        assert!(!registry_key_matches("//host", "https://host/repo"));
        assert!(!registry_key_matches("//other/repo", "https://host/repo"));
        assert!(!registry_key_matches("http://host/repo", "https://host/repo"));
    }
}
